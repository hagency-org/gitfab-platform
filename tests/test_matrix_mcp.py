"""Inspect a Space through the real MCP transport. All identities and peers are local fixtures."""

import json
import select
import subprocess
import unittest

import test_workspace as ws
from room_fixture import COORD, IMPL, OWNER, PROJECT, REVIEW, ROOM
from test_room_orders import BIN, ROOT


class Inspector(unittest.TestCase):
    cmd = ws.WorkspaceOrders.cmd

    def setUp(self):
        ws.WorkspaceOrders.setUp(self)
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

    def space(self):
        result = self.call("tools/call", {"name": "gitfab_space", "arguments": {}})[
            "result"
        ]
        self.assertFalse(result.get("isError"))
        body = result["structuredContent"]
        self.assertEqual(json.loads(result["content"][0]["text"]), body)
        self.assertEqual(set(body), {"at", "rooms", "production", "schema"})
        self.assertEqual(body["schema"], "gitfab.mcp-space.v1")
        return body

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


if __name__ == "__main__":
    unittest.main()
