#!/usr/bin/env python3
"""Exercise the real Matrix API in an isolated local lab. Human responses are test fixtures."""

import argparse
import json
import time
import urllib.parse
import urllib.request
import os
from lab_event import create, respond, lab

HTTP = urllib.request.build_opener(urllib.request.ProxyHandler({}))
BASE = "http://127.0.0.1:" + str(int(os.environ.get("GITFAB_APP_PORT", "17867"))) + "/api/"


def state(run=""):
    with HTTP.open(
        BASE + "state?" + urllib.parse.urlencode({"run": run}) if run else BASE + "state", timeout=10
    ) as res:
        result = json.load(res)
    if (
        result["mode"] != "rehearsal"
        or result["coordinator"] != lab["coordinator"]
        or result["room"] != lab["room"]
    ):
        raise RuntimeError("requires the dedicated loopback rehearsal")
    return result


def launch(project, request):
    before = {r["id"] for r in state()["runs"]}
    root = create(project, request)
    print(project, "root", root, flush=True)
    end = time.monotonic() + 60
    while time.monotonic() < end:
        for row in state()["runs"]:
            if row["id"] in before or row["pending"]:
                continue
            selected = state(row["id"])["selected"]
            run = selected["run"]
            if run["input"]["root"] != root:
                continue
            if (
                run["stage"] != "awaiting_spec"
                or run["version"] != 1
                or run["input"]["project"] != project
            ):
                raise RuntimeError("unexpected initial spec")
            event = selected["events"][0]["thread"]
            print(
                "id",
                run["id"],
                "board",
                selected["board_id"],
                "test approval",
                respond(event, "approve"),
                flush=True,
            )
            return run["id"]
        time.sleep(1)
    raise TimeoutError("no task appeared")


def wait(run_id):
    end = time.monotonic() + 1800
    last = None
    while time.monotonic() < end:
        data = state(run_id)["selected"]
        run = data["run"]
        stage = run["stage"]
        if last != stage:
            print(run_id, stage, run.get("reason") or "", flush=True)
            last = stage
        if stage in ("manual", "failed", "needs_revision"):
            raise RuntimeError("manual review required")
        if stage == "complete" and not data["pending"]:
            # readback_verified is the local receipt for the previous Hagency write.
            if (
                data["events"][-1]["action"] != "readback_verified"
                or not data["board_id"]
                or not all(
                    e["thread"] and e["comment"]
                    for e in data["events"]
                    if e["action"] != "readback_verified"
                )
            ):
                raise RuntimeError("missing readback")
            print("completed", run["deployment"]["tag"], run["deployment"]["sha"], flush=True)
            return
        time.sleep(2)
    raise TimeoutError("no terminal state")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("project", nargs="+", choices=[f"DEMO-{i:02}" for i in range(1, 6)])
    parser.add_argument(
        "--request", default="依照本轮锁定的 PRD 运行全部验收用例，部署通过验证的镜像并回写任务。"
    )
    args = parser.parse_args()
    for demo in args.project:
        wait(launch(demo, args.request))
