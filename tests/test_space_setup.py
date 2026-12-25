"""Workspace setup without accounts on an external server or access to an actual LaunchAgent."""

import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import unittest
import urllib.request
from pathlib import Path
from unittest.mock import patch

from room_fixture import COORD, IMPL, OWNER, PROJECT, REVIEW, ROOM
from test_workspace import OUTSIDE, SECOND, SPACE, Workspace

ROOT = Path(__file__).resolve().parents[1]
BIN = Path(os.environ.get("GITFAB_BIN", ROOT / "target/debug/gitfab-platform")).resolve()

sys.path.insert(0, str(ROOT / "scripts" / "mini"))
import office_oauth as auth
import space_action as control


class Setup(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        for sub in ("profiles", "grants"):
            (self.root / sub).mkdir(mode=0o700)
        (self.root / "commit").write_text("a" * 40)
        with socket.socket() as server:
            server.bind(("127.0.0.1", 0))
            port = server.getsockname()[1]
        room = self.room = Workspace()
        room.start()
        self.addCleanup(room.close)
        fields = {
            "S": self.root,
            "ACTIVE": self.root / "active.json",
            "WORKSHOP": self.root,
            "ROOT": ROOT,
            "BINS": BIN.parent,
            "PORT": port,
            "PUBLIC": f"http://127.0.0.1:{port}",
            "BASE": room.base,
            "API": room.base + "/hagency/api/v1",
        }
        for scope in (
            patch.multiple(auth, S=self.root),
            patch.multiple(control, **fields),
            patch.object(
                control,
                "session",
                side_effect=lambda role: ("r", OWNER) if role == "owner" else ("w", COORD),
            ),
            patch.object(control, "http", side_effect=self.projects),
            patch.object(control, "service_loaded", return_value=False),
            patch.object(control, "launch"),
            patch.object(control, "worker_state", return_value={}),
            patch.object(control, "agent_path", return_value=self.root / "unused.plist"),
        ):
            scope.start()
            self.addCleanup(scope.stop)
        self.request = {"space": SPACE, "project": PROJECT}
        self.team = dict(**self.request, implementer=IMPL, reviewer=REVIEW)
        self.secret("owner", OWNER, "reader-fixture")

    def secret(self, role, mxid, token):
        auth.save(
            auth.grant(role),
            {
                "mxid": mxid,
                "base": self.room.base,
                "access_token": token,
                "refresh_token": "never-display",
                "expires_at": int(time.time()) + 3600,
            },
        )

    def projects(self, url, token):
        self.assertEqual(url, control.API + "/projects")
        items = [{"id": PROJECT, "spaceId": SPACE, "name": "演示空间", "active": True}]
        if token == "r":
            items += [
                {"id": "prj_private", "spaceId": OUTSIDE, "active": True},
                {"id": "prj_disabled", "spaceId": "!old:example.invalid", "active": True, "archived": True},
            ]
        return {"projects": items}

    def test_role_badge_suggestions_are_not_permissions(self):
        hint = control.role_hint
        self.assertEqual(hint("@ac_demo_implementer:example.invalid", "开发"), "implementer")
        self.assertEqual(hint("@_hagency_123:example.invalid", "project_REVIEWER"), "reviewer")
        self.assertIsNone(hint("@ac_demo_final_reviewer:example.invalid", "终审"))
        self.assertIsNone(hint("@ac_demo_coordinator:example.invalid", "reviewer"))
        self.assertIsNone(hint("@unknown:example.invalid", "Reviewers"))
        self.assertIsNone(hint("@ac_demo_implementer:example.invalid", "reviewer"))

    def test_only_owner_no_grants_leak_and_no_personal_space_names(self):
        self.assertEqual(
            control.dispatch({"action": "spaces"}), {"personal": 2, "waiting": True, "spaces": []}
        )
        state = control.state()
        self.assertEqual(state["owner"], {"mxid": OWNER})
        self.assertEqual(state["coordinator"], {})
        self.assertNotIn("token", json.dumps(state))
        with self.assertRaises(auth.Problem):
            control.dispatch({"action": "team", "project": PROJECT, "space": OUTSIDE})

    def test_same_browser_identity_cannot_approve_and_write(self):
        pending = {
            "expires": int(time.time()) + 360,
            "client": "client",
            "secret": "never-display",
            "code": "shown-only-in-setup",
            "href": "https://example.invalid/auth/",
            "next": 0,
            "interval": 5,
        }
        auth.save(control.pending("coordinator"), pending)
        self.assertNotIn("never-display", json.dumps(control.state()))
        with (
            patch.object(auth, "lookup", return_value=OWNER),
            patch.object(auth, "http", return_value={"access_token": "duplicate", "refresh_token": "x"}),
            self.assertRaises(auth.Problem),
        ):
            control.authorize("poll", "coordinator")
        self.assertFalse(control.pending("coordinator").exists())
        self.assertFalse(auth.grant("coordinator").exists())
        self.assertEqual(auth.read(auth.grant("owner"))["access_token"], "reader-fixture")

    def test_private_review_room_is_optional_and_revalidated_for_the_same_space(self):
        self.secret("coordinator", COORD, "writer-fixture")
        self.room.no_reviewer.add(ROOM)
        team = control.dispatch({"action": "team", **self.request})
        by_id = {channel["id"]: channel for channel in team["channels"]}
        self.assertEqual(set(by_id), {ROOM, SECOND})
        self.assertEqual(by_id[ROOM]["agents"], [IMPL])
        self.assertEqual(set(by_id[SECOND]["agents"]), {IMPL, REVIEW})
        self.room.encrypted.add(SECOND)
        self.assertEqual([r["id"] for r in control.roster(self.request)["channels"]], [ROOM])
        for invalid in (ROOM, SECOND, SPACE, OUTSIDE, ""):
            with self.assertRaises(auth.Problem):
                control.enable({**self.team, "review_room": invalid})
        control.launch.assert_not_called()
        self.room.encrypted.clear()
        ready = control.enable({**self.team, "review_room": SECOND})
        self.assertEqual(ready["active"]["review_room"], SECOND)
        directory = control.launch.call_args.args[0]
        cfg = auth.read(directory / "config.json")
        self.assertEqual(cfg["hagency"]["review_room"], SECOND)
        self.assertTrue(cfg["hagency"]["ui_only"])
        self.assertIsNone(cfg["registry"])
        self.assertNotIn("room", cfg["hagency"])
        self.assertFalse(self.room.delivery)
        control.stop(SPACE)

    def test_space_team_preflight_and_restart(self):
        self.secret("coordinator", COORD, "writer-fixture")
        pairs = control.dispatch({"action": "spaces"})["spaces"]
        self.assertEqual(pairs, [{**self.request, "name": "演示空间"}])
        team = control.dispatch(dict(action="team", **self.request))
        self.assertEqual(team["folder"], "演示工程")
        self.assertEqual({x["id"] for x in team["people"]}, {IMPL, REVIEW})
        with self.assertRaises(auth.Problem):
            control.enable({**self.team, "reviewer": IMPL})
        with self.assertRaises(auth.Problem):
            control.enable({**self.team, "space": OUTSIDE})
        self.room.change = "suspended"
        with self.assertRaises(auth.Problem):
            control.enable(self.team)
        control.launch.assert_not_called()
        self.room.change = None
        result = control.enable(self.team)
        self.assertTrue(result["active"])
        self.assertEqual(result["active"]["space"], SPACE)
        self.assertNotIn("reader-fixture", json.dumps(result))
        directory = control.launch.call_args.args[0]
        cfg = auth.read(directory / "config.json")
        self.assertNotIn("room", cfg["hagency"])
        self.assertTrue(cfg["hagency"]["ui_only"])
        self.assertIsNone(cfg["registry"])
        self.assertIsNone(cfg["platform"])
        with self.assertRaises(auth.Problem):
            control.stop(OUTSIDE)
        control.stop(SPACE)
        self.assertIsNone(control.current())
        control.enable(self.team)
        self.assertEqual(control.launch.call_args.args[0], directory)
        self.assertFalse(self.room.delivery)
        self.assertFalse(self.room.errors)

    @unittest.skipUnless(
        os.environ.get("AGENT_SPEC_BIN") and shutil.which("node"), "requires agent-spec and Node"
    )
    def test_five_proposals_on_live_loopback_listener(self):
        """Use actual setup, listener, worker and verifier, with isolated Matrix and model replies."""
        self.secret("coordinator", COORD, "writer-fixture")
        control.enable(self.team)
        home = control.launch.call_args.args[0]
        op = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        env = dict(
            control.environment(),
            HOME=str(Path.home()),
            LANG="en_US.UTF-8",
            AGENT_SPEC_BIN=os.environ["AGENT_SPEC_BIN"],
            PATH=os.environ["PATH"],
            GITFAB_LIVE_WRITE="authorized",
        )
        with subprocess.Popen(
            [BIN, "--home", home, "serve"],
            cwd=ROOT,
            env=env,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        ) as worker:

            def wait_for(expected):
                deadline = time.monotonic() + 135
                last = None
                while time.monotonic() < deadline:
                    self.assertIsNone(worker.poll())
                    self.assertFalse(self.room.errors)
                    try:
                        with op.open(control.PUBLIC + "/api/state", timeout=4) as response:
                            info = json.load(response)
                    except OSError:
                        time.sleep(0.1)
                        continue
                    if expected(info):
                        return info
                    last = [(r["project"], r["stage"], r["pending"]) for r in info["runs"]]
                    if any(r["stage"] == "manual" for r in info["runs"]):
                        break
                    time.sleep(0.15)
                self.fail(f"unexpected delivery status {last!r}")

            try:
                initial = wait_for(lambda x: x["matrix"] == "ready" and x["worker"] == "ready")
                self.assertEqual(initial["space"], SPACE)
                self.assertEqual(initial["hagency_project"], PROJECT)
                self.assertIsNone(initial["room"])
                self.assertEqual(initial["runs"], [])
                self.assertTrue(initial["ui_only"])
                for n in range(1, 6):
                    demo = f"DEMO-{n:02d}"
                    source = ROOM if n % 2 else SECOND
                    self.room.current = source
                    root = self.room.request(demo)

                    def at(stage, expected_project=demo):
                        return lambda v: any(
                            r["project"] == expected_project and r["stage"] == stage and not r["pending"]
                            for r in v["runs"]
                        )

                    wait_for(at("awaiting_spec"))
                    request = self.room.events[-1]
                    self.assertEqual(request["room_id"], source)
                    self.assertEqual(len(self.room.assigned), 2 * (n - 1))
                    self.room.answer(request)
                    self.room.answer(request)
                    done = wait_for(at("ui_reviewed"))
                    self.assertEqual(len(done["runs"]), n)
                    run = done["selected"]["run"]
                    self.assertEqual(run["input"]["room"], source)
                    self.assertEqual(run["input"]["root"], root["event_id"])
                    self.assertEqual(run["project"]["id"], demo)
                    self.assertEqual(len(self.room.assigned), n * 2)
                    self.assertIsNone(run["deployment"])
                    self.assertIsNone(run["release"])
                    for role, agent in (("build", IMPL), ("review", REVIEW)):
                        receipt = run[role]["agent"]["room"]
                        self.assertEqual(receipt["room"], source)
                        self.assertEqual(receipt["mxid"], agent)
                        self.assertEqual(receipt["spec_digest"], run["spec"]["digest"])
                    path = home / "artifacts" / run["id"] / "tests-0.json"
                    checks = json.loads(path.read_bytes())["agent_spec"]
                    self.assertTrue(checks["automatic_passed"])
                    self.assertEqual(checks["manual_pending"], 3)
                self.assertEqual(len(self.room.tasks), 5)
            finally:
                worker.terminate()
                worker.wait(timeout=10)
