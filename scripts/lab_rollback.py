#!/usr/bin/env python3
"""Exercise rejection, revision, stale response, successful redeployment and pinned rollback.
Restricted to the private loopback fixture. Never use this to represent a real Human decision.
"""

import argparse
import hashlib
import json
import os
import subprocess
from setup import REPO
from pathlib import Path
import time
import uuid
from urllib.request import Request
from urllib.error import HTTPError

from lab_event import create, respond
from lab_run import state, wait, HTTP, BASE
from verify_suite import require, health, write


def poll(fn, seconds=75):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        item = fn()
        if item:
            return item
        time.sleep(1)
    raise TimeoutError("fixture operation did not reach the expected state")


def run(home, previous):
    config = json.loads((home / "config.json").read_bytes())
    require(
        config["mode"] == "rehearsal" and BASE == config["public_url"] + "/api/", "wrong test instance"
    )
    old = state(previous)["selected"]["run"]
    require(old["stage"] == "complete" and old["input"]["matrix"], "expected a deployed demo")
    project = old["project"]["id"]
    actual = old["deployment"]
    port = old["project"]["port"]
    health(port, {"project": project, "version": actual["tag"], **actual})
    root = create(project, "验证第二版 Spec，经批准后部署新版本，核对签名回执并回退。")

    def locate():
        for row in state()["runs"]:
            if row["project"] != project or row["pending"]:
                continue
            s = state(row["id"])["selected"]
            if s["run"]["input"]["root"] == root:
                return s

    first = poll(locate)
    ident = first["run"]["id"]
    source = first["events"][0]["thread"]
    print("Rollback test", ident, flush=True)

    def change(r, action):
        data = dict(run=r["id"], version=r["version"], key=str(uuid.uuid4()), action=action)
        headers = {
            "Content-Type": "application/json",
            "Authorization": "Bearer " + (home / "operator.token").read_text().strip(),
        }
        with HTTP.open(
            Request(BASE + "decision", data=json.dumps(data).encode(), headers=headers), timeout=15
        ) as res:
            return json.load(res)

    def stopped(stage):
        s = state(ident)["selected"]
        if s["run"]["stage"] == stage and not s["pending"]:
            return s

    def evidence():
        with HTTP.open(BASE + "evidence?run=" + ident, timeout=30) as res:
            return json.load(res).get("handoff")

    def download(index):
        url = BASE + f"bundle?run={ident}&revision={index['revision']}"
        require(url == index["download"], "unexpected URL")
        with HTTP.open(url, timeout=30) as res:
            require(
                "sha256:" + hashlib.sha256(res.read()).hexdigest() == index["bundle_digest"],
                "archive changed",
            )

    receipt = {
        "mode": "rehearsal",
        "actor": "fixture",
        "project": project,
        "run": ident,
        "previous": previous,
    }
    try:
        change(
            first["run"],
            dict(op="decide", revision=1, approve=True, spec_digest=first["run"]["spec"]["digest"]),
        )
    except HTTPError as ex:
        require(ex.code in (400, 403), "unexpected error")
        receipt["operator_approval_rejected"] = ex.code
    else:
        raise RuntimeError("operator bypassed the room approval")
    receipt["invalid_digest"] = respond(source, "approve", True)
    receipt["deny"] = respond(source, "deny")
    rejected = poll(lambda: stopped("needs_revision"))
    require(
        rejected["run"]["version"] == 2
        and not rejected["run"]["build"]
        and not (home / "work" / ident).exists(),
        "job ran before approval",
    )
    response = change(
        rejected["run"],
        dict(
            op="revise",
            body=first["run"]["spec"]["body"] + "\n\n补充验收条件\n保留上一个健康版本和本次部署的回执。",
        ),
    )
    require(response["stage"] == "awaiting_spec", "missing revised spec")
    revised = poll(lambda: stopped("awaiting_spec"))
    event = revised["events"][-1]["thread"]
    require(
        event != source
        and revised["run"]["spec"]["revision"] == 2
        and revised["run"]["spec"]["digest"] != first["run"]["spec"]["digest"],
        "unchanged approval binding",
    )
    receipt["stale_approval"] = respond(source, "approve")
    receipt["new_approval"] = respond(event, "approve")
    receipt["duplicate_approval"] = respond(event, "approve")
    wait(ident)
    complete = state(ident)["selected"]
    require(
        complete["run"]["spec"]["approval_event"] == receipt["new_approval"]
        and sum(e["action"] == "spec_approved" for e in complete["events"]) == 1,
        "wrong authorization",
    )
    live = complete["run"]["deployment"]
    require(live["previous"] == actual["tag"] and live["sha"] != actual["sha"], "wrong predecessor")
    receipt["before"] = health(port, {"project": project, "version": live["tag"], **live})
    index = poll(evidence, 120)["index"]
    receipt["before_digest"] = index["bundle_digest"]
    download(index)
    result = subprocess.run(
        [REPO / "acceptance/rollback.sh", project, "--home", home, "--run", ident, "--timeout", "300"],
        capture_output=True,
        timeout=350,
    )
    command = json.loads(result.stdout)
    receipt["rollback_command_id"] = command["acceptance_run_id"]
    require(
        result.returncode == 0 and command["ok"],
        "rollback.sh failed at " + str(command.get("failure_stage")),
    )
    reverted = poll(lambda: stopped("rolled_back"), 300)
    rollback = reverted["run"]["rollback"]
    require(
        rollback["tag"] == actual["tag"]
        and rollback["sha"] == actual["sha"]
        and rollback["image"] == actual["image"],
        "rollback drift",
    )
    receipt["after"] = health(port, {"project": project, "version": actual["tag"], **actual})
    newer = poll(evidence, 120)["index"]
    receipt["after_digest"] = newer["bundle_digest"]
    require(
        index["revision"] < newer["revision"] and receipt["before_digest"] != receipt["after_digest"],
        "revision mismatch",
    )
    download(index)
    download(newer)
    receipt["old_and_new_downloads_verified"] = True
    receipt["ok"] = True
    return receipt


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("previous", help="previous healthy demo run")
    parser.add_argument("--home", type=Path, default=Path("var/main"))
    args = parser.parse_args()
    result = run(args.home, args.previous)
    write(args.home / (result["run"] + "-rollback.json"), result)
    print(json.dumps(result, ensure_ascii=False, indent=2))
