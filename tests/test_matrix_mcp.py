"""Inspect a Space through the real MCP transport. All identities and peers are local fixtures."""

import json
import select
import subprocess
import unittest

import test_review_room as review
import test_workspace as ws
from room_fixture import COORD, IMPL, OWNER, PROJECT, REVIEW, ROOM
from test_room_orders import BIN, ROOT


class Monitor(unittest.TestCase):
    profile = ws.WorkspaceOrders
    cmd = ws.WorkspaceOrders.cmd

    def setUp(self):
        self.profile.setUp(self)
        self.assertEqual(self.cmd("status"), [])
        self.env.pop("GITFAB_LIVE_WRITE", None)
        self.sequence = 0

    def start(self):
        # A separate monitoring profile retains the public trust anchor only.
        (self.home / "keys/workshop.key").unlink()
        self.client = subprocess.Popen(
            [BIN, "--home", self.home, "mcp"],
            cwd=ROOT,
            env=self.env,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        self.addCleanup(self.close)
        r = self.call(
            "initialize",
            {
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": {"name": "gitfab-test", "version": "1"},
            },
        )["result"]
        self.assertEqual(r["protocolVersion"], "2025-11-25")
        self.assertIn("tools", r["capabilities"])
        self.assertNotIn("resources", r["capabilities"])
        self.call("notifications/initialized", {}, note=True)

    def close(self):
        try:
            out, err = self.client.communicate(timeout=10)
        except subprocess.TimeoutExpired:
            self.client.kill()
            self.client.communicate()
            self.fail("server did not close after EOF")
        self.assertEqual(self.client.returncode, 0, err[:160])
        self.assertEqual(out, b"")
        self.private(err.decode())

    def private(self, body):
        for marker in (
            OWNER,
            COORD,
            IMPL,
            REVIEW,
            ROOM,
            ws.SPACE,
            ws.SECOND,
            ws.OUTSIDE,
            "ag_0",
            "ag_1",
            PROJECT,
            self.room.base,
            str(self.home),
            "reader-fixture",
            "writer-fixture",
            "UNTRUSTED",
        ):
            self.assertNotIn(marker, body)

    def call(self, method, params, *, note=False):
        self.sequence += 1
        request = {"jsonrpc": "2.0", "method": method, "params": params}
        if not note:
            request["id"] = self.sequence
        self.client.stdin.write(json.dumps(request).encode() + b"\n")
        self.client.stdin.flush()
        if note:
            return None
        self.assertTrue(select.select([self.client.stdout], [], [], 15)[0])
        response = self.client.stdout.readline(32_769)
        self.assertTrue(response.endswith(b"\n") and len(response) <= 32_768)
        self.private(response.decode())
        reply = json.loads(response)
        self.assertEqual((reply["jsonrpc"], reply["id"]), ("2.0", self.sequence))
        return reply

    def space(self, *, ready=None):
        result = self.call("tools/call", {"name": "gitfab_space", "arguments": {}})[
            "result"
        ]
        self.assertFalse(result.get("isError"))
        body = result["structuredContent"]
        self.assertEqual(json.loads(result["content"][0]["text"]), body)
        fields = {"at", "rooms", "production", "schema"}
        if ready is not None:
            fields.add("reviewRoute")
            self.assertEqual(body.get("reviewRoute"), {"ready": ready})
            self.assertIs(body["reviewRoute"]["ready"], ready)
        self.assertEqual(set(body), fields)
        self.assertEqual(body["schema"], "gitfab.mcp-space.v1")
        return body


class Inspector(Monitor):
    def test_space(self):
        self.start()
        tools = self.call("tools/list", {})["result"]["tools"]
        self.assertEqual([t["name"] for t in tools], ["gitfab_space"])
        self.assertTrue(tools[0]["annotations"]["readOnlyHint"])
        self.assertFalse(tools[0]["inputSchema"]["additionalProperties"])
        self.assertEqual(
            self.space()["rooms"],
            {
                "common": 2,
                "eligible": 2,
                "candidates": 2,
                "pairRooms": 2,
                "assigned": 2,
            },
        )
        self.room.no_reviewer.add(ws.SECOND)
        self.room.invited.add(ROOM)
        self.assertEqual(
            self.space()["rooms"],
            {
                "common": 1,
                "eligible": 1,
                "candidates": 1,
                "pairRooms": 0,
                "assigned": 0,
            },
        )
        self.room.encrypted.add(ws.SECOND)
        self.assertEqual(self.space()["rooms"]["eligible"], 0)
        self.assertFalse(
            self.room.delivery
            or self.room.tasks
            or self.room.filters
            or self.room.errors
        )

    def test_profile_is_pinned(self):
        self.start()
        self.assertEqual(self.space()["rooms"]["assigned"], 2)
        cfg = json.loads(self.cfg.read_bytes())
        cfg["hagency"]["project"] = "UNTRUSTED"
        self.cfg.write_text(json.dumps(cfg))
        result = self.call("tools/call", {"name": "gitfab_space"})["result"]
        self.assertTrue(result["isError"])
        self.assertNotIn("rooms", str(result))
        self.assertFalse(self.room.delivery or self.room.tasks or self.room.filters)

    def test_boundary(self):
        before = (self.home / "workshop.sqlite").read_bytes()
        self.start()
        for name, args in [
            ("gitfab_task", {}),
            ("approve", {}),
            ("send_message", {}),
            ("UNTRUSTED", {}),
            *[
                ("gitfab_space", {prop: "UNTRUSTED"})
                for prop in (
                    "user",
                    "room",
                    "home",
                    "run",
                    "base",
                    "token",
                    "path",
                    "project",
                    "reviewRoute",
                    "review_room",
                )
            ],
        ]:
            res = self.call("tools/call", {"name": name, "arguments": args})
            self.assertTrue("error" in res or res["result"].get("isError"))
        self.assertFalse(self.space()["production"])
        (self.home / "reader.token").unlink()
        bad = self.call("tools/call", {"name": "gitfab_space", "arguments": {}})[
            "result"
        ]
        self.assertTrue(bad["isError"])
        self.assertNotIn("rooms", str(bad))
        self.assertFalse(self.room.delivery or self.room.tasks or self.room.filters)
        self.assertEqual(before, (self.home / "workshop.sqlite").read_bytes())


class ReviewInspector(Monitor):
    profile = review.ReviewRoom

    def test_review_route(self):
        before = (self.home / "workshop.sqlite").read_bytes()
        handle = self.room.handle

        def read_only(method, path, *args):
            # The existing session exchange authenticates the two fixture readers.
            if method != "GET":
                self.assertEqual((method, path), ("POST", ws.NATIVE + "/sessions/pasion"))
            return handle(method, path, *args)

        self.room.handle = read_only
        self.start()
        rooms = {"common": 2, "eligible": 2, "candidates": 1, "pairRooms": 0, "assigned": 0}
        self.assertEqual(self.space(ready=True)["rooms"], rooms)

        # Same counts, different authorization, all on the original stdio connection.
        self.room.no_reviewer.add(ws.SECOND)
        self.assertEqual(self.space(ready=False)["rooms"], rooms)
        self.room.no_reviewer.clear()
        self.assertEqual(self.space(ready=True)["rooms"], rooms)
        self.room.duplicate = True
        self.assertEqual(self.space(ready=False)["rooms"], rooms)
        self.room.duplicate = False
        self.room.invited.add(ws.SECOND)
        self.assertEqual(self.space(ready=False)["rooms"]["common"], 1)
        self.room.invited.clear()
        self.assertEqual(self.space(ready=True)["rooms"], rooms)

        self.room.space = ws.OUTSIDE
        bad = self.call("tools/call", {"name": "gitfab_space"})["result"]
        self.assertTrue(bad["isError"])
        self.assertEqual(bad["structuredContent"], {"error": "verification_unavailable"})
        self.assertNotIn("reviewRoute", str(bad))
        self.assertFalse(self.room.delivery or self.room.tasks or self.room.filters or self.room.errors)
        self.assertEqual(before, (self.home / "workshop.sqlite").read_bytes())


if __name__ == "__main__":
    unittest.main()
