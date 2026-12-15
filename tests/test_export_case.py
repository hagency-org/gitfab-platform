"""Single-project gate checks. No model, network requests or external publishing."""

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
from export_case import check_identity, request, same_baseline


class CaseExport(unittest.TestCase):
    def setUp(self):
        self.base = dict(
            project_id="DEMO-01",
            repo="org/demo",
            backend="gitcode",
            prd_sha256="prd",
            fixtures_sha256="tests",
            baseline_sha="base",
        )
        self.row = dict(
            self.base,
            run="gf-" + "1" * 20,
            activation="new_room_request",
            stage="complete",
            final_sha="final",
            active_sha="final",
        )
        self.report = dict(
            schema="gitfab.acceptance.v1",
            acceptance_run_id="ac-00000000-0000-0000-0000-000000000025",
            mode="live",
            command="run-project",
            ok=True,
            project_id="DEMO-01",
            projects=[self.row],
            started_at="2026-12-14T01:00:01.000+00:00",
            environment=dict(native_x86_64_linux=True),
        )
        self.preflight = dict(
            mode="live",
            command="preflight",
            ok=True,
            output_scope="read_only",
            projects=[self.base],
            ended_at="2026-12-14T01:00:00.000+00:00",
        )

    def test_fresh_native_request_and_older_preflight(self):
        self.assertEqual(request(self.report, True), self.row)
        self.assertTrue(same_baseline(self.preflight, self.report, self.row))

    def test_live_gate_refuses_retrospective_and_test_identity(self):
        self.row["activation"] = "existing_request"
        self.assertEqual(request(self.report, False), self.row)
        with self.assertRaisesRegex(RuntimeError, "new live request"):
            request(self.report, True)
        self.row["activation"] = "loopback_fixture"
        with self.assertRaisesRegex(RuntimeError, "origin"):
            request(self.report, False)
        self.report["mode"] = "rehearsal"
        with self.assertRaisesRegex(RuntimeError, "new live request"):
            request(self.report, True)

    def test_live_room_label_does_not_hide_test_accounts(self):
        actor = "@owner:example.org"
        real = {"input": {"sender": actor}, "spec": {"approved_by": actor}}
        check_identity(real, True)
        for part, prop in (("input", "sender"), ("spec", "approved_by")):
            trial = {**real, part: {prop: "@gitfab_lab_owner:localhost:8114"}}
            check_identity(trial, False)
            with self.assertRaisesRegex(RuntimeError, "lab identity"):
                check_identity(trial, True)

    def test_native_and_final_commit_required(self):
        self.report["environment"]["native_x86_64_linux"] = False
        with self.assertRaisesRegex(RuntimeError, "native Linux"):
            request(self.report, True)
        self.row["active_sha"] = "other"
        with self.assertRaisesRegex(RuntimeError, "inconsistent"):
            request(self.report, False)

    def test_reject_late_or_mismatched_preflight(self):
        self.assertFalse(
            same_baseline(
                dict(self.preflight, ended_at="2026-12-14T02:00:00.000+00:00"), self.report, self.row
            )
        )
        for field in self.base:
            self.assertFalse(same_baseline(self.preflight, self.report, {**self.row, field: "wrong"}))
