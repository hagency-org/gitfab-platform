#!/usr/bin/env python3
"""Read-only baseline verification. A matching HEAD says nothing about publication permissions."""

import argparse
import datetime
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import shlex

from scaffold import inspect_tree

from setup import REPO, PROJECTS, fixture_digest, sha

os.umask(0o077)


def call(argv, env):
    result = subprocess.run(argv, env=env, capture_output=True, timeout=100, text=True)
    if result.returncode != 0:
        # Do not echo upstream bodies, configured URLs or transport diagnostics.
        status = re.search(r"\b(401|403|404|429|5[0-9]{2})\b", result.stderr)
        raise RuntimeError(
            "HTTP " + status.group(1) if status else "command failed: " + Path(argv[0]).name
        )
    return result.stdout


def inspect(item, bin_dir, trees=None):
    backend = item["backend"]
    project = item["id"]
    name = item["repo"]
    if backend not in ("github", "gitcode") or not re.fullmatch("DEMO-0[1-5]", project):
        raise ValueError("invalid project")
    if not re.fullmatch(r"[A-Za-z0-9_-][A-Za-z0-9_.-]*/[A-Za-z0-9_-][A-Za-z0-9_.-]*", name):
        raise ValueError("expected owner/repo")
    token = Path(
        os.getenv(
            f"GITFAB_{backend.upper()}_TOKEN_FILE", Path.home() / ".config/gitfab" / (backend + "-token")
        )
    )
    env = {**os.environ, "GIT_TERMINAL_PROMPT": "0", "GITFAB_TOKEN_FILE": str(token)}

    def forge(op, *args):
        return json.loads(call([bin_dir / "gitfab-forge", "--backend", backend, op, name, *args], env))

    repo = forge("repo")
    if repo["fullName"].lower() != name.lower():
        raise RuntimeError("repository returned different name")
    branch = item.get("branch") or repo["defaultBranch"]
    if not re.fullmatch(r"[A-Za-z0-9_][A-Za-z0-9_./-]*", branch) or ".." in branch:
        raise ValueError("invalid branch")
    commit = forge("branch", branch)["sha"]
    if not re.fullmatch("[0-9a-f]{40}", commit):
        raise RuntimeError("invalid commit")
    host = {"github": "github.com", "gitcode": "gitcode.com"}[backend]
    git = [
        "git",
        "-c",
        "credential.helper=",
        "-c",
        "credential.helper=!" + shlex.quote(str(REPO / "scripts/gitfab-git-credential")),
        "-c",
        "http.followRedirects=false",
        "-c",
        "core.hooksPath=/dev/null",
    ]
    url = f"https://{host}/{name}.git"
    head = call(
        git
        + [
            "ls-remote",
            "--exit-code",
            url,
            "refs/heads/" + branch,
        ],
        env,
    ).split()
    if head != [commit, "refs/heads/" + branch]:
        raise RuntimeError("API and Git disagree")
    if "baseline" in item and item["baseline"] != commit:
        raise RuntimeError("baseline moved")
    path = REPO / "acceptance/fixtures" / project
    target = {
        "id": project,
        "title": PROJECTS[int(project[-1]) - 1][0],
        "repo": name,
        "backend": backend,
        "branch": branch,
        "baseline": commit,
        "prd_digest": sha((path / f"PRD-{project}-v1.md").read_bytes()),
        "tests_digest": fixture_digest(path),
        "port": item.get("port", 18100 + int(project[-1])),
    }
    production = item.get("production")
    if production is not None:
        if not (item.get("baseline") == commit and item.get("branch") == repo["defaultBranch"]
                and re.fullmatch("sha256:[0-9a-f]{64}", item.get("prd_digest", ""))
                and isinstance(production, dict)):
            raise RuntimeError("production requires a pinned default branch, PRD and project contract")
        target.update(prd_digest=item["prd_digest"], production=production)
    elif "prd_digest" in item and item["prd_digest"] != target["prd_digest"]:
        raise RuntimeError("custom PRD requires an explicit production contract")
    if trees is not None or production is not None:
        with tempfile.TemporaryDirectory() as folder:
            call(
                git
                + [
                    "clone",
                    "--quiet",
                    "--no-checkout",
                    "--depth",
                    "1",
                    "--branch",
                    branch,
                    "--no-tags",
                    "--",
                    url,
                    folder,
                ],
                env,
            )
            inspected = inspect_tree(folder, target)
            if trees is not None:
                trees.append(inspected)
    return target


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("targets", type=Path)
    parser.add_argument("--out", type=Path)
    parser.add_argument("--bin-dir", type=Path, default=REPO / "target/debug")
    parser.add_argument(
        "--inspect-tree",
        action="store_true",
        help="also check scaffold compatibility via a temporary, read-only clone",
    )
    opts = parser.parse_args()
    results = {
        "recorded": datetime.datetime.now(datetime.timezone.utc).isoformat(),
        "operation": "GET repo, GET branch, git ls-remote",
        "write_access": "not_checked",
        "verified": [],
        "unverified": [],
    }
    if opts.inspect_tree:
        results["trees"] = []
        results["operation"] += ", git clone --depth 1 --no-checkout, git ls-tree"
    for item in json.loads(opts.targets.read_text()):
        try:
            results["verified"].append(inspect(item, opts.bin_dir, results.get("trees")))
        except (RuntimeError, OSError, KeyError, ValueError, subprocess.SubprocessError) as exc:
            reason = str(exc) if isinstance(exc, RuntimeError) else type(exc).__name__
            results["unverified"].append({"id": item.get("id"), "reason": reason})
    report = json.dumps(results, ensure_ascii=False, indent=2)
    if opts.out:
        with opts.out.open("x") as f:
            f.write(report + "\n")
    print(report)
    raise SystemExit(int(not results["verified"] or bool(results["unverified"])))


if __name__ == "__main__":
    main()
