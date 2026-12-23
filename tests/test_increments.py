"""Independent acceptance probes must detect a missing behavior, not unrelated breakage."""

import copy
import json
import sys
import unittest
from pathlib import Path
from unittest.mock import patch

from test_agent_spec import archive
from test_production import IMAGE, SPEC, Checkout

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import agent_spec_release as replay
import delivery_checks
import increment_gate
from setup import fixture_digest, sha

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

    def replay_inputs(self):
        """Production has a project PRD and an independently frozen fixture directory."""
        fixtures = self.root / "acceptance/fixtures/DEMO-01"
        fixtures.mkdir(parents=True)
        (fixtures / "PRD-DEMO-01-v1.md").write_bytes(b"# PRD-DEMO-01 v1\npublic copy\n")
        (fixtures / "cases.json").write_bytes(b"[]")
        self.project["tests_digest"] = fixture_digest(fixtures)
        files = production.snapshot(self.root, self.sha)
        target = self.root / "work/DEMO-01"
        target.mkdir(parents=True)
        for key in ("Cargo.toml", "Cargo.lock"):
            (target / key).write_bytes(files[key])
        return fixtures, target, files

    def test_distinct_fixture_prd_and_protected_prd_replay(self):
        fixtures, target, files = self.replay_inputs()
        _, row = self.bundle_and_row(files)
        self.assertNotEqual(replay.fixture_hash(fixtures, files["PRD.md"]), row["tests_digest"])
        with patch.object(replay, "REPO", self.root):
            replay.Release(self.root, row).materialize(target)
        self.assertEqual((target / "src/main.rs").read_bytes(), files["src/main.rs"])
        self.assertFalse((target / "ci").exists())

    def test_custom_prd_must_not_mask_changed_fixtures(self):
        fixtures, target, files = self.replay_inputs()
        _, row = self.bundle_and_row(files)
        combined = replay.fixture_hash(fixtures, files["PRD.md"])
        with patch.object(replay, "REPO", self.root):
            for field, value in (
                ("tests_digest", combined),
                ("prd_digest", sha(b"foreign")),
            ):
                with self.subTest(field=field), self.assertRaises(ValueError):
                    replay.Release(self.root, {**row, field: value}).materialize(target)
            for name in ("PRD-DEMO-01-v1.md", "cases.json"):
                file = fixtures / name
                saved = file.read_bytes()
                file.write_bytes(saved + b"changed")
                for summary in (row, {**row, "tests_digest": fixture_digest(fixtures)}):
                    with (
                        self.subTest(name=name, summary=summary["tests_digest"]),
                        self.assertRaises(ValueError),
                    ):
                        replay.Release(self.root, summary).materialize(target)
                file.write_bytes(saved)
        self.assertFalse((target / "src").exists())

    def test_legacy_archive_uses_its_original_prd(self):
        fixtures, target, files = self.replay_inputs()
        source = {key: files[key] for key in ("Cargo.toml", "Cargo.lock", "src/main.rs", "PRD.md")}
        _, row = self.bundle_and_row(source, legacy=True)
        with patch.object(replay, "REPO", self.root):
            with self.assertRaises(ValueError):
                replay.Release(self.root, row).materialize(target)
            row["tests_digest"] = replay.fixture_hash(fixtures, files["PRD.md"])
            replay.Release(self.root, row).materialize(target)
        self.assertEqual((target / "src/main.rs").read_bytes(), source["src/main.rs"])

    def bundle_and_row(self, files, *, legacy=False):
        ci = self.receipt()
        report = json.dumps({"project_ci": ci}).encode()
        row = {
            "project": self.project["id"],
            "run": "gf-" + "5" * 20,
            "sha": self.sha,
            "spec": SPEC,
            "approver": "@owner:t",
            "approval_event": "$one",
            "prd_digest": self.project["prd_digest"],
            "tests_digest": self.project["tests_digest"],
            "version": "v1.0.0",
            "stage": "complete",
            "tests": 1,
            "blackbox": 1,
        }
        full = {
            "run": {
                "id": row["run"],
                "project": {} if legacy else self.project,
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
        payload = archive([("source/" + name, body) for name, body in files.items()])
        bundle = archive(
            [
                ("task.json", json.dumps(full).encode()),
                ("tests-0.json", report),
                ("release.tar.gz", payload),
            ]
        )
        row["bundle_digest"] = sha(bundle)
        (self.root / (row["run"] + ".tar.gz")).write_bytes(bundle)
        return bundle, row

    def test_archive_identity_and_approval_event_must_match(self):
        _, _, files = self.replay_inputs()
        bundle, row = self.bundle_and_row(files)
        ci = self.receipt()
        self.assertEqual(replay.approved_context(bundle, row), (self.project, ci))
        for name in (
            "bundle_digest",
            "run",
            "sha",
            "spec",
            "approver",
            "approval_event",
        ):
            with self.assertRaises(ValueError):
                replay.approved_context(bundle, {**row, name: "changed"})


if __name__ == "__main__":
    unittest.main()
