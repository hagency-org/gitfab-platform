"""Probe on a fixed operator transport. No service, credentials or container needed."""

import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import node_status as nodes
from runner_link import strict
from setup import sha


class Probes(unittest.TestCase):
    def setUp(self):
        self.session = tempfile.TemporaryDirectory()
        self.addCleanup(self.session.cleanup)
        self.root = Path(self.session.name).resolve()
        self.scope = sha(b"coordinator")
        self.image = sha(b"pinned")
        self.config = {
            "platform": "linux/amd64",
            "projects": [{"id": "DEMO-01", "repo": "example/one"}],
            "nodes": {"image": self.image},
        }
        self.runner = dict(self.config, image=self.image)
        self.basic = {"schema": "gitfab.dispatch.v2", "scope": self.scope}
        self.challenge = dict(self.basic, op="challenge")

    def office(self, packet):
        return nodes.office(self.root, packet, self.scope)

    def test_probe_nonce_is_single_use_and_does_not_authorize_actions(self):
        challenge = self.office(self.challenge)
        self.assertFalse((self.root / "probe.json").exists())
        report = dict(
            self.basic,
            op="report",
            worker=None,
            nonce=challenge["nonce"],
            linux={"elapsed": 51, "tmux": None},
        )
        for change in [
            {"nonce": "f" * 32},
            {"scope": sha(b"other")},
            {"op": "agent"},
            {"worker": {"name": "secret"}},
            {"worker": {"session": 1, "pane": True}},
            {"linux": {"elapsed": 15100, "tmux": None}},
            {"extra": "field"},
        ]:
            with self.assertRaises(ValueError):
                self.office(dict(report, **change))
        accepted = self.office(report)
        self.assertEqual(accepted, strict((self.root / "probe.json").read_bytes()))
        with self.assertRaises(OSError):
            self.office(report)
        nxt = self.office(self.challenge)
        with (
            patch.object(nodes, "now", return_value=nxt["at"] + 20_001),
            self.assertRaises(ValueError),
        ):
            self.office(dict(report, nonce=nxt["nonce"]))

    def test_ping_is_observational_and_bound_to_one_profile(self):
        ask = nodes.ping(self.config, "1" * 32)
        with (
            patch.object(nodes.subprocess, "run") as cmd,
            patch.object(nodes, "session", return_value=None),
        ):
            for wrong in (
                dict(ask, url="https://example.invalid"),
                dict(ask, nonce="a"),
                dict(ask, scope=sha(b"other")),
                dict(ask, op="deploy"),
            ):
                with self.assertRaises(ValueError):
                    nodes.reply(wrong, self.runner)
            cmd.assert_not_called()
            cmd.return_value.stdout = b"wrong"
            with self.assertRaises(ValueError):
                nodes.reply(ask, self.runner)
            cmd.return_value.stdout = self.image.encode()
            answer = nodes.reply(ask, self.runner)
            self.assertIsNone(answer["tmux"])
            self.assertEqual(
                cmd.call_args.args[0],
                ["docker", "image", "inspect", "--format", "{{.Id}}", self.image],
            )
            self.assertNotIn("projects", answer)

    def test_separate_worker_and_runner_availability(self):
        def exchange(where, packet, timeout):
            self.assertLessEqual(timeout, 12)
            if where == "linux":
                raise subprocess.TimeoutExpired("private", 1)
            self.assertEqual(where, "coordinator")
            return self.office(packet)

        env = {
            "GITFAB_RUNNER_TRANSPORT": "linux",
            "GITFAB_OFFICE_TRANSPORT": "coordinator",
        }
        with (
            patch.dict(os.environ, env, clear=True),
            patch.object(nodes, "transport", side_effect=exchange),
        ):
            result = nodes.measure(self.config, self.scope, "gitfab.dispatch.v2")
            self.assertIsNone(result["linux"])
            self.assertEqual(result["scope"], self.scope)

    def test_tmux_never_collects_a_command_name_or_screen(self):
        env = {"TMUX": "ignored", "TMUX_PANE": "%12"}
        with (
            patch.dict(os.environ, env, clear=True),
            patch.object(nodes.subprocess, "run") as cmd,
        ):
            cmd.return_value.stdout = b"$0 %12\n"
            self.assertEqual(nodes.session(), {"session": 0, "pane": 12})
            self.assertEqual(
                cmd.call_args.args[0],
                [
                    "tmux",
                    "display-message",
                    "-p",
                    "-t",
                    "%12",
                    "#{session_id} #{pane_id}",
                ],
            )
            for altered in (b"$0 %13\n", b"$0 %12\nother", b"session title"):
                cmd.return_value.stdout = altered
                self.assertIsNone(nodes.session())


if __name__ == "__main__":
    unittest.main()
