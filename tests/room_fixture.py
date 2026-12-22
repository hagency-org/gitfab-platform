"""Loopback protocol fixture. No real service, LLM, external Git or production credentials."""

import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, unquote, urlsplit

ROOM = "!project:example.invalid"
OWNER = "@operator:example.invalid"
COORD = "@coordinator:example.invalid"
IMPL = "@_hagency_builder:example.invalid"
REVIEW = "@_hagency_checker:example.invalid"
PROJECT = "prj_fixture"


class Room:
    def __init__(self):
        self.events = []
        self.sent = {}
        self.tasks = {}
        self.assigned = []
        self.change = None
        self.errors = []

    def start(self):
        room = self

        class Endpoint(BaseHTTPRequestHandler):
            def handle_call(self):
                url = urlsplit(self.path)
                size = int(self.headers.get("Content-Length", "0"))
                data = json.loads(self.rfile.read(size)) if size else None
                try:
                    answer = room.handle(
                        self.command,
                        unquote(url.path),
                        parse_qs(url.query),
                        self.headers.get("Authorization"),
                        data,
                    )
                    self.send_response(200)
                except (AssertionError, LookupError, StopIteration, TypeError, ValueError) as error:
                    room.errors.append(str(error))
                    answer = {"code": "fixture_bad_request"}
                    self.send_response(400)
                body = json.dumps(answer).encode()
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            do_GET = do_PUT = do_POST = handle_call

            def log_message(self, *args):
                pass

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Endpoint)
        self.base = f"http://127.0.0.1:{self.server.server_port}"
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()

    def close(self):
        self.server.shutdown()
        self.server.server_close()
        self.thread.join()

    def event(self, sender, content):
        n = len(self.events)
        row = {
            "sender": sender,
            "type": "m.room.message",
            "event_id": f"$e{n}",
            "room_id": ROOM,
            "content": content,
            "origin_server_ts": 1000 + n,
        }
        self.events.append(row)
        return row

    def request(self, demo):
        return self.event(
            OWNER,
            {
                "msgtype": "m.text",
                "body": f"@工坊 {demo} UI 按计划准备界面提案",
                "m.mentions": {"user_ids": [COORD]},
            },
        )

    def answer(self, event, sender=OWNER, approve=True):
        card = event["content"]["org.octos.approval_request"]
        root = event["event_id"]
        self.event(
            sender,
            {
                "msgtype": "m.text",
                "body": "fixture decision",
                "m.relates_to": {"m.in_reply_to": {"event_id": root}},
                "org.octos.target_user_id": COORD,
                "org.octos.approval_response": {
                    "request_id": card["request_id"],
                    "source_event_id": root,
                    "decision": "approve" if approve else "deny",
                    "tool_args_digest": card["tool_args_digest"],
                },
            },
        )

    def respond(self, request):
        content = request["content"]
        ticket = content["io.gitfab.assignment.v1"]
        payload = json.loads(content["body"].split("\n\n输入\n", 1)[1])
        role = ticket["role"]
        self.assigned.append((ticket, payload))
        assert payload["spec"]["digest"] == ticket["spec_digest"]
        assert payload["spec"]["approved_by"] == OWNER
        root = request["event_id"]
        if role == "implementer":
            actor = IMPL
            slug = payload["project"]["id"].lower().replace("-", "_")
            result = {
                "files": {
                    f"ui/apps/{slug}.js": "export async function mount(root, runtime) {root.textContent = runtime.run;}\n",
                    f"tests/{slug}.cjs": "module.exports = async function check(page) { await page.title(); };\n",
                }
            }
        else:
            actor = REVIEW
            assert payload["tests"]["browser"] == "pending"
            result = {
                "binding": payload["binding"],
                "verdict": "approve",
                "reason": "测试端回执，未实际验收 UI。",
            }
        assert content["m.mentions"] == {"user_ids": [actor]}
        assert "m.relates_to" not in content
        if self.change == "wrong_spec":
            ticket = {**ticket, "spec_digest": "unrelated"}
        relation = {"rel_type": "m.thread", "event_id": root, "m.in_reply_to": {"event_id": root}}
        # Other members, edited messages and notices cannot win a race with a valid reply.
        noise = {"msgtype": "m.text", "body": "invalid", "m.relates_to": relation}
        self.event(OWNER, noise)
        self.event(actor, {**noise, "msgtype": "m.notice"})
        self.event(actor, {**noise, "m.new_content": {}})
        self.event(actor, {**noise, "m.relates_to": {**relation, "event_id": "$elsewhere"}})
        self.event(actor, {**noise, "body": json.dumps({"ticket": ticket, "result": result})})

    def handle(self, method, path, query, token, data):
        if path == "/hagency/api/v1/discovery":
            return {"capabilities": ["project-board-v5"]}
        if path == "/hagency/api/v1/sessions/pasion":
            writer = data["accessToken"] == "writer-fixture"
            return {
                "mxid": COORD if writer else OWNER,
                "token": "w" if writer else "r",
                "validUntilMs": 900000,
                "observedAtMs": 1000,
            }
        if path.startswith("/_matrix/client/v3/"):
            path = path.removeprefix("/_matrix/client/v3")
            if path.startswith(f"/rooms/{ROOM}/event/"):
                assert token == "Bearer reader-fixture"
                return next(e for e in self.events if e["event_id"] == path.rsplit("/", 1)[1])
            assert token == "Bearer writer-fixture"
            if path == "/account/whoami":
                return {"user_id": COORD}
            if path == "/sync":
                start = int(query.get("since", ["0"])[0])
                events = self.events[start:]
                return {
                    "next_batch": str(start + len(events)),
                    "rooms": {"join": {ROOM: {"timeline": {"events": events}}}},
                }
            prefix = f"/rooms/{ROOM}"
            if path == prefix + "/state":
                return [
                    {"type": "m.room.join_rules", "content": {"join_rule": "invite"}},
                    *(
                        {
                            "type": "m.room.member",
                            "state_key": mxid,
                            "content": {"membership": "join"},
                        }
                        for mxid in [OWNER, COORD, IMPL, REVIEW]
                    ),
                ]
            if path.startswith(prefix + "/send/m.room.message/") and method == "PUT":
                if path not in self.sent:
                    event = self.event(COORD, data)
                    self.sent[path] = event
                    if "io.gitfab.assignment.v1" in data:
                        self.respond(event)
                    else:
                        assert data["m.mentions"]["user_ids"] == []
                return {"event_id": self.sent[path]["event_id"]}
            if path == prefix + "/messages":
                return {"chunk": list(reversed(self.events))[:100]}
        prefix = f"/hagency/api/v1/projects/{PROJECT}"
        assert path.startswith(prefix) and token in {"Bearer w", "Bearer r"}, path
        path = path.removeprefix(prefix)
        if path == "/board":
            return {"readOnly": False, "capability": "project-board-v5"}
        if path == f"/rooms/{ROOM}/service-state":
            return {"servicePaused": self.change == "paused", "projectId": PROJECT, "roomId": ROOM}
        if path == f"/rooms/{ROOM}/agents":
            return {
                "agents": [
                    {
                        "puppetMxid": mxid,
                        "displayName": "Agent",
                        "bindingState": "suspended" if self.change == "suspended" else "active",
                        "agentId": f"ag_{n}",
                    }
                    for n, mxid in enumerate([IMPL, REVIEW])
                ]
            }
        if method == "POST":
            assert token == "Bearer w"
        if path == "/tasks":
            key = "tsk_" + str(len(self.tasks))
            self.tasks[key] = {"id": key, "state": "todo", "version": 1, "comments": []}
            return {"task": self.tasks[key]}
        parts = path.split("/")
        task = self.tasks[parts[2]]
        if path.endswith("/move"):
            task.update(version=task["version"] + 1, state=data["state"])
        if path.endswith("/comments"):
            if method == "POST":
                comment = {
                    "id": "cmt_" + str(len(task["comments"])),
                    "body": data["body"].strip(),
                    "author": COORD,
                }
                task["comments"].append(comment)
                return {"comment": comment}
            return {"items": task["comments"], "hasMore": False}
        return {"task": task}
