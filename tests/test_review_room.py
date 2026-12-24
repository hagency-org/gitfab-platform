"""Run the actual coordinator with two disjoint room rosters on a loopback Hagency peer."""

import json
import shutil
import unittest
from unittest.mock import patch

import test_room_orders as old
from room_fixture import IMPL, REVIEW, ROOM
import test_workspace as ws
from test_workspace import SECOND, SPACE, Workspace


class Separate(Workspace):
    duplicate = False
    public = False
    wrong_review = False

    def handle(self, method, path, query, token, data):
        value = super().handle(method, path, query, token, data)
        if "/rooms/" not in path:
            return value
        reviewing = f"/rooms/{SECOND}/" in path
        missing = IMPL if reviewing else REVIEW
        if path.endswith("/state"):
            value = [event for event in value if event.get("state_key") != missing]
            if self.public and reviewing:
                for event in value:
                    if event["type"] == "m.room.join_rules":
                        event["content"]["join_rule"] = "public"
        elif path.endswith("/agents"):
            value["agents"] = [a for a in value["agents"] if a["puppetMxid"] != missing]
            if self.duplicate and reviewing:
                value["agents"][0]["agentId"] = "ag_0"
        return value

    def respond(self, request):
        super().respond(request)
        if self.wrong_review and self.current == SECOND:
            body = self.events[-1]["content"]
            record = json.loads(body["body"])
            record["ticket"]["round"] += 1
            body["body"] = json.dumps(record)


class ReviewRoom(unittest.TestCase):
    cmd = old.RoomOrders.cmd
    ask = ws.WorkspaceOrders.ask

    def setUp(self):
        with patch.object(old, "Room", Separate):
            old.RoomOrders.setUp(self)
        cfg = json.loads(self.cfg.read_bytes())
        h = cfg["hagency"]
        del h["room"]
        h.update(space=SPACE, review_room=SECOND)
        self.cfg.write_text(json.dumps(cfg))

    def test_two_witnesses_and_one_distinct_agent_per_room(self):
        team = self.cmd("roster")
        self.assertEqual(team["readyRooms"], 1)
        self.assertEqual(team["implementer"]["puppetMxid"], IMPL)
        self.assertEqual(team["reviewer"]["puppetMxid"], REVIEW)
        self.assertEqual(self.cmd("access")["rooms"]["pairRooms"], 0)
        self.assertTrue(self.cmd("access")["reviewRoute"]["ready"])
        for flag in ("public", "duplicate"):
            setattr(self.room, flag, True)
            self.cmd("roster", fail=True)
            self.assertFalse(self.cmd("access")["reviewRoute"]["ready"])
            setattr(self.room, flag, False)
        for missing in (self.room.invited, self.room.no_reviewer, self.room.encrypted):
            missing.add(SECOND)
            self.cmd("roster", fail=True)
            missing.clear()
        self.assertFalse(self.room.delivery)

    def test_unavailable_review_is_never_an_intake_or_local_fallback(self):
        self.cmd("sync")
        self.room.invited.add(SECOND)
        self.ask(ROOM)
        self.assertEqual(self.cmd("sync")["inbound"], 0)
        self.room.invited.clear()
        self.room.sources.remove(SECOND)
        self.room.sources.add("!unrelated:example.invalid")
        self.ask(ROOM)
        self.assertEqual(self.cmd("sync")["inbound"], 0)
        self.assertFalse(self.room.delivery)
        self.assertFalse(self.room.tasks)
        self.assertTrue(all(SECOND not in rooms for rooms in self.room.filters))

    def confirm(self):
        self.cmd("sync")
        self.ask(SECOND)
        self.ask(ROOM)
        self.assertEqual(self.cmd("sync")["inbound"], 1)
        card = self.room.events[-1]
        self.assertEqual(card["room_id"], ROOM)
        self.assertEqual(len(self.room.tasks), 1)
        self.room.current = SECOND
        self.room.answer(card)
        self.assertEqual(self.cmd("sync")["inbound"], 0)
        self.assertIsNone(self.cmd("step"))
        self.assertFalse(self.room.assigned)
        self.room.current = ROOM
        self.room.answer(card)
        self.assertEqual(self.cmd("sync")["inbound"], 1)
        build = self.cmd("step")
        self.assertEqual(build["stage"], "review_ready", build)
        self.cmd("sync")
        return build["run"]

    @unittest.skipUnless(old.SPEC and shutil.which("node"), "needs agent-spec 2.0 and Node")
    def test_one_origin_only_reviewer_crosses_rooms(self):
        task = self.confirm()
        job = self.cmd("step")
        self.assertEqual(job["stage"], "ui_reviewed", job)
        self.cmd("sync")
        run = self.cmd("status", task)["run"]
        self.assertEqual(run["order"]["review_room"], SECOND)
        self.assertEqual(run["input"]["room"], ROOM)
        self.assertEqual(run["build"]["agent"]["room"]["room"], ROOM)
        self.assertEqual(run["review"]["agent"]["room"]["room"], SECOND)
        self.assertEqual(len(self.room.tasks), 1)
        posts = []
        for dest, content in self.room.delivery:
            if ticket := content.get("io.gitfab.assignment.v1"):
                posts.append((dest, ticket["role"], ticket["task_id"], ticket["spec_digest"]))
            else:
                self.assertEqual(dest, ROOM)
        self.assertEqual(posts, [(r, role, task, run["spec"]["digest"])
                                 for r, role in [(ROOM, "implementer"), (SECOND, "reviewer")]])
        self.assertIsNone(self.cmd("step"))
        self.assertEqual(len(self.room.assigned), 2)

    @unittest.skipUnless(old.SPEC and shutil.which("node"), "needs agent-spec 2.0 and Node")
    def test_wrong_round_does_not_deliver(self):
        task = self.confirm()
        self.room.wrong_review = True
        self.cmd("step")
        run = self.cmd("status", task)["run"]
        self.assertIsNone(run.get("review"))
        self.assertNotEqual(run["stage"], "ui_reviewed")
        self.assertEqual(len(self.room.assigned), 2)

    @unittest.skipUnless(old.SPEC and shutil.which("node"), "needs agent-spec 2.0 and Node")
    def test_disabled_reviewer_stops_before_second_assignment(self):
        task = self.confirm()
        self.room.encrypted.add(SECOND)
        self.cmd("step")
        self.assertEqual(len(self.room.assigned), 1)
        self.assertIsNone(self.cmd("status", task)["run"].get("review"))
