#!/usr/bin/env python3
"""Read back a closed lab task and optionally probe idempotency in the dedicated private test Space."""

import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
from urllib.parse import quote

from lab_event import call, lab
from lab_run import state, HTTP, BASE
from local_hagency import SCOPE, mx, lab_token, NAMES


def ensure(test, reason):
    if not test:
        raise RuntimeError(reason)


def denied(action, expected):
    try:
        action()
    except RuntimeError as e:
        if not any(word in str(e) for word in expected):
            raise
        return str(e).split(" -> ")[-1]
    raise RuntimeError("server should have refused this request")


def audit(ident, probe, index):
    s = state(ident)["selected"]
    r = s["run"]
    ensure(
        r["input"]["matrix"]
        and r["input"]["room"] == lab["room"]
        and r["input"]["sender"] == lab["owner"]
        and r["mode"] == "rehearsal"
        and r["id"] == ident
        and r["stage"] in ("complete", "rolled_back")
        and not s["pending"],
        "only an isolated completed run can be verified",
    )
    grants = {}
    for name in NAMES:
        token = lab_token(name)
        reply = mx.call(token, "POST", "/sessions/pasion", {"accessToken": token}, base=SCOPE)
        ensure(reply["mxid"] in (lab["owner"], lab["coordinator"], lab["outsider"]), "identity mismatch")
        grants[reply["mxid"]] = reply["token"]

    def board(path, command=None, actor=None):
        return mx.call(
            grants[actor or lab["owner"]],
            "POST" if command else "GET",
            "/projects/" + lab["project"] + path,
            command,
            base=SCOPE,
        )

    task_id = s["board_id"]
    path = "/tasks/" + task_id
    detail = board(path)
    task = detail["task"]
    ensure(
        task["id"] == task_id
        and task["state"] == "done"
        and task["createdBy"] == lab["coordinator"]
        and r["input"]["root"] in task["description"],
        "unexpected task",
    )
    rows = {}
    cursor = 0
    while True:
        page = board(path + f"/comments?limit=100&after={cursor}")
        rows.update({item["id"]: item for item in page["items"]})
        if not page["hasMore"]:
            break
        ensure(page["next"] > cursor, "invalid comment cursor")
        cursor = page["next"]
    history = [entry for entry in s["events"] if entry["action"] != "readback_verified"]
    ensure(len(history) == len(rows) == task["commentCount"], "unexpected number of comments")
    for e in history:
        comment = rows[e["comment"]]
        msg = call("GET", "/event/" + quote(e["thread"], safe=""))
        card = msg["content"]["io.gitfab.task.v1"]
        ensure(
            msg["sender"] == comment["author"] == lab["coordinator"]
            and msg["content"]["body"] == comment["body"]
            and card["board_id"] == task_id
            and card["version"] == e["revision"]
            and card["task_id"] == ident
            and msg["content"]["m.relates_to"]["event_id"] == r["input"]["root"],
            "thread and board differ",
        )
    last = rows[history[-1]["comment"]]["body"]
    deployed = r["rollback"] or r["deployment"]
    for value in [
        r["build"]["sha"],
        r["build"]["pr"],
        r["build"]["report"],
        r["release"]["url"],
        deployed["image_ref"],
        deployed["sbom_digest"],
        "view=audit&run=" + ident,
    ]:
        ensure(value in last, "final result missing a link or digest")
    report = {
        "run": ident,
        "project": r["project"]["id"],
        "state": task["state"],
        "board_id": task_id,
        "mode": "rehearsal",
        "verified_thread_and_comment_pairs": len(rows),
        "result_links": True,
        "revision": r["version"],
    }
    if index:
        with HTTP.open(BASE + "evidence?run=" + ident, timeout=30) as res:
            record = json.load(res)["handoff"]
        ensure(record is not None, "no attachment readback")
        matches = [a for a in detail["attachments"] if a["filename"] == record["filename"]]
        ensure(
            len(matches) == 1
            and matches[0]["createdBy"] == lab["coordinator"]
            and matches[0]["id"] == record["attachment"],
            "missing or duplicate index",
        )
        attachment = board(path + "/attachments/" + record["attachment"])
        data = json.loads(base64.b64decode(attachment["data"], validate=True))
        ensure(data == record["index"] and data["report"]["board_id"] == task_id, "different index")
        url = BASE + f"bundle?run={ident}&revision={r['version']}"
        ensure(data["download"] == url, "wrong download URL")
        with HTTP.open(url, timeout=60) as res:
            ensure(
                data["bundle_digest"] == "sha256:" + hashlib.sha256(res.read()).hexdigest(),
                "wrong bundle",
            )
        report.update(attachment=record["attachment"], matched_download=True)
    if probe:
        user = lab["coordinator"]
        fields = {
            "title": task["title"],
            "description": task["description"],
            "labels": ["GitFab", r["project"]["id"]],
        }
        cmd = {"idempotencyKey": ident + "-create", "state": "todo", "fields": fields}
        replay = board("/tasks", cmd, user)
        ensure(replay["task"]["id"] == task_id, "replay returned a different task")
        report["create_replay"] = True
        wrong = {**cmd, "fields": {**fields, "title": "idempotency-conflict-check"}}
        report["create_conflict"] = denied(
            lambda: board("/tasks", wrong, user), ["409 board_idempotency_conflict"]
        )
        e = history[-1]
        comment = {"idempotencyKey": f"{ident}-v{e['revision']}-comment", "body": last}
        ensure(
            board(path + "/comments", comment, user)["comment"]["id"] == e["comment"],
            "different comment",
        )
        report["comment_replay"] = True
        report["comment_conflict"] = denied(
            lambda: board(path + "/comments", {**comment, "body": "conflict probe"}, user),
            ["409 board_idempotency_conflict"],
        )
        outside = lab["outsider"]
        errors = ["401 project_membership_required", "403", "404"]
        report["nonmember_read"] = denied(lambda: board(path, actor=outside), errors)
        report["nonmember_write"] = denied(lambda: board(path + "/comments", comment, outside), errors)
        current = board(path)["task"]
        ensure(
            current["commentCount"] == task["commentCount"] and current["version"] == task["version"],
            "replays mutated the task",
        )
    print(ident, "confirmed", len(rows), "thread + comment pairs", flush=True)
    return report


if __name__ == "__main__":
    os.umask(0o077)
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("runs", nargs="+")
    p.add_argument("--probe-idempotency", action="store_true")
    p.add_argument("--require-index", action="store_true")
    p.add_argument("--out", type=Path)
    args = p.parse_args()
    rows = [audit(ident, args.probe_idempotency, args.require_index) for ident in args.runs]
    result = json.dumps(rows, indent=2)
    if args.out:
        with args.out.open("x") as f:
            f.write(result + "\n")
    else:
        print(result)
