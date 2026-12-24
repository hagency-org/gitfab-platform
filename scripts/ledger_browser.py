"""Collect a signed DEMO-05 reimport observation on the Linux test runner."""
import argparse
import os
from pathlib import Path
import re
import secrets
import subprocess
import sys
import tempfile

from mdcheck_probe import RESTRICTIONS, docker
from production import DIGEST, SHA, require
from runner_link import TASK, encode, private, strict
from setup import REPO, sha
from task_browser import get_json
import task_session
from verify_suite import ledger


def limited(path, maximum=4_000_000):
    require(0 < private(path).stat().st_size <= maximum, "invalid input size")
    return path.read_bytes()


def binding(home, task, revision, report, expected):
    require(TASK.fullmatch(task) and 0 < revision < 2**32, "invalid task or revision")
    folder = home / "candidates" / task
    state = strict(limited(folder / "state.json"))
    raw = limited(report)
    require(sha(raw) == expected, "wrong coordinator report")
    tests = strict(raw)
    commit, image, spec = state["sha"], state["tested_image"], state["spec"]
    require(
        state["project"] == "DEMO-05" and state["id"] == task and state["passed"] is True
        and SHA.fullmatch(commit) and DIGEST.fullmatch(image) and DIGEST.fullmatch(spec)
        and type(state["round"]) is int and 0 <= state["round"] <= 2,
        "invalid candidate",
    )
    original = limited(folder / (commit + ".json"))
    require(
        sha(original) == state["report"] == tests["linux_report_digest"],
        "wrong Linux report",
    )
    for item in (tests, strict(original)):
        require(
            item["sha"] == commit and item["tested_image"] == image
            and item["spec_digest"] == spec and type(item["round"]) is int
            and item["round"] == state["round"] and item["passed"] is True
            and item["execution_mode"] == "live" and item["platform"] == "linux/amd64"
            and item["project_ci"]["verified"] is True and item["blackbox"]["ok"] is True,
            "unverified candidate",
        )
    return dict(schema="gitfab.ledger-reimport.v1", project="DEMO-05", task=task,
                revision=revision, round=state["round"], spec=spec, sha=commit,
                image=image, report=expected)


def checked(binary, *args):
    result = subprocess.run(
        [binary, *args], capture_output=True, timeout=25, stdin=subprocess.DEVNULL, check=True,
    )
    return strict(result.stdout)


def inputs(work, source, fixture, key_digest, binary):
    raw = limited(source / "events.jsonl", 1_000_000)
    pub = limited(source / "workshop.pub", 128)
    require(sha(raw) == fixture and sha(pub) == key_digest, "wrong fixture or signer")
    rows = [strict(line) for line in raw.splitlines()]
    require(
        raw.endswith(b"\n") and 1 <= len(rows) <= 5000
        and all(r["schema_version"] == "gitfab.memory.v1"
                and r["project"] in {"DEMO-01", "DEMO-02", "DEMO-03", "DEMO-04"}
                and r["signature"]["key_id"] == "workshop" for r in rows),
        "expected only signed upstream memory",
    )
    events = work / "events.jsonl"
    events.write_bytes(raw)
    (work / "workshop.pub").write_bytes(pub)
    result = checked(binary, "verify", "--keys", work, events)
    require(
        result["ok"] is True and result["failures"] == []
        and encode(result["signed"]) == encode(result["events"]) == encode(len(rows)),
        "invalid signature",
    )
    totals = ledger(rows)
    return {"events": totals["events"], "total": totals["total"]}


def check_samples(data):
    require(
        set(data) == {"chromium", "samples"}
        and re.fullmatch(r"[0-9]{1,6}(?:\.[0-9]{1,6}){3}", data["chromium"])
        and [p["width"] for p in data["samples"]] == [1280, 390],
        "incomplete observations",
    )
    for row in data["samples"]:
        require(
            set(row) == {"width", "before", "after", "errors", "cleared"}
            and type(row["width"]) is int and encode(row["before"]) == b"[1,1]"
            and isinstance(row["after"], list) and len(row["after"]) == 2
            and all(type(x) is int and x in (0, 1) for x in row["after"])
            and type(row["errors"]) is int and 0 <= row["errors"] <= 65535
            and type(row["cleared"]) is bool,
            "unexpected sample",
        )


def observe(record, work, totals):
    image = record["image"]
    version = f"v1.{int(record['task'][3:11], 16)}.{record['round']}"
    expected = dict(version=version, git_sha=record["sha"])
    descriptor = docker("image", "inspect", "--format", "{{.Os}}/{{.Architecture}} {{.Id}}", image)
    require(descriptor.stdout.decode().strip() == "linux/amd64 " + image, "wrong image")
    cid = docker(
        "run", "-d", *RESTRICTIONS, "--label", "io.gitfab.smoke=" + secrets.token_hex(16),
        "-p", "127.0.0.1::8080", "--entrypoint", "/bin/sh", image, "-c",
        "timeout -s KILL 108 /usr/local/bin/ledger serve; exit $?",
    ).stdout.decode().strip()
    require(re.fullmatch("[0-9a-f]{64}", cid), "invalid container")
    try:
        port = task_session.connect(docker, get_json, cid, expected, True)
        actual = docker("inspect", "--format", "{{.Image}}", cid).stdout.decode().strip()
        require(actual == image, "replaced container")
        control = dict(base=f"http://127.0.0.1:{port}/", sha=record["sha"], version=version, **totals)
        (work / "control.json").write_bytes(encode(control))
        # Do not hand coordinator credentials, test artifacts or CLI tokens to Chromium.
        env = {k: os.environ[k] for k in ("HOME", "PATH", "LANG", "TZ", "XDG_RUNTIME_DIR")
               if k in os.environ}
        with tempfile.TemporaryDirectory(prefix="gitfab-probe-") as folder:
            result = subprocess.run(
                ["timeout", "-k", "3", "75", "node", "page.cjs"], cwd=work,
                stdin=subprocess.DEVNULL, env=dict(env, TMPDIR=folder), capture_output=True,
                timeout=85, check=True,
            )
        require(task_session.connect(docker, get_json, cid, expected, False) == port,
                "changed candidate")
        data = strict(result.stdout)
        check_samples(data)
        return data
    finally:
        task_session.close(docker, cid)


def measure(args):
    home, binary = args.home.absolute(), args.bin_dir.absolute() / "gitfab"
    source = args.input.absolute()
    identity = (home, args.task, args.revision, args.report.absolute(), args.report_digest)
    record = binding(*identity)
    keys = home / "checks/browser-keys"
    signing = private(keys / "workshop.key")
    require(not keys.is_symlink() and sha(limited(keys / "workshop.pub", 128)) != args.key_digest,
            "use a separate browser signer")
    out = home / "checks/ledger-browser"
    out.mkdir(mode=0o700, exist_ok=True)
    dest = out / f"{args.task}-v{args.revision}"
    require(not os.path.lexists(dest), "revision already sealed")
    with tempfile.TemporaryDirectory(dir=out) as temp, tempfile.TemporaryDirectory(dir=out) as stage:
        work, evidence = Path(temp), Path(stage)
        totals = inputs(work, source, args.fixture_digest, args.key_digest, binary)
        probe = (REPO / "tests/ledger-reimport.cjs").read_bytes()
        (work / "page.cjs").write_bytes(probe)
        data = observe(record, work, totals)
        require(
            binding(*identity) == record and (work / "page.cjs").read_bytes() == probe
            and sha((work / "events.jsonl").read_bytes()) == args.fixture_digest
            and sha((work / "workshop.pub").read_bytes()) == args.key_digest,
            "changed during observation",
        )
        receipt = encode(dict(record, probe=sha(probe), fixture=args.fixture_digest,
                              public_key=args.key_digest, **data))
        (evidence / "receipt.json").write_bytes(receipt)
        subprocess.run(
            [binary, "manifest", evidence, "--workshop-key", signing],
            capture_output=True, timeout=20, stdin=subprocess.DEVNULL, check=True,
        )
        verified = checked(binary, "check-manifest", evidence, "--keys", keys)
        require(verified["ok"] is True and verified["failures"] == [], "bad browser signature")
        evidence.rename(dest)
    print(dest.name, sha(receipt))


if __name__ == "__main__":
    os.umask(0o077)
    cli = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    for name in ("home", "bin-dir", "report", "input"):
        cli.add_argument("--" + name, type=Path, required=True)
    for name in ("task", "report-digest", "fixture-digest", "key-digest"):
        cli.add_argument("--" + name, required=True)
    cli.add_argument("--revision", type=int, required=True)
    try:
        measure(cli.parse_args())
    except (OSError, KeyError, TypeError, ValueError, AttributeError, OverflowError, RecursionError,
            subprocess.SubprocessError):
        print("No signed observation. Check candidate, inputs, key and browser.", file=sys.stderr)
        sys.exit(1)
