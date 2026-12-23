"""A Space has one task queue. Sender, membership and original thread are still authoritative."""

import json
import shutil
import unittest
from unittest.mock import patch

import test_room_orders as existing
from room_fixture import PROJECT, ROOM, Room

SPACE = "!space:example.invalid"
SECOND = "!other:example.invalid"
OUTSIDE = "!elsewhere:example.invalid"
NATIVE = "/hagency/api/v1"
MATRIX = "/_matrix/client/v3"


class Workspace(Room):
    def __init__(self):
        super().__init__()
        self.sources = {ROOM, SECOND}
        self.current = ROOM
        self.encrypted = set()
        self.invited = set()
        self.space = SPACE
        self.filters = []
        self.delivery = []
        self.has_folder = True
        self.no_reviewer = set()

    def event(self, sender, content):
        value = super().event(sender, content)
        value["room_id"] = self.current
        return value

    def handle(self, method, path, query, token, data):
        if path == NATIVE + "/projects":
            assert token in ("Bearer w", "Bearer r")
            return {"projects": [{"id": PROJECT, "spaceId": self.space, "active": True}]}
        if path == NATIVE + f"/projects/{PROJECT}/rooms":
            assert token in ("Bearer w", "Bearer r")
            return {
                "rooms": [
                    {
                        "roomId": name,
                        "projectId": PROJECT,
                        "active": True,
                        "membership": "invite" if name in self.invited and token == "Bearer r" else "join",
                    }
                    for name in sorted(self.sources)
                ]
            }
        if path == NATIVE + "/room-project-folder":
            assert token == "Bearer r" and query["roomId"][0] in self.sources
            return {
                "projectFolder": {"projectId": PROJECT, "folder": "演示工程"} if self.has_folder else None
            }
        if path == MATRIX + "/sync":
            assert token == "Bearer writer-fixture"
            allowed = json.loads(query["filter"][0])["room"]["rooms"]
            assert allowed and OUTSIDE not in allowed
            self.filters.append(allowed)
            start = int(query.get("since", ["0"])[0])
            # A bad peer might include unsolicited timelines; the bridge must ignore them.
            return {
                "next_batch": str(len(self.events)),
                "rooms": {
                    "join": {
                        name: {
                            "timeline": {"events": [e for e in self.events[start:] if e["room_id"] == name]}
                        }
                        for name in self.sources | {OUTSIDE}
                    }
                },
            }
        target = next((r for r in self.sources if "/rooms/" + r + "/" in path), None)
        if target:
            self.current = target
            if method == "PUT":
                self.delivery.append((target, data))
            value = super().handle(method, path.replace(target, ROOM), query, token, data)
            if path.endswith("/state") and target in self.no_reviewer:
                value = [item for item in value if item.get("state_key") != existing.REVIEW]
            if path.endswith("/state") and target in self.encrypted:
                value.append({"type": "m.room.encryption", "content": {}})
            if path.endswith("/service-state"):
                value["roomId"] = target
            if "/event/" in path:
                assert value["room_id"] == target
            if path.endswith("/messages"):
                value["chunk"] = [e for e in value["chunk"] if e["room_id"] == target]
            return value
        return super().handle(method, path, query, token, data)


class WorkspaceOrders(unittest.TestCase):
    cmd = existing.RoomOrders.cmd

    def setUp(self):
        with patch.object(existing, "Room", Workspace):
            existing.RoomOrders.setUp(self)
        config = json.loads(self.cfg.read_bytes())
        del config["hagency"]["room"]
        config["hagency"]["space"] = SPACE
        self.cfg.write_text(json.dumps(config))

    def ask(self, room):
        self.room.current = room
        self.room.request("DEMO-01")

    def test_sources_and_revocation(self):
        self.ask(ROOM)
        self.cmd("sync")  # No history replay at first connection.
        self.assertEqual(self.cmd("status"), [])
        for source in [ROOM, SECOND, OUTSIDE]:
            self.ask(source)
        self.assertEqual(self.cmd("sync")["inbound"], 2)
        self.assertEqual({r for r, _ in self.room.delivery}, {ROOM, SECOND})
        self.assertEqual(len(self.room.tasks), 2)
        self.assertEqual(self.cmd("sync")["inbound"], 0)
        self.room.sources.remove(SECOND)
        self.ask(SECOND)
        self.assertEqual(self.cmd("sync")["inbound"], 0)
        self.assertEqual(self.room.filters[-1], [ROOM])
        self.room.space = OUTSIDE
        self.cmd("sync", fail=True)
        self.assertEqual(len(self.room.tasks), 2)

    def test_room_join_and_rejoin_are_not_replays(self):
        self.room.sources.remove(SECOND)
        self.cmd("sync")
        self.ask(SECOND)
        self.room.sources.add(SECOND)
        self.assertEqual(self.cmd("sync")["inbound"], 0)
        self.ask(SECOND)
        self.assertEqual(self.cmd("sync")["inbound"], 1)
        self.room.sources.clear()
        self.assertEqual(self.cmd("sync")["inbound"], 0)
        self.ask(ROOM)
        self.room.sources.add(ROOM)
        self.assertEqual(self.cmd("sync")["inbound"], 0)
        self.ask(ROOM)
        self.assertEqual(self.cmd("sync")["inbound"], 1)
        self.assertEqual(len(self.room.tasks), 2)

    def test_selected_agents_must_be_present_in_the_source(self):
        self.cmd("sync")
        self.room.no_reviewer.add(SECOND)
        self.ask(SECOND)
        self.ask(ROOM)
        self.assertEqual(self.cmd("sync")["inbound"], 1)
        self.assertEqual(self.cmd("roster")["readyRooms"], 1)
        self.assertEqual({r for r, _ in self.room.delivery}, {ROOM})
        self.room.change = "suspended"
        self.ask(ROOM)
        self.assertEqual(self.cmd("sync")["inbound"], 0)
        self.room.change = None
        self.assertEqual(self.cmd("sync")["inbound"], 0)
        self.assertEqual(len(self.room.tasks), 1)

    def test_direct_worker_mentions_and_non_ui_requests_do_not_create_tasks(self):
        self.cmd("sync")
        self.room.current = ROOM
        for ids, goal in (
            ([existing.IMPL], "UI 直接派给 Agent"),
            ([existing.COORD, existing.IMPL], "UI 重复触发"),
            ([existing.COORD], "发布并部署"),
        ):
            self.room.event(
                existing.OWNER,
                {"msgtype": "m.text", "body": "@协调 DEMO-01 " + goal, "m.mentions": {"user_ids": ids}},
            )
        self.assertEqual(self.cmd("sync")["inbound"], 0)
        self.assertFalse(self.room.tasks)

    def test_scope_is_not_a_room_alias(self):
        self.cmd("sync")
        config = json.loads(self.cfg.read_bytes())
        config["hagency"]["room"] = ROOM
        self.cfg.write_text(json.dumps(config))
        self.cmd("status", fail=True)
        del config["hagency"]["space"]
        self.cfg.write_text(json.dumps(config))
        self.cmd("status", fail=True)

    def test_space_access_counts_are_private_and_do_not_dispatch(self):
        summary = self.cmd("access")
        self.assertEqual(set(summary), {"schema", "actors", "scope", "at", "production", "rooms"})
        self.assertFalse(summary["production"])
        self.assertEqual(
            summary["rooms"],
            dict(common=2, eligible=2, candidates=2, pairRooms=2, assigned=2),
        )
        for name in [existing.OWNER, existing.REVIEW, existing.COORD, existing.IMPL, ROOM, SPACE, PROJECT]:
            self.assertNotIn(name, json.dumps(summary))
        self.room.no_reviewer.add(SECOND)
        self.room.invited.add(ROOM)
        self.assertEqual(
            self.cmd("access")["rooms"],
            dict(common=1, eligible=1, candidates=1, pairRooms=0, assigned=0),
        )
        self.room.encrypted.add(SECOND)
        self.assertEqual(self.cmd("access")["rooms"]["eligible"], 0)
        self.assertFalse(self.room.delivery)
        self.assertFalse(self.room.tasks)
        self.assertFalse(self.room.filters)

    def test_project_identity_and_folder_visibility(self):
        self.assertEqual(len(self.cmd("roster", "--all")["available"]), 2)
        team = self.cmd("roster")
        self.assertEqual(team["readyRooms"], 2)
        self.assertEqual(team["projectFolder"], "演示工程")
        self.room.has_folder = False
        self.assertIsNone(self.cmd("roster")["projectFolder"])
        self.room.change = "suspended"
        self.cmd("preflight", fail=True)

    def test_no_invites_encrypted_rooms_or_paused_sources(self):
        self.cmd("sync")
        self.room.encrypted.add(ROOM)
        self.room.invited.add(SECOND)
        self.ask(ROOM)
        self.ask(SECOND)
        self.assertEqual(self.cmd("sync")["inbound"], 0)
        self.assertNotIn(SECOND, self.room.filters[-1])
        self.room.encrypted.clear()
        self.room.invited.clear()
        self.room.change = "paused"
        self.ask(SECOND)
        self.assertEqual(self.cmd("sync")["inbound"], 0)
        self.assertFalse(self.room.delivery)

    @unittest.skipUnless(existing.SPEC and shutil.which("node"), "needs agent-spec and Node")
    def test_space_routes_approval_and_both_roles_to_original_thread(self):
        self.cmd("sync")
        self.ask(SECOND)
        self.assertEqual(self.cmd("sync")["inbound"], 1)
        card = self.room.events[-1]
        self.assertEqual(card["room_id"], SECOND)
        self.room.current = ROOM
        self.room.answer(card)
        self.assertEqual(self.cmd("sync")["inbound"], 0)
        self.assertIsNone(self.cmd("step"))
        self.room.current = SECOND
        self.room.answer(card)
        self.cmd("sync")
        for expected in ("review_ready", "ui_reviewed"):
            job = self.cmd("step")
            self.assertEqual(job["stage"], expected, job)
            self.cmd("sync")
        self.assertEqual(len(self.room.assigned), 2)
        self.assertTrue(all(r == SECOND for r, _ in self.room.delivery))
        run = self.cmd("status", job["run"])["run"]
        for key in ("build", "review"):
            self.assertEqual(run[key]["agent"]["room"]["room"], SECOND)
        self.cmd("verify", run["id"])
