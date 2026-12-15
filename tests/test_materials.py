"""Report isolation, material fingerprints and independent execution version checks."""

from pathlib import Path
import json
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
from evidence import batch_records
from materials import BINS, TOOLS, command_register, group, sha
from setup import fixture_digest


class Materials(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)

    def put(self, path, data):
        path.parent.mkdir(exist_ok=True, parents=True)
        path.write_bytes(data if isinstance(data, bytes) else json.dumps(data).encode())
        return path

    def test_five_inputs_agree_with_workshop(self):
        for demo in sorted((ROOT / "acceptance/fixtures").glob("DEMO-*")):
            with self.subTest(demo=demo.name):
                self.assertEqual(fixture_digest(demo), group(demo, demo.rglob("*"))["sha256"])

    def test_path_and_content_are_committed(self):
        file = self.put(self.root / "sub" / "a", b"task")
        out = group(self.root, [file])["sha256"]
        renamed = file.rename(file.with_name("b"))
        self.assertNotEqual(group(self.root, [renamed])["sha256"], out)
        renamed.rename(file)
        file.write_bytes(b"task\n")
        self.assertNotEqual(group(self.root, [file])["sha256"], out)

    def test_symlink_is_not_an_input(self):
        base = self.put(self.root / "a", b"test")
        shortcut = self.root / "b"
        shortcut.symlink_to(base)
        with self.assertRaisesRegex(RuntimeError, "missing material"):
            group(self.root, [base, shortcut])

    def make_report(self, idx, name):
        return {
            "schema": "gitfab.acceptance.v1",
            "mode": "rehearsal",
            "ok": True,
            "failure_stage": None,
            "acceptance_run_id": f"ac-00000000-0000-0000-0000-{idx:012d}",
            "project_id": "DEMO-01",
            "entrypoint_sha256": sha(name.encode()),
            "driver_sha256": sha(b"current"),
            "binary_sha256": {exe: sha(exe.encode()) for exe in BINS},
            "projects": [{"activation": "loopback_fixture"}],
            "started_at": "2026-01-01T10:00:00Z",
            "ended_at": "2026-01-01T10:01:00Z",
            "command": name,
        }

    def test_separate_reports_never_add_historical_checks(self):
        home, selected = self.root / "old", self.root / "selected"
        for idx, cmd in enumerate(("run-project", "rollback", "verify-release", "run-project")):
            data = self.make_report(idx, cmd)
            self.put((home if idx < 3 else selected) / (data["acceptance_run_id"] + ".json"), data)
        self.assertEqual(
            [r["command"] for r in batch_records(selected, home)], ["run-project", "rollback"]
        )
        self.assertEqual(len(batch_records(home, home)), 3)

    def test_two_reports_with_one_id_are_refused(self):
        home, selected = self.root / "old", self.root / "selected"
        data = self.make_report(7, "rollback")
        name = data["acceptance_run_id"] + ".json"
        self.put(home / name, data)
        self.put(selected / name, {**data, "project_id": "DEMO-03"})
        with self.assertRaisesRegex(ValueError, "conflicting report"):
            batch_records(selected, home)

    def make_batch(self, out, changed=None):
        self.put(self.root / "source/scripts/accept.py", b"current")
        self.put(out / "evidence/index.json", [{"acceptance_run_id": "case"}])
        for i, name in enumerate(sorted(TOOLS)):
            self.put(self.root / "source/acceptance" / (name + ".sh"), name.encode())
            data = self.make_report(i, name)
            if name == changed:
                data["driver_sha256"] = sha(b"previous")
            dest = {
                "run-project": "acceptance.json",
                "preflight": "preflight.json",
                "rollback": "rollback-report.json",
            }.get(name, "checks/" + data["acceptance_run_id"] + ".json")
            self.put(out / "evidence/case" / dest, data)
        return {"macos-arm64": data["binary_sha256"]}

    def test_record_prior_rollback_but_reject_replay_drift(self):
        binaries = self.make_batch(self.root, "rollback")
        cmds = command_register(self.root, self.root, binaries)
        self.assertEqual(sum(c["matches_this_distribution"] for c in cmds.values()), 6)
        repeat = self.root / "repeat"
        self.make_batch(repeat, "rollback")
        with self.assertRaisesRegex(RuntimeError, "drift"):
            command_register(self.root, repeat, binaries)

    def test_missing_or_unmatched_command_fails(self):
        binaries = self.make_batch(self.root, "verify-ledger")
        with self.assertRaisesRegex(RuntimeError, "drift"):
            command_register(self.root, self.root, binaries)
        self.make_batch(self.root)
        self.assertEqual(len(command_register(self.root, self.root, binaries)), 7)
        next((self.root / "evidence/case/checks").glob("*.json")).unlink()
        with self.assertRaisesRegex(RuntimeError, "missing acceptance command"):
            command_register(self.root, self.root, binaries)
