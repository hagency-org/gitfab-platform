#!/usr/bin/env python3
"""Prepare one non-authorizing draft from a pinned Git tree. No network, tokens, database or checkout."""

import argparse
import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

import increment
import increment_gate
import project_ci
from runner_link import encode, strict
from setup import REPO, fixture_digest, sha

import production


def assemble(code, project, request):
    label = project["id"]
    production.require(
        re.fullmatch("DEMO-0[1-5]", label)
        and fixture_digest(REPO / "acceptance" / "fixtures" / label)
        == project["tests_digest"],
        "unexpected project or updated cases",
    )
    files = production.snapshot(code, project["baseline"])
    production.verify(files, project)
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder) / "sources"
        project_ci.export_files(files, root)
        current, _ = increment.read_sources(root)
        return {
            "project": project,
            "request": request,
            "instructions": increment.IMPLEMENT,
            "prd": files["PRD.md"].decode(),
            "current": current,
            "scaffold": {
                name: files[name].decode()
                for name in ("Cargo.toml", "src/runtime.rs")
                if name in files
            },
        }


def render(code, project, request, binary):
    data = assemble(code, project, request)
    tool = (binary / "gitfab-platform").resolve(strict=True)
    proc = subprocess.run(
        [tool, "preview"],
        input=encode(data),
        capture_output=True,
        check=True,
        env={"PATH": os.environ["PATH"]},
        timeout=15,
    )
    draft = strict(proc.stdout)
    production.require(
        draft["schema"] == "gitfab.preview.v1"
        and draft["mode"] == "preview"
        and draft["project"] == project["id"]
        and draft["baseline"] == project["baseline"]
        and sha(draft["body"].encode()) == draft["draft_digest"]
        and project["production"]["protected_digest"] in draft["body"]
        and project["production"]["proposal_digest"] in draft["body"]
        and increment_gate.digest(project["id"]) in draft["body"],
        "unexpected preview",
    )
    return draft


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--code", type=Path, required=True)
    parser.add_argument(
        "--baseline", type=Path, required=True, help="JSON produced by preflight.py"
    )
    parser.add_argument(
        "--project", choices=[f"DEMO-0{i}" for i in range(1, 6)], required=True
    )
    parser.add_argument("--request", required=True)
    parser.add_argument("--bin-dir", type=Path, default=REPO / "target/debug")
    args = parser.parse_args()
    baseline = strict(args.baseline.read_bytes())
    matches = [p for p in baseline["verified"] if p["id"] == args.project]
    production.require(
        len(matches) == 1 and not baseline["unverified"], "check the baseline first"
    )
    print(
        json.dumps(
            render(args.code, matches[0], args.request, args.bin_dir),
            ensure_ascii=False,
            indent=2,
        )
    )


if __name__ == "__main__":
    os.umask(0o077)
    os.environ["GIT_NO_LAZY_FETCH"] = "1"
    os.environ["GIT_ALLOW_PROTOCOL"] = ""
    try:
        main()
    except (
        KeyError,
        ValueError,
        OSError,
        UnicodeError,
        subprocess.SubprocessError,
    ) as error:
        print(
            f"Preview unavailable ({type(error).__name__}). Check the source, request, pin and message size.",
            file=sys.stderr,
        )
        sys.exit(2)
