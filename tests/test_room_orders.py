"""Real GitFab process, board sync and agent-spec. Matrix/Hagency identities are test doubles."""

import json
import os
import shutil
import socket
import sqlite3
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from urllib.error import HTTPError, URLError
from urllib.request import ProxyHandler, build_opener

from room_fixture import COORD, IMPL, OWNER, PROJECT, REVIEW, ROOM, Room

ROOT = Path(__file__).resolve().parents[1]
BIN = Path(os.environ.get("GITFAB_BIN", ROOT / "target/debug/gitfab-platform")).resolve()
SPEC = os.environ.get("AGENT_SPEC_BIN")


class RoomOrders(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.home = Path(temp.name) / "fixture"
        self.room = Room()
        self.room.start()
        self.addCleanup(self.room.close)
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        self.base = f"http://127.0.0.1:{port}"
        subprocess.run(
            [
                sys.executable,
                ROOT / "scripts/setup.py",
                "--home",
                self.home,
                "--bin-dir",
                BIN.parent,
                "--port",
                str(port),
                "--registry",
                "127.0.0.1:15100/fixture",
            ],
            capture_output=True,
            check=True,
        )
        # This disposable profile talks only to an in-memory, loopback protocol double.
        self.cfg = self.home / "config.json"
        config = json.loads(self.cfg.read_text())
        for who in ["reader", "writer"]:
            token = self.home / f"{who}.token"
            token.write_text(who + "-fixture")
            token.chmod(0o600)
        config.update(
            mode="live",
            owner=OWNER,
            timeout_secs=160,
            platform="linux/amd64",
            registry=None,
            hagency={
                "base": self.room.base,
                "room": ROOM,
                "project": PROJECT,
                "coordinator": COORD,
                "token_file": str(self.home / "writer.token"),
                "reader_token_file": str(self.home / "reader.token"),
                "agents": {"implementer": IMPL, "reviewer": REVIEW},
                "ui_only": True,
            },
        )
        self.cfg.write_text(json.dumps(config))
        self.env = {
            k: v
            for k, v in os.environ.items()
            if k
            in {
                "PATH",
                "HOME",
                "AGENT_SPEC_BIN",
                "RUSTUP_TOOLCHAIN",
                "CARGO_HOME",
                "TMPDIR",
                "LANG",
            }
        }
        self.env.update(GITFAB_ROOT=str(ROOT), GITFAB_LIVE_WRITE="authorized")

    def cmd(self, *args, fail=False):
        process = subprocess.run(
            [BIN, "--home", self.home, *args],
            cwd=ROOT,
            capture_output=True,
            check=False,
            env=self.env,
            timeout=180,
        )
        self.assertFalse(self.room.errors)
        if fail:
            self.assertNotEqual(process.returncode, 0)
            return
        self.assertEqual(process.returncode, 0, process.stderr.decode())
        return json.loads(process.stdout)

    def submit(self, demo):
        self.room.request(demo)
        self.cmd("sync")
        card = self.room.events[-1]
        self.assertIn("org.octos.approval_request", card["content"])
        self.assertEqual(card["content"]["m.mentions"]["user_ids"], [])
        return card

    def test_closed_by_default(self):
        self.cmd("sync")
        self.assertEqual(self.cmd("roster")["implementer"]["puppetMxid"], IMPL)
        self.assertEqual(len(self.cmd("roster", "--all")["available"]), 2)
        self.room.event(
            OWNER,
            {
                "msgtype": "m.text",
                "body": "@工坊 DEMO-01 建立服务并发布",
                "m.mentions": {"user_ids": [COORD]},
            },
        )
        self.assertEqual(self.cmd("sync")["inbound"], 0)
        self.assertEqual(self.cmd("status"), [])
        self.room.change = "paused"
        self.cmd("preflight", fail=True)
        self.room.change = "suspended"
        self.cmd("roster", fail=True)
        self.room.change = None
        card = self.submit("DEMO-01")
        self.room.answer(card, sender=IMPL)
        self.cmd("sync")
        self.assertIsNone(self.cmd("step"))
        self.assertEqual(self.cmd("status")[0]["stage"], "awaiting_spec")
        self.assertFalse(self.room.assigned)
        self.room.answer(card, approve=False)
        self.cmd("sync")
        self.assertEqual(self.cmd("status")[0]["stage"], "needs_revision")
        self.room.answer(card)
        self.cmd("sync")
        self.assertIsNone(self.cmd("step"))
        self.assertFalse(self.room.assigned)
        cfg = json.loads(self.cfg.read_bytes())
        cfg["implementer"] = str(ROOT / "adapters/implementer")
        cfg["reviewer"] = str(ROOT / "adapters/reviewer")
        self.cfg.write_text(json.dumps(cfg))
        self.cmd("status", fail=True)
        cfg["implementer"] = cfg["reviewer"] = None
        cfg["hagency"]["agents"]["reviewer"] = IMPL
        self.cfg.write_text(json.dumps(cfg))
        self.cmd("status", fail=True)

    def test_swapping_roles_invalidates_authorization(self):
        self.cmd("sync")
        self.room.answer(self.submit("DEMO-01"))
        self.cmd("sync")
        cfg = json.loads(self.cfg.read_bytes())
        cfg["hagency"]["agents"] = {"implementer": REVIEW, "reviewer": IMPL}
        self.cfg.write_text(json.dumps(cfg))
        self.cmd("step", fail=True)
        self.assertFalse(self.room.assigned)

    @unittest.skipUnless(SPEC, "set AGENT_SPEC_BIN to agent-spec 2.0.0")
    def test_changed_approval_card_stops_before_assignment(self):
        self.cmd("sync")
        card = self.submit("DEMO-01")
        self.room.answer(card)
        self.cmd("sync")
        card["content"]["org.octos.approval_request"]["summary"] = "changed after approval"
        stopped = self.cmd("step")
        self.assertEqual(stopped["stage"], "manual")
        self.assertIn("审批", stopped["reason"])
        self.assertFalse(self.room.assigned)

    def test_missing_verifier_does_not_dispatch(self):
        self.cmd("sync")
        self.room.answer(self.submit("DEMO-01"))
        self.cmd("sync")
        self.env["AGENT_SPEC_BIN"] = str(self.home / "no-such-tool")
        stopped = self.cmd("step")
        self.assertEqual(stopped["stage"], "manual")
        self.assertIn("agent-spec", stopped["reason"])
        self.assertFalse(self.room.assigned)

    @unittest.skipUnless(
        SPEC and shutil.which("node"), "set AGENT_SPEC_BIN to agent-spec 2.0.0 and install Node"
    )
    def test_structured_rejection_is_read_back_and_never_retried_automatically(self):
        self.cmd("sync")
        self.room.answer(self.submit("DEMO-01"))
        self.cmd("sync")

        def events(request):
            root = request["event_id"]

            def notify(actor, key, kind):
                self.room.event(
                    actor,
                    {
                        "msgtype": "m.notice",
                        "body": "secret body",
                        "m.relates_to": {"rel_type": "m.thread", "event_id": root},
                        "org.hagency.request_event_id": key,
                        "org.hagency.request_notice": {
                            "version": 1,
                            "kind": kind,
                            "requestEventId": key,
                            "deviceState": "unassigned",
                            "deviceName": "private laptop",
                            "observedAtMs": 31,
                        },
                    },
                )

            notify(REVIEW, root, "failed")
            notify(IMPL, "$other", "expired")
            notify(IMPL, root, "waiting")
            notify(IMPL, root, "rejected")

        self.room.respond = events
        stopped = self.cmd("step")
        self.assertEqual(stopped["stage"], "manual")
        self.cmd("sync")
        self.assertIsNone(self.cmd("step"))
        with sqlite3.connect(self.home / "workshop.sqlite") as conn:
            rows = [
                s[0]
                for s in conn.execute(
                    "SELECT signed FROM assignment_observations ORDER BY seq"
                )
            ]
            self.assertEqual(
                conn.execute("SELECT count(*) FROM assignments").fetchone()[0], 1
            )
        self.assertEqual(
            [json.loads(s)["observation"]["state"] for s in rows],
            ["dispatched", "waiting", "rejected"],
        )
        self.assertNotIn("private laptop", str(rows))
        self.assertNotIn("secret body", str(rows))

    @unittest.skipUnless(
        SPEC and shutil.which("node"),
        "set AGENT_SPEC_BIN to agent-spec 2.0.0 and install Node",
    )
    def test_wrong_spec_stops_before_review(self):
        self.cmd("sync")
        self.room.answer(self.submit("DEMO-01"))
        self.cmd("sync")
        self.room.change = "wrong_spec"
        stopped = self.cmd("step")
        self.assertEqual(stopped["stage"], "manual")
        self.assertIn("回复", stopped["reason"])
        self.cmd("sync")
        self.assertIsNone(self.cmd("step"))
        self.assertEqual(len(self.room.assigned), 1)

    @unittest.skipUnless(
        SPEC and shutil.which("node"), "set AGENT_SPEC_BIN to agent-spec 2.0.0 and install Node"
    )
    def test_five_proposals(self):
        self.cmd("sync")
        for i in range(1, 6):
            with self.subTest(project=i):
                demo = f"DEMO-{i:02d}"
                card = self.submit(demo)
                self.assertIsNone(self.cmd("step"))
                self.room.answer(card)
                self.room.answer(card)
                self.cmd("sync")
                ready = self.cmd("step")
                self.assertEqual(ready["stage"], "review_ready", ready)
                self.cmd("sync")
                end = self.cmd("step")
                self.assertEqual(end["stage"], "ui_reviewed", end)
                self.cmd("sync")
                self.assertIsNone(self.cmd("step"))
                run = self.cmd("status", end["run"])["run"]
                self.assertIsNone(run["release"])
                self.assertIsNone(run["deployment"])
                self.assertEqual(run["build"]["agent"]["room"]["mxid"], IMPL)
                self.assertEqual(run["review"]["agent"]["room"]["mxid"], REVIEW)
                self.assertEqual(len(self.room.assigned), i * 2)
                for ticket, data in self.room.assigned[-2:]:
                    self.assertEqual(data["spec"], run["spec"])
                    self.assertEqual(ticket["spec_digest"], run["spec"]["digest"])
                directory = self.home / "artifacts" / run["id"]
                checks = json.loads((directory / "tests-0.json").read_bytes())["agent_spec"]
                self.assertTrue(checks["automatic_passed"])
                self.assertEqual(checks["manual_pending"], 3)
                self.assertEqual((directory / "delivery-v1.md").read_text(), run["spec"]["body"])
                self.cmd("verify", run["id"])
        self.check_proposal_download(run, directory)

    def check_proposal_download(self, run, folder):
        # Work only in this test's disposable fixture, after the five jobs have stopped.
        http = build_opener(ProxyHandler({}))
        state = self.base + "/api/state?run=" + run["id"]
        process = subprocess.Popen(
            [BIN, "--home", self.home, "serve"],
            cwd=ROOT,
            env=self.env,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        try:
            for _ in range(100):
                self.assertIsNone(process.poll())
                try:
                    with http.open(state, timeout=2) as response:
                        checks = json.load(response)["delivery_checks"]
                    break
                except URLError:
                    time.sleep(0.1)
            else:
                self.fail("loopback server did not become ready")
            self.assertEqual(checks["manual_pending"], 3)
            diff = run["build"]["commit_url"]
            self.assertTrue(diff.startswith(self.base + "/api/artifact?"))
            with http.open(diff, timeout=5) as response:
                self.assertEqual(response.read(), (folder / "changes-0.diff").read_bytes())
            for name in ("tests-0.json", "proposal-0.json", "changes-0.diff", "delivery-v1.md"):
                path = folder / name
                initial = path.read_bytes()
                path.write_bytes(initial + b"changed")
                with http.open(state, timeout=5) as response:
                    self.assertTrue(json.load(response)["delivery_checks"]["unavailable"])
                with self.assertRaises(HTTPError) as failure:
                    http.open(diff, timeout=5)
                self.assertEqual(failure.exception.code, 404)
                failure.exception.close()
                path.write_bytes(initial)
        finally:
            process.terminate()
            process.wait(timeout=15)


if __name__ == "__main__":
    unittest.main()
