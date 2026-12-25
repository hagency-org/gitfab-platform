"""Negative checks for the isolated Linux browser collector. No network or live tickets."""
import copy
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from types import SimpleNamespace
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import ledger_browser as probe
from runner_link import encode
from setup import sha


def samples():
    return {
        "chromium": "155.0.1.2",
        "samples": [
            dict(width=w, before=[1, 1], after=[0, 0], errors=0, cleared=True)
            for w in (1280, 390)
        ],
    }


class LedgerBrowser(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.home = Path(temp.name).resolve()
        self.task = "gf-" + "a" * 20
        self.commit = "c" * 40
        self.candidate = self.home / "candidates" / self.task
        self.candidate.mkdir(parents=True)
        self.state = self.candidate / "state.json"
        self.report = self.home / "tests-1.json"
        self.content = dict(
            sha=self.commit, tested_image=sha(b"image"), spec_digest=sha(b"spec"), round=1,
            passed=True, platform="linux/amd64", execution_mode="live",
            project_ci={"verified": True}, blackbox={"ok": True},
        )
        self.original = self.candidate / (self.commit + ".json")
        self.write(self.original, encode(self.content))
        self.write(self.report, encode(dict(self.content, linux_report_digest=sha(encode(self.content)))))
        state = dict(
            id=self.task, project="DEMO-05", sha=self.commit, report=sha(encode(self.content)),
            spec=self.content["spec_digest"], tested_image=sha(b"image"), passed=True, round=1,
        )
        self.write(self.state, encode(state))
        self.source = self.home / "fixture"
        self.source.mkdir()
        self.row = dict(
            schema_version="gitfab.memory.v1", event_id="memory-1", signature={"key_id": "workshop"},
            project="DEMO-02", spec=sha(b"other"), module="code", contributor="@private:test",
            token_delta=3,
        )
        self.events = self.source / "events.jsonl"
        self.key = self.source / "workshop.pub"
        self.write(self.events, encode(self.row) + b"\n")
        self.write(self.key, b"source")
        self.args = SimpleNamespace(
            home=self.home, task=self.task, revision=11, bin_dir=self.home, report=self.report,
            input=self.source, report_digest=sha(self.report.read_bytes()),
            fixture_digest=sha(self.events.read_bytes()), key_digest=sha(b"source"),
        )
        keys = self.home / "checks/browser-keys"
        keys.mkdir(parents=True)
        self.write(keys / "workshop.key", b"unused-test-key")
        self.write(keys / "workshop.pub", b"independent")
        self.dest = self.home / "checks/ledger-browser" / (self.task + "-v11")

    @staticmethod
    def write(path, raw):
        path.write_bytes(raw)
        path.chmod(0o600)

    def binding(self):
        return probe.binding(self.home, self.task, 11, self.report, self.args.report_digest)

    def test_separate_coordinator_and_linux_reports_are_both_required(self):
        receipt = self.binding()
        self.assertEqual(receipt["report"], sha(self.report.read_bytes()))
        self.assertNotEqual(receipt["report"], sha(self.original.read_bytes()))
        for field, value in (("round", True), ("spec_digest", sha(b"x")), ("passed", False),
                             ("tested_image", sha(b"other")), ("platform", "linux/arm64")):
            for file in (self.original, self.report):
                before = file.read_bytes()
                new = encode({**probe.strict(before), field: value})
                self.write(file, new)
                with self.subTest(field=field, file=file), self.assertRaises(ValueError):
                    probe.binding(self.home, self.task, 11, self.report, sha(self.report.read_bytes()))
                self.write(file, before)
        with self.assertRaises(ValueError):
            probe.binding(self.home, "../bad", 11, self.report, sha(self.report.read_bytes()))
        self.state.chmod(0o644)
        with self.assertRaises(ValueError):
            self.binding()

    def test_signature_wrong_key_duplicate_and_non_upstream_rows_fail_before_browser(self):
        with patch.object(probe, "observe") as browser, patch.object(probe, "checked") as signature:
            signature.return_value = dict(ok=False, events=1, signed=0, failures=["wrong signer"])
            with self.assertRaisesRegex(ValueError, "signature"):
                probe.measure(self.args)
            signature.return_value = dict(ok=True, events=1, signed=1, failures=[])
            for key in (b"different", b"independent"):
                self.write(self.key, key)
                with self.assertRaises(ValueError):
                    probe.measure(self.args)
            self.write(self.key, b"source")
            for field, value in (("project", "DEMO-05"), ("schema_version", "gitfab.task.v1"),
                                 ("token_delta", True), ("signature", {"key_id": "other"})):
                raw = encode({**self.row, field: value}) + b"\n"
                self.write(self.events, raw)
                self.args.fixture_digest = sha(raw)
                with self.assertRaises(ValueError):
                    probe.measure(self.args)
            raw = (encode(self.row) + b"\n") * 2
            self.write(self.events, raw)
            self.args.fixture_digest = sha(raw)
            signature.return_value.update(events=2, signed=2)
            with self.assertRaisesRegex(ValueError, "duplicate"):
                probe.measure(self.args)
            browser.assert_not_called()
        self.assertFalse(self.dest.exists())

    def test_preserve_failure_but_never_sign_raw_files_or_extra_fields(self):
        good = samples()
        bad = copy.deepcopy(good)
        bad["samples"][1].update(after=[1, 1], errors=1, cleared=False)
        probe.check_samples(good)
        probe.check_samples(bad)
        for field, value in (("filename", "@private:test"), ("width", 360), ("before", [True, 1]),
                             ("after", [False, 0]), ("errors", -1), ("cleared", 1)):
            changed = copy.deepcopy(good)
            changed["samples"][1][field] = value
            with self.subTest(field=field), self.assertRaises(ValueError):
                probe.check_samples(changed)
        with self.assertRaises(ValueError):
            probe.check_samples({**good, "error_text": "private"})
        with self.assertRaises(ValueError):
            probe.check_samples({**good, "samples": good["samples"][:1]})

    def test_abort_or_input_change_cannot_seal_receipt(self):
        def replace(record, work, totals):
            self.assertEqual(totals, {"events": 1, "total": 3})
            (work / "events.jsonl").write_bytes(b"replaced")
            return samples()

        with patch.object(probe, "checked", return_value=dict(ok=True, signed=1, events=1, failures=[])), \
                patch.object(probe, "observe") as run, patch.object(probe.subprocess, "run") as signer:
            run.side_effect = subprocess.TimeoutExpired("node", 75)
            with self.assertRaises(subprocess.TimeoutExpired):
                probe.measure(self.args)
            run.side_effect = replace
            with self.assertRaisesRegex(ValueError, "changed"):
                probe.measure(self.args)
            signer.assert_not_called()
            self.assertFalse(self.dest.exists())
            self.assertEqual(list(self.dest.parent.iterdir()), [])

    def test_existing_evidence_and_candidate_identity_are_immutable(self):
        self.dest.mkdir(parents=True)
        self.write(self.dest / "receipt.json", b"existing")
        with self.assertRaisesRegex(ValueError, "already sealed"):
            probe.measure(self.args)
        self.assertEqual((self.dest / "receipt.json").read_bytes(), b"existing")
        self.write(self.state, encode({**probe.strict(self.state.read_bytes()), "id": "gf-" + "b" * 20}))
        with self.assertRaises(ValueError):
            self.binding()


if __name__ == "__main__":
    unittest.main()
