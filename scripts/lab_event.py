#!/usr/bin/env python3
"""Local integration test driver, limited to dedicated loopback lab accounts and room."""

import argparse
import json
import sys
import uuid
from urllib.parse import quote

sys.dont_write_bytecode = True
from local_hagency import PATH, mx, PORT, lab_token

lab = json.loads(PATH.read_text())
if (
    lab["owner"] != f"@gitfab_lab_owner:localhost:{PORT}"
    or lab["coordinator"] != f"@gitfab_coordinator:localhost:{PORT}"
    or lab["base"] != mx.BASE
):
    raise RuntimeError("not the isolated GitFab lab")


def call(method, path, body=None):
    return mx.call(
        lab_token("gitfab_lab_owner"), method, "/rooms/" + quote(lab["room"], safe="") + path, body
    )


def post(body, txn):
    return call("PUT", "/send/m.room.message/" + quote(txn, safe=""), body)["event_id"]


def create(project, request):
    body = {
        "msgtype": "m.text",
        "body": f"{lab['coordinator']} {project} {request}",
        "m.mentions": {"user_ids": [lab["coordinator"]]},
    }
    key = "test-" + uuid.uuid4().hex
    event = post(body, key)
    assert post(body, key) == event
    return event


def respond(event, decision, invalid=False):
    msg = call("GET", "/event/" + quote(event, safe=""))
    assert msg["sender"] == lab["coordinator"]
    approval = msg["content"]["org.octos.approval_request"]
    assert approval["authorized_approvers"] == [lab["owner"]]
    return post(
        {
            "msgtype": "m.text",
            "body": "[Approval: " + decision + "] " + approval["title"],
            "org.octos.target_user_id": lab["coordinator"],
            "m.relates_to": {"m.in_reply_to": {"event_id": event}},
            "org.octos.approval_response": {
                "request_id": approval["request_id"],
                "decision": decision,
                "source_event_id": event,
                "tool_args_digest": "invalid" if invalid else approval["tool_args_digest"],
            },
        },
        "test-" + uuid.uuid4().hex,
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("action", choices=["create", "approve", "deny", "stale"])
    parser.add_argument("ref", help="DEMO ID or approval request Matrix event ID")
    parser.add_argument("--request", default="按冻结 PRD 实现功能并验证版本、签名及回退。")
    args = parser.parse_args()
    if args.action == "create":
        print(create(args.ref, args.request))
    else:
        print(respond(args.ref, "deny" if args.action == "deny" else "approve", args.action == "stale"))
