#!/usr/bin/env python3
"""Test one committed Git tree in the pinned, networkless Linux runner.

The CLI never fetches from a forge, publishes a status or accepts shell commands.
Use a private operator checkout and a locally built ci/project-runner image ID.
"""

import argparse
import json
import os
import secrets
import subprocess
import tempfile
from pathlib import Path

import increment_gate
from setup import sha

from production import (
    DIGEST,
    fingerprint,
    git,
    require,
    snapshot,
    validate_report,
    verify,
)


def export_files(files, root):
    for name, body in files.items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(body)
        path.chmod(0o444)
    (root / ".agent-spec").mkdir()
    for directory in (root, *root.rglob("*")):
        if directory.is_dir():
            directory.chmod(0o755)


def run_command(image, root, names, *, timeout=600):
    require(DIGEST.fullmatch(image), "use an immutable runner image ID")
    require("," not in str(root), "invalid runner input path")
    name = "gitfab-ci-" + secrets.token_hex(10)
    # All arguments after 'verify' are validated milestone identifiers, not source text.
    script = r"""
        test "$(agent-spec --version)" = 'agent-spec 2.0.0'
        rustc -V | grep -q '^rustc 1\.100\.0 '
        test "$(uname -sm)" = 'Linux x86_64'
        if [ "$#" = 1 ] && [ "$1" = increment ]; then
            # Fail separately on compiler or toolchain errors. The before-check
            # requires two explicit assertions from the protected integration tests.
            cargo test --locked --offline --no-run --test increment >&2
            cargo test --locked --offline --test increment -- --nocapture >&2 || :
            exec agent-spec verify increment --format json
        fi
        cargo test --locked --offline --quiet >&2
        for suite do
            agent-spec verify "$suite" --format json
        done
    """
    command = [
        "docker",
        "run",
        "--rm",
        "--name",
        name,
        "--pull=never",
        "--platform=linux/amd64",
        "--network=none",
        "--read-only",
        "--cap-drop=ALL",
        "--security-opt=no-new-privileges",
        "--user=65534:65534",
        "--pids-limit=256",
        "--memory=3g",
        "--cpus=2",
        "--tmpfs=/tmp:exec,nosuid,nodev,size=1800m,mode=1777",
        "--mount",
        f"type=bind,src={root},dst=/src,readonly",
        "--tmpfs=/src/.agent-spec:noexec,nosuid,nodev,size=16m,mode=1777",
        image,
        script,
        "verify",
        *names,
    ]
    try:
        with tempfile.TemporaryFile() as log, tempfile.TemporaryFile() as output:
            proc = subprocess.run(
                command,
                stdin=subprocess.DEVNULL,
                stdout=output,
                stderr=log,
                check=False,
                timeout=timeout,
            )
            log.seek(0)
            diagnostics = log.read(2_000_001)
            output.seek(0)
            report = output.read(512_001)
        require(len(diagnostics) <= 2_000_000 and len(report) <= 512_000, "runner output exceeds limit")
        return proc.returncode, report, diagnostics
    except subprocess.TimeoutExpired:
        subprocess.run(["docker", "rm", "-f", name], capture_output=True, timeout=20, check=False)
        raise


def parse_reports(raw, suites):
    decoder = json.JSONDecoder()
    remaining = raw.decode().strip()
    results = {}
    for name, keys in sorted(suites.items()):
        report, end = decoder.raw_decode(remaining)
        validate_report(report, name, keys)
        remaining = remaining[end:].strip()
        results[name] = report
    require(not remaining, "unexpected extra project reports")
    return results


def execute(code, commit, project, image, spec_digest=None, *, runner=run_command, baseline_code=None):
    if spec_digest is not None:
        require(DIGEST.fullmatch(spec_digest), "invalid Spec digest")
    files = snapshot(code, commit)
    pin = verify(files, project)
    names = sorted(pin["suites"])
    with tempfile.TemporaryDirectory(prefix="project-ci-") as tmp:
        root = Path(tmp) / "source"
        export_files(files, root)
        result, stdout, stderr = runner(image, root, names)
    receipt = {
        "schema": "gitfab.project-ci.v1",
        "project": project["id"],
        "repo": project["repo"],
        "sha": commit,
        "tree": git(code, "rev-parse", commit + "^{tree}").decode().strip(),
        "baseline": project["baseline"],
        "spec_digest": spec_digest,
        "source_digest": fingerprint(files, protected_only=False),
        "protected_digest": pin["protected_digest"],
        "proposal_digest": pin["proposal_digest"],
        "agent_spec": "2.0.0",
        "platform": "linux/amd64",
        "image": image,
        "exit_code": result,
        "log_digest": sha(stderr + (b"\n" + stdout if result else b"")),
        "verified": False,
        "reports": {},
    }
    if result == 0:
        receipt["reports"] = parse_reports(stdout, pin["suites"])
        receipt["verified"] = True
    log = stderr + (b"\n" + stdout if result else b"")
    if spec_digest is not None and receipt["verified"]:
        baseline = snapshot(baseline_code or code, project["baseline"])
        log += increment_gate.run_pair(receipt, project, baseline, files, runner)
        receipt["log_digest"] = sha(log)
    return receipt, log


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--code", type=Path, required=True)
    parser.add_argument("--target", type=Path, required=True, help="one protected project pin as JSON")
    parser.add_argument("--commit", required=True)
    parser.add_argument("--image", required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--spec-digest")
    args = parser.parse_args()
    project = json.loads(args.target.read_bytes())
    require(project["baseline"] == args.commit or args.spec_digest, "candidate needs an approved Spec")
    result, log = execute(args.code, args.commit, project, args.image, args.spec_digest)
    with args.out.open("x", encoding="utf-8") as f:
        json.dump(result, f, ensure_ascii=False, indent=2)
        f.write("\n")
    with args.out.with_suffix(".log").open("xb") as f:
        f.write(log)
    print(project["id"], args.commit, "verified" if result["verified"] else "failed")
    return int(not result["verified"])


if __name__ == "__main__":
    raise SystemExit(main())
