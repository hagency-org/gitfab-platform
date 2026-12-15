"""Rejected tasks stay stopped. Exercise the explicit lab-only replacement and the offline proof."""

import copy
import json
from pathlib import Path
import sys
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
from rehearse import rejected_input
from rejections import digest, proof


class Intervention(unittest.TestCase):
    def setUp(self):
        self.ident = "gf-" + "a" * 20
        self.demo = "DEMO-05"
        self.run = {
            "id": self.ident,
            "mode": "rehearsal",
            "input": {"matrix": True},
            "project": {"id": self.demo},
            "stage": "manual",
            "round": 2,
            "retry": None,
            "review": {"verdict": "reject"},
            "release": None,
            "deployment": None,
        }
        self.state = {"in_flight": {"step": ["primary", self.demo], "seen": []}, "primary": {}}
        self.task = {"run": self.run, "pending": 0, "board_id": "tsk_a"}
        self.report = {
            "acceptance_run_id": "ac-00000000-0000-0000-0000-000000000012",
            "project_id": self.demo,
            "command": "run-project",
            "mode": "rehearsal",
            "ok": False,
            "failure_stage": "wait_for_completion",
            "projects": [
                {
                    "stage": "manual",
                    "run": self.ident,
                    "final_sha": "c" * 40,
                    "fixtures_sha256": "frozen",
                }
            ],
        }
        self.tests = []
        self.reviews = []
        self.events = []
        for i, letter in enumerate("abc"):
            sha = letter * 40
            self.tests.append(
                json.dumps(
                    dict(round=i, sha=sha, spec_digest="spec", cases_digest="frozen", passed=False)
                ).encode()
            )
            self.reviews.append(
                json.dumps(
                    dict(
                        sha=sha,
                        spec_digest="spec",
                        verdict="reject",
                        report_digest=digest(self.tests[i]),
                    )
                ).encode()
            )
            for stage in ("execute", "review"):
                status = "manual_intervention" if i == 2 and stage == "review" else "failed"
                self.events.append(
                    dict(
                        task_id=self.ident,
                        run_id=self.ident,
                        project_id=self.demo,
                        signature={"fixture": True},
                        schema_version="gitfab.task.v1",
                        round=i,
                        phase=stage,
                        commit_sha=sha,
                        status=status,
                        spec_ref="spec",
                    )
                )

    def selected(self, other=()):
        return rejected_input(self.state, self.task, self.ident, [self.run, *other], [self.report])

    def check(self):
        return proof(self.events, self.selected(), self.tests, self.reviews, self.report)

    def test_manual_outcome_is_verifiable(self):
        before = copy.deepcopy(self.task)
        result = self.check()
        self.assertEqual((result["outcome"], result["automatic_reworks"]), ("manual_intervention", 2))
        self.assertEqual(self.task, before)

    def test_replacement_must_be_unambiguous(self):
        with self.assertRaisesRegex(RuntimeError, "ambiguous"):
            self.selected([dict(self.run, id="gf-" + "b" * 20)])
        self.state["in_flight"]["step"][0] = "rollback"
        with self.assertRaisesRegex(RuntimeError, "wrong replacement"):
            self.selected()

    def test_no_replacement_of_live_pending_retryable_or_published_work(self):
        for key, value in [
            ("mode", "live"),
            ("stage", "complete"),
            ("retry", "review"),
            ("release", {"tag": "v1"}),
            ("deployment", {}),
            ("round", 1),
        ]:
            with self.subTest(key=key):
                old = self.run[key]
                self.run[key] = value
                with self.assertRaises(RuntimeError):
                    self.selected()
                self.run[key] = old
        self.task["pending"] = 1
        with self.assertRaises(RuntimeError):
            self.selected()

    def test_unreported_or_successful_attempt_is_ineligible(self):
        self.report["ok"] = True
        with self.assertRaisesRegex(RuntimeError, "original failure"):
            self.selected()

    def test_receipt_or_missing_verdict_invalidates_the_failure(self):
        self.events.append({"schema_version": "gitfab.release.v1"})
        with self.assertRaisesRegex(RuntimeError, "unexpected release"):
            self.check()
        self.events = self.events[:-2]
        with self.assertRaisesRegex(RuntimeError, "sequence"):
            self.check()

    def test_substituted_report_fails_even_with_same_commit(self):
        self.tests[0] += b"\n"
        with self.assertRaisesRegex(RuntimeError, "does not belong"):
            self.check()
