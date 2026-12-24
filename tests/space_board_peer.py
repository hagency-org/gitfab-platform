"""Disposable HTTP peer driven by the Rust Space tests over stdin.

No credentials, models, real project writes or external endpoints. Track the
wire format and idempotency independently of the client's local database.
"""

import json
import sys
from copy import deepcopy

from room_fixture import COORD, IMPL, OWNER, PROJECT, REVIEW, ROOM
from test_workspace import NATIVE, SECOND, SPACE, Workspace


class Board(Workspace):
    def __init__(self):
        super().__init__()
        self.saved = {}
        self.fail_once = False
        self.replayed = 0
        self.observed = set()

    def handle(self, method, path, query, token, data):
        base = f"{NATIVE}/projects/{PROJECT}/tasks"
        if path != base and not path.startswith(base + "/"):
            return super().handle(method, path, query, token, data)
        if method == "GET":
            assert token == "Bearer r"
            if path.endswith("/comments"):
                return super().handle(method, path, query, token, data)
            key = path.rsplit("/", 1)[1]
            self.observed.add(key)
            return {
                "task": self.tasks[key],
                "subtasks": [t for t in self.tasks.values() if t["parentId"] == key],
            }
        assert method == "POST" and token == "Bearer w"
        key = data["idempotencyKey"]
        assert 1 <= len(key) <= 128
        if key in self.saved:
            original, value = self.saved[key]
            assert original == [path, data]
            self.replayed += 1
            return value
        if path == base:
            fields = data["fields"]
            assert not fields.get("assigneeMxid")
            assert 1 <= len(fields["title"]) <= 240
            parent = fields.get("parentId")
            if parent:
                assert self.tasks[parent]["parentId"] is None
            idx = f"tsk_{len(self.tasks)}"
            item = dict(fields)
            item.update(
                id=idx,
                labels=sorted(set(fields["labels"])),
                parentId=parent,
                state=data["state"],
                projectId=PROJECT,
                version=1,
                archivedAt=None,
                createdBy=COORD,
                comments=[],
            )
            self.tasks[idx] = item
            response = {"task": item}
        else:
            if path.endswith("/move"):
                assert (
                    data["expectedVersion"]
                    == self.tasks[path.split("/")[-2]]["version"]
                )
            else:
                assert (
                    path.endswith("/comments")
                    and 0 < len(data["body"].encode()) <= 8192
                )
            response = super().handle(method, path, query, token, data)
        self.saved[key] = deepcopy(([path, data], response))
        # A durable create did occur. The client cannot use the incomplete acknowledgement.
        if self.fail_once and path == base and len(self.tasks) == 4:
            self.fail_once = False
            return {"ack": "incomplete"}
        return response

    def control(self, line):
        op, _, arg = line.strip().partition(" ")
        if op == "invalid":
            self.current = ROOM

            def send(sender, message, mentions, demo="DEMO-01"):
                return self.event(
                    sender,
                    {
                        "msgtype": "m.text",
                        "body": f"@工作坊 {demo} {message}",
                        "m.mentions": {"user_ids": mentions},
                    },
                )

            oversized = "界" * 1000 + "!"
            send(IMPL, oversized, [COORD])
            send(OWNER, oversized, [COORD, REVIEW])
            send(OWNER, oversized, [COORD], "DEMO-99")
            rejected = [
                send(OWNER, oversized, [COORD]),
                send(OWNER, "Bearer sensitive-placeholder", [COORD]),
                send(OWNER, "", [COORD]),
                send(OWNER, "界" * 1000, [COORD], "DEMO-05"),
            ]
            # A duplicate timeline delivery must reuse exactly one transaction.
            self.events.append(deepcopy(rejected[0]))
            accepted = send(OWNER, "界" * 1000, [COORD])
            return {
                "rejected": [e["event_id"] for e in rejected],
                "accepted": accepted["event_id"],
            }
        if op in {"request", "review-request"}:
            self.current = SECOND if op == "review-request" else ROOM
            text = f"@工作坊 {arg} 核对项目变更并保留现有功能"
            if arg == "DEMO-05":
                text += "规" * 960
            return self.event(
                OWNER,
                {
                    "msgtype": "m.text",
                    "body": text,
                    "m.mentions": {"user_ids": [COORD]},
                },
            )
        if op in {"wrong", "approve"}:
            card = next(
                e
                for e in reversed(self.events)
                if "org.octos.approval_request" in e["content"]
            )
            self.current = ROOM
            if op == "wrong":
                self.answer(card, sender=IMPL)
                self.current = SECOND
                self.answer(card)
                self.current = ROOM
                self.answer(card)
                self.events[-1]["content"]["org.octos.approval_response"][
                    "tool_args_digest"
                ] = "other"
            else:
                self.answer(card)
                self.answer(card)
        elif op == "lose":
            self.fail_once = True
        elif op == "leave":
            self.invited.add(ROOM)
        elif op == "rejoin":
            self.invited.clear()
        elif op == "tamper":
            self.previous_title = self.tasks["tsk_1"]["title"]
            self.tasks["tsk_1"]["title"] = "人工修改"
        elif op == "restore":
            self.tasks["tsk_1"]["title"] = self.previous_title
        elif op == "suspend":
            self.no_reviewer.add(ROOM)
        elif op == "suspend-review":
            self.no_reviewer.add(SECOND)
        elif op in {"wrong-release", "recover-release"}:
            card = next(
                event for event in reversed(self.events)
                if event["content"].get("io.gitfab.task.v1", {}).get("stage") == "manual"
            )
            assert card["room_id"] == ROOM
            assert arg in card["content"]["body"]
            relation = {"rel_type": "m.thread",
                        "event_id": card["content"]["m.relates_to"]["event_id"],
                        "m.in_reply_to": {"event_id": card["event_id"]}}
            reply = {"msgtype": "m.text", "m.relates_to": relation, "body": arg}
            if op == "wrong-release":
                self.current = SECOND
                self.event(OWNER, reply)
                self.current = ROOM
                self.event(REVIEW, reply)
                self.event(OWNER, {**reply, "body": arg + "0"})
            else:
                self.current = ROOM
                self.event(OWNER, reply)
                self.event(OWNER, reply)
        elif op == "edit-review":
            response = next(
                event for event in reversed(self.events)
                if event["room_id"] == SECOND and event["sender"] == REVIEW
            )
            response["content"]["body"] = "not the approved response"
        elif op == "resume":
            self.no_reviewer.clear()
        elif op == "edit":
            self.events[1]["content"]["org.octos.approval_request"]["summary"] = "已替换"
        elif op != "snapshot":
            raise ValueError("unknown test command")
        return {
            "tasks": list(self.tasks.values()),
            "observed": sorted(self.observed),
            "replayed": self.replayed,
            "delivery": self.delivery,
            "notices": [
                e for e in self.sent.values() if e["content"]["msgtype"] == "m.notice"
            ],
            "assignments": len(self.assigned),
        }


if __name__ == "__main__":
    room = Board()
    room.start()
    try:
        print(
            json.dumps(
                {
                    "base": room.base,
                    "owner": OWNER,
                    "coordinator": COORD,
                    "space": SPACE,
                    "project": PROJECT,
                    "room": ROOM,
                    "impl": IMPL,
                    "review": REVIEW,
                }
            ),
            flush=True,
        )
        for command in sys.stdin:
            if room.errors:
                raise RuntimeError(room.errors)
            print(json.dumps(room.control(command)), flush=True)
    finally:
        room.close()
