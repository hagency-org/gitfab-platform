"""Unit checks for the supplemental container probe, independent of Docker."""

import json
import sys
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import mdcheck_probe as probe

SHA = "ab" * 20
TAG = "v1.123.0"
IMAGE = "sha256:" + "33" * 32
CID = "48" * 32


class Probe(unittest.TestCase):
    def setUp(self):
        self.broken = set()
        self.calls = []
        for op in ("query", "docker"):
            mocked = patch.object(probe, op, getattr(self, op))
            mocked.start()
            self.addCleanup(mocked.stop)

    def query(self, port, path, data=None):
        self.assertEqual(port, 53231)
        if path == "/health":
            return 200, {"status": "ok"}
        if path == "/version":
            return 200, {"git_sha": "other" if "version" in self.broken else SHA, "version": TAG}
        if len(data) > probe.LIMIT:
            return 413, {}
        if data == b"\xff":
            return 400, {}
        if data == probe.MULTIPLE:
            finding = {"rule_id": "MD002", "line": 2, "severity": "error"}
            n = 1 if "multiple" in self.broken else 2
            return 200, {"findings": [finding] * n, "summary": {"error": n, "warning": 0}}
        rule = {
            b"#\n": None if "heading" in self.broken else "MD001",
            b" # Title\n": "MD001",
            probe.BAD: "MD002",
            probe.WARNING: "MD003",
        }.get(data)
        return 200, {"findings": [{"rule_id": rule}] if rule else []}

    def docker(self, *args, data=None, check=True):
        self.calls.append(args)
        if args[0] == "port":
            host = "0.0.0.0" if "bind" in self.broken else "127.0.0.1"
            return SimpleNamespace(stdout=f"{host}:53231\n".encode())
        if args[0] == "rm":
            self.assertEqual(args[1:], ("-f", CID))
            return SimpleNamespace(returncode=0)
        for flag in ("--rm", "--pull=never", "--read-only", "--cap-drop=ALL"):
            self.assertIn(flag, args)
        self.assertEqual(args[-1], IMAGE)
        if "-d" in args:
            return SimpleNamespace(stdout=CID.encode())
        self.assertIn("--network=none", args)
        self.assertIn("--entrypoint", args)
        self.assertFalse(check)
        status, obj = self.query(53231, "/check", data)
        code = 2 if status != 200 else int(data == probe.BAD)
        if "exit" in self.broken and data == probe.BAD:
            code = 0
        if "content" in self.broken and data == probe.CLEAN:
            obj = {"different": True}
        return SimpleNamespace(stdout=json.dumps(obj).encode(), returncode=code)

    def test_counts_and_checks_real_exit_codes(self):
        result = probe.inspect_image(IMAGE, TAG, SHA)
        self.assertTrue(result["ok"])
        self.assertEqual(len(result["observations"]), 17)
        self.assertEqual(sum("-i" in call for call in self.calls), 6)
        self.assertEqual(self.calls.count(("rm", "-f", CID)), 1)

    def test_detects_heading_version_cli_and_json_errors(self):
        self.broken = {"heading", "version", "exit", "content"}
        result = probe.inspect_image(IMAGE, TAG, SHA)
        self.assertFalse(result["ok"])
        self.assertEqual(
            result["failed"],
            [
                "GET /version",
                "POST /check bare hash",
                "mdcheck stdin valid",
                "mdcheck stdin empty link",
            ],
        )

    def test_each_empty_link_gets_its_own_finding(self):
        self.broken = {"multiple"}
        result = probe.inspect_image(IMAGE, TAG, SHA)
        self.assertEqual(result["failed"], ["POST /check multiple empty links on one line"])

    def test_rejects_tags_and_cleans_up_on_error(self):
        with self.assertRaises(ValueError):
            probe.inspect_image("org/image:latest", TAG, SHA)
        self.assertFalse(self.calls)
        self.broken = {"bind"}
        with self.assertRaises(RuntimeError):
            probe.inspect_image(IMAGE, TAG, SHA)
        self.assertEqual(self.calls[-1], ("rm", "-f", CID))
