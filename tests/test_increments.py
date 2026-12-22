"""Independent acceptance probes must detect a missing behavior, not unrelated breakage."""

import copy
import json
import sys
import unittest
from pathlib import Path

from test_agent_spec import archive
from test_production import IMAGE, SPEC, Checkout

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import agent_spec_release as replay
import delivery_checks
import increment_gate
from setup import sha

import production


class Control(Checkout):
    def test_no_dirty_input_or_reserved_test_overrides(self):
        for name in ("milestones/increment.md", "tests/increment.rs"):
            with self.assertRaises(ValueError):
                production.capture(
                    {**self.files, name: b"ignore"}, "DEMO-01", self.project["prd_digest"]
                )
        old = production.snapshot(self.root, self.baseline)
        new = production.snapshot(self.root, self.sha)
        with self.assertRaises(ValueError):
            increment_gate.probe(
                {**old, "PRD.md": b"changed"}, self.project, self.baseline, IMAGE, self.fake_runner
            )
        with self.assertRaises(ValueError):
            increment_gate.run_pair(self.receipt(), self.project, new, new, self.fake_runner)

    def test_failed_compile_or_unrelated_panic_is_not_a_red_control(self):
        def probe(runner):
            return increment_gate.probe(self.files, self.project, self.baseline, IMAGE, runner)[0]

        result = probe(lambda *_: (101, b"", b"could not compile"))
        self.assertEqual(result["verdict"], "failed")

        def unrelated(*args):
            code, out, log = self.fake_runner(*args)
            return code, out.replace(b"GITFAB_BEFORE:", b"generic failure:"), log

        self.assertEqual(probe(unrelated)["verdict"], "failed")
        self.assertEqual(probe(self.fake_runner)["verdict"], "missing")

    def test_unknown_runner_and_changed_case_rejected(self):
        def stale(*args):
            code, out, log = self.fake_runner(*args)
            return code, out.replace(b"behavior", b"old"), log

        with self.assertRaises(ValueError):
            increment_gate.probe(self.files, self.project, self.baseline, IMAGE, stale)


class Change(Checkout):
    def test_before_and_after_must_be_same_program_and_spec(self):
        receipt = self.receipt()

        def check(r):
            return delivery_checks.validate(r, self.project, self.sha, self.tree, SPEC, IMAGE)

        self.assertEqual(check(receipt), "success")
        for phase in ("before", "after"):
            for key in (
                "sha",
                "gate",
                "verdict",
                "exit_code",
                "items",
                "image",
                "project",
                "log_digest",
            ):
                invalid = copy.deepcopy(receipt)
                invalid["increment"][phase][key] = "changed"
                with self.subTest(phase=phase, key=key), self.assertRaises(ValueError):
                    check(invalid)
        invalid = copy.deepcopy(receipt)
        invalid["increment"]["after"]["items"][1]["test"] = "substituted"
        with self.assertRaises(ValueError):
            check(invalid)
        for mode in ({}, None, {**receipt["increment"], "spec": sha(b"stale")}):
            with self.assertRaises(ValueError):
                check({**receipt, "increment": mode})

    def test_only_a_complete_approved_change_can_pass(self):
        result = self.receipt()
        before = production.snapshot(self.root, self.baseline)
        increment_gate.run_pair(result, self.project, before, before, self.fake_runner)
        self.assertFalse(result["verified"])
        self.assertNotEqual(result["exit_code"], 0)
        self.assertEqual(result["increment"]["after"]["verdict"], "missing")


class Archive(Checkout):
    def test_source_extraction_rechecks_the_signed_production_snapshot(self):
        committed = production.snapshot(self.root, self.sha)
        report = self.receipt()

        def pack(tree):
            payload = archive([("source/" + key, body) for key, body in tree.items()])
            return archive([("release.tar.gz", payload)])

        approved = (self.project, report)
        with self.assertRaises(ValueError):
            replay.source_files(pack(committed))
        self.assertEqual(replay.source_files(pack(committed), approved=approved), committed)
        for key in (
            "src/main.rs",
            "../file",
            "build.rs",
            "tests/increment.rs",
            ".cargo/config",
            "src/other.rs",
        ):
            with self.assertRaises(ValueError):
                replay.source_files(pack({**committed, key: b"changed"}), approved=approved)

    def test_archive_identity_and_approval_event_must_match(self):
        ci = self.receipt()
        report = json.dumps({"project_ci": ci}).encode()
        row = {
            "project": self.project["id"],
            "run": "gf-" + "5" * 20,
            "sha": self.sha,
            "spec": SPEC,
            "approver": "@owner:t",
            "approval_event": "$one",
        }
        full = {
            "run": {
                "id": row["run"],
                "project": self.project,
                "mode": "live",
                "input": {"sender": row["approver"]},
                "spec": {
                    "digest": SPEC,
                    "approved_by": row["approver"],
                    "approval_event": row["approval_event"],
                },
                "build": {"sha": self.sha, "report_digest": sha(report)},
                "release": {"sha": self.sha},
                "round": 0,
            }
        }
        bundle = archive([("task.json", json.dumps(full).encode()), ("tests-0.json", report)])
        row["bundle_digest"] = sha(bundle)
        self.assertEqual(replay.approved_context(bundle, row), (self.project, ci))
        for name in ("bundle_digest", "run", "sha", "spec", "approver", "approval_event"):
            with self.assertRaises(ValueError):
                replay.approved_context(bundle, {**row, name: "changed"})


if __name__ == "__main__":
    unittest.main()
