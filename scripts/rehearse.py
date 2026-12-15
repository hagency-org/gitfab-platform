#!/usr/bin/env python3
"""Run a full private lab rehearsal on request. Never uses a production profile or the desktop lab."""

import argparse
import fcntl
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time

from setup import REPO, PROJECTS, sha
from verify_suite import ENV, write
from workshop import Lab


def require(value, reason):
    if not value:
        raise RuntimeError(reason)


PYTHON = [sys.executable, "-B"]


def read(path):
    return json.loads(path.read_bytes())


def check_lab(home):
    lab = Lab(home)
    state = lab.s
    require(
        state["managed"] and state["mode"] == "rehearsal" and state["matrix"] != 8098,
        "use a dedicated workshop.py init profile",
    )
    config = read(home / "config.json")
    gateway = config["hagency"]
    private = read(lab.svc / "lab.json")
    require(
        lab.svc == home / "hagency"
        and lab.svc.resolve() == lab.svc
        and gateway["base"] == lab.mx == private["base"]
        and gateway["room"] == private["room"]
        and gateway["project"] == private["project"]
        and config["owner"] == private["owner"] == f"@gitfab_lab_owner:localhost:{state['matrix']}"
        and gateway["coordinator"]
        == private["coordinator"]
        == f"@gitfab_coordinator:localhost:{state['matrix']}"
        and Path(gateway["token_file"]).parent == lab.svc
        and config["registry"] == f"127.0.0.1:{state['registry']}/gitfab-{lab.instance}",
        "lab does not own all resources",
    )
    require(lab.app_ready() and lab.matrix_ready(), "start the isolated lab first")
    return lab


def rejected_input(state, task, ident, all_runs, records):
    """Only a human-selected, exhausted baseline task without any publication can be replaced."""
    step = state.get("in_flight", {})
    r = task["run"]
    demo = r["project"]["id"]
    candidates = [
        v["id"] for v in all_runs if v["project"]["id"] == demo and v["id"] not in step.get("seen", [])
    ]
    require(
        step.get("step") == ["primary", demo]
        and candidates == [ident]
        and r["id"] == ident
        and demo not in state["primary"],
        "wrong replacement task or ambiguous previous result",
    )
    require(
        r["mode"] == "rehearsal"
        and r["input"]["matrix"]
        and r["stage"] == "manual"
        and not task["pending"]
        and r["round"] == 2
        and r["retry"] is None
        and r["review"]["verdict"] == "reject"
        and r["release"] is None
        and r["deployment"] is None
        and not r.get("rollback"),
        "only a stopped, unpublished, rejected rehearsal task is eligible",
    )
    failures = [
        record
        for record in records
        if record["command"] == "run-project"
        and record["mode"] == "rehearsal"
        and not record["ok"]
        and record["failure_stage"] == "wait_for_completion"
        and len(record["projects"]) == 1
        and record["projects"][0].get("run") == ident
        and record["projects"][0].get("stage") == "manual"
    ]
    require(len(failures) == 1, "missing or ambiguous original failure report")
    return dict(
        run=ident, project=demo, board_id=task["board_id"], report=failures[0]["acceptance_run_id"]
    )


def main():
    os.umask(0o077)
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--home", type=Path, required=True)
    p.add_argument("--output", type=Path, required=True, help="new private output directory")
    p.add_argument(
        "--resume", action="store_true", help="continue from an existing successful checkpoint"
    )
    p.add_argument(
        "--replace-rejected",
        metavar="TASK_ID",
        help="after inspection, preserve a stopped unpublished primary and start a new task",
    )
    a = p.parse_args()
    require(
        not a.replace_rejected or (a.resume and re.fullmatch("gf-[a-f0-9]{20}", a.replace_rejected)),
        "replacement requires --resume and a specific task",
    )
    home = a.home.resolve()
    out = a.output.resolve()
    lab = check_lab(home)
    guard = (home / "rehearsal.lock").open("a")
    fcntl.flock(guard, fcntl.LOCK_EX | fcntl.LOCK_NB)
    env = dict(ENV, **{k: v for k, v in lab.env.items() if k.startswith("GITFAB_")})
    env.update(GITFAB_HOME=str(home), GITFAB_BIN_DIR=str(lab.bin), PYTHONDONTWRITEBYTECODE="1")
    env.pop("GITFAB_LIVE_WRITE", None)
    out.mkdir(parents=True, exist_ok=a.resume)
    checkpoint = out / "checkpoint.json"
    signature = sha((home / "config.json").read_bytes())
    state = (
        read(checkpoint)
        if a.resume
        else {"schema": "gitfab.rehearsal.v1", "config_digest": signature, "primary": {}, "rollback": {}}
    )
    require(state["config_digest"] == signature, "wrong rehearsal profile")
    reports = out / "reports"

    def save():
        tmp = checkpoint.with_suffix(".new")
        tmp.write_text(json.dumps(state, ensure_ascii=False, indent=2) + "\n")
        tmp.replace(checkpoint)

    def call(*cmd, timeout=1900):
        result = subprocess.run(cmd, cwd=REPO, env=env, capture_output=True, timeout=timeout)
        if result.returncode:
            try:
                response = json.loads(result.stdout)
                why = f"{response['failure_stage']} / {response['acceptance_run_id']}"
            except (ValueError, TypeError, KeyError):
                why = "see private instance diagnostics"
            raise RuntimeError(
                f"{Path(cmd[2] if cmd[0] == sys.executable else cmd[0]).name} failed ({result.returncode}), {why}"
            )
        return result.stdout

    def step(name, *args):
        print(name, *args, flush=True)
        data = json.loads(call(REPO / "acceptance" / (name + ".sh"), *args, "--reports", reports))
        require(data["ok"] and data["mode"] == "rehearsal", "bad command result")
        return data

    def status():
        return json.loads(call(lab.bin / "gitfab-platform", "--home", home, "status"))

    def issue(kind, demo, func):
        # Resolve a prior interruption conservatively. A command may already have created the task.
        tasks = state[kind]
        if demo in tasks:
            return tasks[demo]
        if "in_flight" in state:
            previous = state["in_flight"]
            require([kind, demo] == previous["step"], "unexpected checkpoint")
            new = [r for r in status() if r["id"] not in previous["seen"] and r["project"]["id"] == demo]
            if new:
                require(len(new) == 1, "ambiguous previous request")
                r = new[0]
                expected = "complete" if kind == "primary" else "rolled_back"
                require(r["stage"] == expected, "check the pending task in the workshop before resuming")
                result = r["id"]
                if kind == "primary":
                    step("run-project", demo, "--run", result)
                else:
                    require(
                        (home / (result + "-rollback.json")).is_file(),
                        "missing rollback challenge, inspect the task",
                    )
            else:
                raise RuntimeError(
                    "previous request outcome unknown, inspect the room before a new batch"
                )
        else:
            state["in_flight"] = {"step": [kind, demo], "seen": [r["id"] for r in status()]}
            save()
            result = func()
        require(re.fullmatch("gf-[a-f0-9]{20}", result), "unexpected task")
        tasks[demo] = result
        del state["in_flight"]
        save()
        return result

    if not a.resume:
        state["started_epoch"] = int(time.time())
        save()
    require(not state.get("completed_epoch"), "batch already complete")
    if a.replace_rejected:
        old = a.replace_rejected
        task = json.loads(call(lab.bin / "gitfab-platform", "--home", home, "status", old))
        rec = rejected_input(state, task, old, status(), [read(f) for f in reports.glob("ac-*.json")])
        original = home / "memory" / old / "events.jsonl"
        verified = json.loads(call(lab.bin / "gitfab", "verify", "--keys", home / "keys", original))
        require(verified["ok"], "invalid failed task journal")
        rec["events_digest"] = sha(original.read_bytes())
        state.setdefault("rejected", []).append(rec)
        del state["in_flight"]
        save()
        print("Preserved rejected task", old, "before a separate request", flush=True)
    step("preflight")
    for idx, (_, backend) in enumerate(PROJECTS, 1):
        demo = f"DEMO-{idx:02}"
        task = issue(
            "primary",
            demo,
            lambda: step("run-project", demo, "--backend", backend, "--lab")["projects"][0]["run"],
        )
        installation = home / ("install-" + task + ".json")
        if not installation.exists():
            print("install", demo, task, flush=True)
            install = json.loads(
                call(
                    *PYTHON, REPO / "scripts/lab_install.py", task, "--home", home, "--bin-dir", lab.bin
                )
            )
            require(install["run"] == task and install["ok"], "installation failed")
            write(installation, install)
        if demo not in state["rollback"] and "in_flight" not in state:
            step("verify-release", demo, "--run", task)

        def rollback():
            print("approval challenges + rollback", demo, task, flush=True)
            call(*PYTHON, REPO / "scripts/lab_rollback.py", "--home", home, task, timeout=2400)
            records = [
                r
                for r in map(read, home.glob("gf-*-rollback.json"))
                if r["previous"] == task and r["ok"]
            ]
            require(len(records) == 1, "missing or ambiguous rollback result")
            return records[0]["run"]

        issue("rollback", demo, rollback)
    primary = list(state["primary"].values())
    extra = list(state["rollback"].values())
    for task in primary:
        step("verify-events", "--negative", "--run", task)
    step("verify-ledger", "DEMO-05", "--run", primary[4])
    step("verify-blackbox", "DEMO-02", "--run", primary[1])
    board = out / "board.json"
    if not board.exists():
        print("Hagency readback and idempotency", flush=True)
        call(
            *PYTHON,
            REPO / "scripts/lab_audit.py",
            *primary,
            *extra,
            "--out",
            board,
            "--probe-idempotency",
            "--require-index",
        )
    require(
        all(r["matched_download"] and r["create_replay"] and r["comment_replay"] for r in read(board))
        and [r["run"] for r in read(board)] == primary + extra,
        "board audit incomplete",
    )
    suite = out / "suite"
    evidence = out / "evidence"
    for name, target, args in [
        (
            "verify_suite",
            suite,
            ["--runs", *primary, "--output", suite, *(s for run in extra for s in ["--rollback", run])],
        ),
        ("evidence", evidence, ["--suite", suite, "--reports", reports, "--out", evidence]),
    ]:
        script = REPO / "scripts" / (name + ".py")
        print("collect + verify", name, flush=True)
        if not target.exists():
            call(*PYTHON, script, "--home", home, "--bin-dir", lab.bin, *args)
        call(*PYTHON, script, "--offline", target, "--keys", home / "keys", "--bin-dir", lab.bin)
    require([r["run"] for r in read(evidence / "index.json")] == primary, "wrong batch")
    state["completed_epoch"] = int(time.time())
    save()
    print(
        json.dumps(
            {
                "ok": True,
                "mode": "rehearsal",
                "projects": len(primary),
                "rollbacks": len(extra),
                "pairs": sum(r["verified_thread_and_comment_pairs"] for r in read(board)),
                "seconds": state["completed_epoch"] - state["started_epoch"],
            }
        )
    )


if __name__ == "__main__":
    try:
        main()
    except (OSError, RuntimeError, ValueError, KeyError, TypeError, subprocess.SubprocessError) as e:
        sys.exit(str(e) if isinstance(e, RuntimeError) else type(e).__name__)
