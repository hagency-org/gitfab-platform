#!/usr/bin/env python3
"""Recheck existing deployments against a signed five-project suite. Never starts a new task or rolls back."""

import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys

from setup import REPO
from verify_suite import offline, require


def main():
    os.umask(0o077)
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--home", type=Path, required=True)
    p.add_argument("--suite", type=Path, required=True)
    p.add_argument("--reports", type=Path, required=True)
    p.add_argument("--bin-dir", type=Path, default=REPO / "target/debug")
    a = p.parse_args()
    offline(a.suite, a.home / "keys", a.bin_dir)
    suite = json.loads((a.suite / "summary.json").read_bytes())
    cfg = json.loads((a.home / "config.json").read_bytes())
    require(suite["mode"] == cfg["mode"], "profile mismatch")
    runs = suite["runs"][:5]
    require(
        len(runs) == 5 and all(re.fullmatch("gf-[a-f0-9]{20}", r["run"]) for r in runs),
        "expected five signed primary runs",
    )
    a.reports.mkdir(mode=0o700, parents=True, exist_ok=False)

    def check(name, *args):
        result = subprocess.run(
            [
                REPO / "acceptance" / (name + ".sh"),
                *args,
                "--home",
                a.home,
                "--bin-dir",
                a.bin_dir,
                "--reports",
                a.reports,
            ],
            capture_output=True,
            timeout=1900,
        )
        record = json.loads(result.stdout)
        print(
            name,
            record["project_id"] or "ALL",
            record["acceptance_run_id"],
            "OK" if record["ok"] else record["failure_stage"],
            flush=True,
        )
        require(result.returncode == 0 and record["ok"], "see the individual report")

    check("preflight")
    for r in runs:
        check("run-project", r["project"], "--run", r["run"])
        check("verify-release", r["project"], "--run", r["run"])
    check("verify-events", "--negative")
    check("verify-ledger", "DEMO-05", "--run", runs[4]["run"])
    check("verify-blackbox", "DEMO-02", "--run", runs[1]["run"])


if __name__ == "__main__":
    try:
        main()
    except (OSError, RuntimeError, KeyError, ValueError, subprocess.SubprocessError) as e:
        sys.exit("Recheck stopped: " + (str(e) if isinstance(e, RuntimeError) else type(e).__name__))
