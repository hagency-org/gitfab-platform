"""Checks for the transition from a room answer to a candidate and its review."""
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))

import increment
import room_jobs
import task_browser
from order_checks import OrderError
from production import EDITABLE
from runner_link import encode


class EditScope(unittest.TestCase):
    def test_signed_reimport_feedback_limits_repair_without_hiding_the_review_diff(self):
        order = {"ui": False, "agents": {"implementer": "a", "reviewer": "b"}, "review_room": "other"}
        run = {
            "project": {"id": "DEMO-05", "production": True}, "round": 1,
            "input": {"room": "original"}, "order": order,
            "browser_hold": {"sha": "a" * 40, "image": "img", "probe": "hash",
                             "samples": [{"after": [1, 1]}], "signer": "private"},
        }
        current = {"src/main.rs": "core" * 12000, "src/app.js": "ui", "src/increment.rs": "test"}
        ask = room_jobs.responder(None, None, run, None)
        impl = {"role": "implementer", "room": {"mxid": "a", "room": "original"}}
        review = {"role": "reviewer", "room": {"mxid": "b", "room": "other"}}
        with patch.object(room_jobs, "rpc") as rpc:
            rpc.return_value = ({"edits": [{"path": "src/app.js"}]}, impl)
            ask("implementer", {"current": current})
            data = rpc.call_args.args[-1]
            self.assertLess(len(encode(data)), 46000)
            self.assertNotIn("signer", data["browser_regression"])
            self.assertNotIn("src/main.rs", data["current"])
            self.assertIn("src/main.rs", current)
            rpc.return_value = ({"edits": [{"path": "src/main.rs"}]}, impl)
            with self.assertRaisesRegex(OrderError, "edit_protected"):
                ask("implementer", {"current": current})
            rpc.return_value = ({}, review)
            ask("reviewer", {"diff": "complete diff"})
            self.assertEqual(rpc.call_args.args[-1]["diff"], "complete diff")

    def test_read_only_scaffold_is_not_an_instruction_to_edit_it(self):
        for path in EDITABLE:
            self.assertIn(path, increment.IMPLEMENT)
        self.assertIn("src/runtime.rs", increment.IMPLEMENT)
        self.assertIn("只读", increment.IMPLEMENT)

    def test_diagnostics_are_distinct_and_do_not_echo_code(self):
        original = {"src/main.rs": "fn main() {}"}
        run = {"project": {"production": True}, "order": {"ui": False}}
        good = {"path": "src/main.rs", "before": "{}", "after": "{ /* changed */ }"}
        for path, error in [
            ("src/runtime.rs", "edit_protected"),
            ("Cargo.toml", "edit_protected"),
            ("src/main.rs", "edit_conflict"),
        ]:
            bad = {"path": path, "before": "not found", "after": "private input"}
            with self.subTest(path=path), patch.object(increment, "read_sources", return_value=(original, "")), \
                 patch.object(increment, "context", return_value={}), \
                 patch.object(room_jobs, "responder", return_value=lambda *_: ({"edits": [good, bad], "rationale": "test"}, {})), \
                 self.assertRaisesRegex(OrderError, "^" + error + "$"):
                room_jobs.service_adapter(None, None, run, {}, "implementer", {})
            self.assertEqual(original["src/main.rs"], "fn main() {}")


class ReceiptFixture(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.home = Path(temp.name).resolve()
        self.keys = self.home / "browser-trust"
        self.keys.mkdir()
        self.binary = Path(os.environ.get("GITFAB_BIN_DIR", Path(__file__).resolve().parents[1] / "target/debug")) / "gitfab"
        self.run_data = {
            "id": "gf-" + "a" * 20, "project": {"id": "DEMO-02"}, "round": 1,
            "spec": {"digest": "sha256:" + "1" * 64}, "build": {"sha": "b" * 40},
        }
        run = self.run_data
        self.tests = {
            "passed": True, "execution_mode": "live", "platform": "linux/amd64",
            "round": 1, "sha": run["build"]["sha"], "spec_digest": run["spec"]["digest"],
            "tested_image": "sha256:" + "2" * 64, "linux_report_digest": "sha256:" + "3" * 64,
        }
        self.record = task_browser.binding(run["id"], 1, run["spec"]["digest"], run["build"]["sha"], self.tests)
        self.record["result"] = dict(task_browser.EXPECTED, version="159.0.1.2")
        self.folder = self.home / "browser" / (run["id"] + "-1")
        self.folder.mkdir(parents=True)

    def write(self, record):
        file = self.folder / "receipt.json"
        file.write_bytes(encode(record))
        file.chmod(0o600)

    def review(self):
        return task_browser.review(self.home, self.binary, self.run_data, self.tests)


class BrowserReceipt(ReceiptFixture):
    def test_opt_in_and_required_evidence(self):
        with tempfile.TemporaryDirectory() as blank:
            self.assertEqual(task_browser.review(Path(blank), self.binary, self.run_data, self.tests), {})
        with self.assertRaises(FileNotFoundError):
            self.review()
        self.run_data["project"]["id"] = "DEMO-01"
        self.assertEqual(self.review(), {})

    def test_signed_record_still_has_to_match_every_bound_value(self):
        original = encode(self.tests)
        with patch.object(task_browser, "verify") as check:
            self.write(self.record)
            self.assertEqual(self.review()["browser"]["result"], self.record["result"])
            check.assert_called_once_with(self.binary, self.folder, self.keys)
            for key in self.record:
                if key == "result":
                    continue
                with self.subTest(field=key), self.assertRaises(ValueError):
                    self.write({**self.record, key: True if key == "round" else "different"})
                    self.review()
            for changed in ({"draft": "lost"}, {"counts": [2, True, 1]}, {"replicas": 1},
                            {"version": "wrong"}, {"extra": "untrusted"}):
                with self.subTest(change=changed), self.assertRaises(ValueError):
                    self.write(dict(self.record, result={**self.record["result"], **changed}))
                    self.review()
            self.tests["passed"] = False
            with self.assertRaises(ValueError):
                self.review()
            self.tests["passed"] = True
            self.assertEqual(original, encode(self.tests))


class BrowserSignature(ReceiptFixture):
    def test_real_signature_rejects_changed_screenshot_and_replaced_signer(self):
        self.write(self.record)
        picture = self.folder / "page.png"
        picture.write_bytes(b"image fixture")
        picture.chmod(0o600)
        for keys in (self.keys, self.home / "different"):
            keys.mkdir(exist_ok=True)
            subprocess.run([self.binary, "keygen", "--key-id", "workshop", "--dir", keys],
                           check=True, stdout=subprocess.DEVNULL)
            (keys / "workshop.pub").chmod(0o600)
        subprocess.run([self.binary, "manifest", self.folder, "--workshop-key", self.keys / "workshop.key"],
                       check=True, stdout=subprocess.DEVNULL)
        (self.folder / "manifest.json").chmod(0o600)
        self.assertEqual(self.review()["browser"]["sha"], self.record["sha"])
        picture.write_bytes(b"different")
        with self.assertRaisesRegex(ValueError, "signature"):
            self.review()
        picture.write_bytes(b"image fixture")
        (self.keys / "workshop.pub").write_bytes((self.home / "different/workshop.pub").read_bytes())
        with self.assertRaisesRegex(ValueError, "signature"):
            self.review()


if __name__ == "__main__":
    unittest.main()
