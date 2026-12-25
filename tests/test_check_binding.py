"""Exact commit status evidence without reading user credentials or contacting any forge."""

import json
import unittest
from unittest.mock import call, patch

import test_production as production_case
from setup import sha
from test_publication import COMMIT, build, job, worker

checks = job.delivery_checks


class Receipt(production_case.Checkout):
    def setUp(self):
        super().setUp()
        self.ci = self.receipt()
        self.repo = self.project["repo"]
        self.pull = {
            "number": 3,
            "state": "open",
            "merged": False,
            "head": {
                "sha": self.sha,
                "ref": "gitfab/test",
                "repo": {"full_name": self.repo},
            },
            "base": {"ref": "main", "repo": {"full_name": self.repo}},
        }
        self.entries = []
        self.calls = []
        checks.publish(
            self.root,
            self.project,
            3,
            self.sha,
            production_case.SPEC,
            production_case.IMAGE,
            self.ci,
            call=self.api,
        )
        self.calls.clear()

    def api(self, repo, path, data=None):
        self.assertEqual(repo, self.repo)
        self.calls.append(path)
        if path == "/pulls/3":
            self.assertIsNone(data)
            return self.pull
        if data is not None:
            self.assertEqual(path, "/statuses/" + self.sha)
            self.entries.insert(0, dict(data, id=77))
            return self.entries[0]
        self.assertEqual(path, f"/commits/{self.sha}/statuses?per_page=100")
        return self.entries

    def confirm(self, *, merged=False):
        return checks.confirm(
            self.project,
            3,
            "gitfab/test",
            self.sha,
            self.ci,
            merged=merged,
            call=self.api,
        )

    def test_signed_projection_has_no_actor_or_private_report(self):
        self.entries[0].update(creator={"login": "internal"}, target_url="private")
        self.entries.insert(0, {"context": "other/check", "state": "success"})
        digest = sha(
            json.dumps(self.ci, sort_keys=True, separators=(",", ":")).encode()
        )
        expected = {
            "schema": "gitfab.github-check.v1",
            "repo": self.repo,
            "number": 3,
            "sha": self.sha,
            "state": "success",
            "context": "gitfab/linux-project",
            "status_id": 77,
            "receipt_digest": digest,
        }
        self.assertEqual(self.confirm(), expected)
        self.pull.update(merged=True, state="closed")
        self.assertEqual(self.confirm(merged=True), expected)
        self.assertFalse(any(s.startswith("/statuses/") for s in self.calls))

    def test_moved_head_or_changed_repository(self):
        for pointer, value in (
            (("number",), 7),
            (("state",), "closed"),
            (("merged",), True),
            (("head", "ref"), "gitfab/other"),
            (("head", "sha"), "c" * 40),
            (("base", "ref"), "dev"),
            (("head", "repo", "full_name"), "another/team"),
            (("base", "repo", "full_name"), "another/team"),
        ):
            row = self.pull
            for segment in pointer[:-1]:
                row = row[segment]
            with (
                self.subTest(pointer=pointer),
                patch.dict(row, {pointer[-1]: value}),
                self.assertRaises(ValueError),
            ):
                self.confirm()
        with self.assertRaises(ValueError):
            self.confirm(merged=True)
        self.pull.update(state="closed", merged=False)
        with self.assertRaises(ValueError):
            self.confirm(merged=True)

    def test_same_sha_with_newer_conflicting_receipt_fails_closed(self):
        good = self.entries[0]
        for change in (
            {"state": "pending"},
            {"state": "failure"},
            {"id": True},
            {"id": -2},
            {"context": checks.CONTEXT.upper(), "state": "failure"},
            {"description": "old receipt"},
        ):
            self.entries = [dict(good, **change), good]
            with self.subTest(change=change), self.assertRaises(ValueError):
                self.confirm()
        self.entries = [good]
        with (
            patch.dict(self.ci, {"log_digest": sha(b"changed")}),
            self.assertRaises(ValueError),
        ):
            self.confirm()
        for records in ([], [{"context": "something", "state": "success"}], [{}], {}):
            self.entries = records
            with self.assertRaises(ValueError):
                self.confirm()
        self.assertFalse(any(s.startswith("/statuses/") for s in self.calls))


class Lifecycle(unittest.TestCase):
    def test_changed_target_returns_supervisor_feedback_before_review(self):
        with worker(2, backend="github") as w:
            build(w)
            record = {"head": COMMIT, "target": "c" * 40, "conflicts": ["src/main.rs"]}
            with (patch.object(checks, "confirm") as ci,
                  patch.object(job, "target_plan", return_value=record) as plan,
                  patch.object(job, "adapter", side_effect=AssertionError("premature reviewer"))):
                item = job.review()
            self.assertEqual(item["verdict"], "reject")
            self.assertEqual(item["integration"], record)
            self.assertNotIn("agent", item)
            self.assertEqual(ci.call_count, 1)
            plan.assert_called_once_with(COMMIT)

    def test_each_read_precedes_its_side_effect(self):
        with worker(2, backend="github") as w:
            change = build(w)
            record = {"schema": "gitfab.github-check.v1", "status_id": 77}
            with patch.object(checks, "confirm", return_value=record) as verify:
                with patch.object(
                    job, "adapter", side_effect=AssertionError("review requested")
                ):
                    verify.side_effect = ValueError("changed")
                    with self.assertRaisesRegex(ValueError, "changed"):
                        job.review()
                self.assertEqual(verify.call_count, 1)
                args = (job.PROJECT, 3, job.BRANCH, COMMIT)
                self.assertEqual(verify.call_args.args[:4], args)
                self.assertEqual(verify.call_args.kwargs, {"merged": False})
                self.assertEqual(
                    verify.call_args.args[4],
                    json.loads((w.root / "tests-0.json").read_text())["project_ci"],
                )
                self.assertEqual(change["checks"], "success")
                with self.assertRaisesRegex(ValueError, "changed"):
                    job.release()
                self.assertEqual(
                    verify.call_args,
                    call(*args, verify.call_args_list[0].args[4], merged=True),
                )
                self.assertNotIn("release", w.calls)
                self.assertFalse((w.root / "integration.json").exists())

    def test_a_success_writes_the_exact_proof(self):
        with worker(2, backend="github") as w:
            build(w)
            record = {"schema": "gitfab.github-check.v1", "status_id": 78}
            with patch.object(checks, "confirm", return_value=record) as verify:
                job.release()
                verify.assert_called_once()
            self.assertEqual(
                json.loads((w.root / "integration.json").read_text())["github_check"],
                record,
            )

    def test_gitcode_missing_pipeline_is_never_replaced(self):
        with worker(1, backend="gitcode") as w:
            build(w)
            with (
                patch.object(
                    checks,
                    "confirm",
                    side_effect=AssertionError("not a GitHub project"),
                ),
                patch.object(job.time, "sleep"),
                patch.object(
                    job,
                    "forge",
                    return_value={
                        "headSha": COMMIT,
                        "number": 3,
                        "checks": "none",
                        "review": "approved",
                    },
                ),
            ):
                self.assertEqual(job.review()["verdict"], "blocked")
                with self.assertRaises(ValueError):
                    job.release()
                self.assertNotIn("release", w.calls)


class ObservationCase(production_case.Checkout):
    def setUp(self):
        super().setUp()
        import check_observation

        self.inspect = check_observation.observe
        self.project["baseline"] = self.sha
        self.ci = production_case.project_ci.execute(
            self.root,
            self.sha,
            self.project,
            production_case.IMAGE,
            runner=self.fake_runner,
        )[0]
        self.slug = self.project["repo"]
        self.head = "gitfab/test"
        self.pull = {
            "number": 3,
            "state": "open",
            "merged": False,
            "merged_at": None,
            "head": {
                "sha": self.sha,
                "ref": self.head,
                "repo": {"full_name": self.slug},
            },
            "base": {"ref": "main", "repo": {"full_name": self.slug}},
        }
        self.runs = {"total_count": 0, "workflow_runs": []}
        self.calls = []
        self.listing = dict(self.pull, pipeline_status="")
        self.statuses = []
        self.move = False

    def fetch(self, backend, repo, path):
        self.assertEqual((backend, repo), (self.project["backend"], self.slug))
        self.calls.append(path)
        if path == "/pulls/3":
            if self.move and self.calls.count(path) > 1:
                return dict(self.pull, head=dict(self.pull["head"], sha="9" * 40))
            return self.pull
        if path.startswith("/actions/runs?"):
            if backend == "github":
                self.assertIn("head_sha=" + self.sha, path)
            else:
                self.assertIn("pull_request_id=3", path)
            return self.runs
        if path.startswith("/pulls?"):
            return [self.listing]
        self.assertEqual(path, f"/commits/{self.sha}/statuses?per_page=100")
        return self.statuses

    def collect(self, backend):
        self.project["backend"] = backend
        return self.inspect(
            self.root,
            self.project,
            3,
            self.head,
            self.ci,
            production_case.IMAGE,
            fetch=self.fetch,
        )


class Observation(ObservationCase):
    def test_no_native_result_and_other_heads_stay_separate(self):
        report = self.collect("gitcode")
        self.assertEqual(report["ci"], [])
        self.assertNotIn("github_check", report)
        self.assertGreaterEqual(self.calls.count("/pulls/3"), 2)
        self.runs.update(
            total_count=2,
            workflow_runs=[
                {"head_sha": "d" * 40, "status": "COMPLETED"},
                {
                    "head_sha": self.sha,
                    "status": "RUNNING",
                    "actor": "private",
                    "title": "internal",
                },
            ],
        )
        self.assertEqual(
            self.collect("gitcode")["ci"], [{"head_sha": self.sha, "status": "RUNNING"}]
        )
        self.listing["head"] = dict(self.pull["head"], sha="d" * 40)
        with self.assertRaises(ValueError):
            self.collect("gitcode")

    def test_incomplete_response_or_drift_never_becomes_a_snapshot(self):
        for backend in ("github", "gitcode"):
            self.runs.update(total_count=300)
            with self.assertRaises(ValueError):
                self.collect(backend)
            self.runs.update(total_count=0)
            self.move = True
            self.calls.clear()
            with self.assertRaises(ValueError):
                self.collect(backend)
            self.move = False
            self.calls.clear()
            with (
                patch.dict(self.ci, {"source_digest": sha(b"stale")}),
                self.assertRaises(ValueError),
            ):
                self.collect(backend)
            self.assertFalse(self.calls)

    def test_remote_check_is_bound_to_the_local_observation(self):
        self.statuses = [dict(checks._status(self.ci, "success")[1], id=74)]
        current = self.collect("github")
        self.assertEqual(current["github_check"]["status_id"], 74)
        self.statuses[0]["description"] = "different report"
        self.assertNotIn("github_check", self.collect("github"))
        self.assertEqual(
            self.collect("github")["external"], [[checks.CONTEXT, "success"]]
        )


def delivery_run(commit, **overrides):
    return dict(
        {
            "file_path": ".gitcode/workflows/delivery.yml",
            "workflow_id": "run-workflow-13",
            "workflow_run_id": "job-8",
            "run_number": 8,
            "event": "MR",
            "status": "COMPLETED",
            "head_sha": commit,
            "head_branch": "gitfab/test",
        },
        **overrides,
    )


class GitCodeDiagnosis(ObservationCase):
    def setUp(self):
        super().setUp()
        self.project["backend"] = "gitcode"
        self.good = delivery_run(self.sha)
        self.workflow = {
            "file_path": self.good["file_path"],
            "workflow_id": self.good["workflow_id"],
            "name": "private workflow name",
        }
        self.workflow_list = {"total_count": 1, "workflows": [self.workflow]}
        self.listing["pipeline_status"] = "passed"
        self.set_runs(self.good)

    def set_runs(self, *rows):
        self.runs.update(total_count=len(rows), workflow_runs=list(rows))

    def fetch(self, backend, repo, path):
        if path == "/actions/workflows?per_page=100":
            self.assertEqual((backend, repo), ("gitcode", self.slug))
            self.calls.append(path)
            return self.workflow_list
        return super().fetch(backend, repo, path)

    def diagnose(self):
        return self.inspect(
            self.root,
            self.project,
            3,
            self.head,
            self.ci,
            production_case.IMAGE,
            fetch=self.fetch,
            diagnose_gitcode=True,
        )

    def test_missing_workflow_or_mismatched_path_cannot_approve(self):
        self.set_runs()
        self.listing["pipeline_status"] = None
        self.assertEqual(self.diagnose()["reason"], "no_pr_runs")
        self.workflow.update(file_path=".atomgit/workflows/delivery.yml")
        self.assertEqual(self.diagnose()["reason"], "alternate_path")
        self.workflow.update(file_path=".gitcode/workflows/other.yml")
        self.assertEqual(self.diagnose()["reason"], "delivery_not_listed")
        self.workflow_list.update(total_count=0, workflows=[])
        result = self.diagnose()
        self.assertEqual(result["reason"], "no_workflows")
        self.assertEqual(result["workflows"], 0)
        self.assertEqual(result["pr_runs"], 0)
        self.assertIsNone(result["pipeline_status"])
        self.assertNotIn("gitcode_check", result)

    def test_trigger_head_and_latest_status(self):
        for update, reason in (
            ({"head_sha": "f" * 40}, "different_commit"),
            ({"event": "Manual"}, "different_trigger"),
            ({"file_path": ".atomgit/workflows/delivery.yml"}, "alternate_path"),
            ({"head_branch": "wrong"}, "different_trigger"),
            ({"run_number": True}, "ambiguous_runs"),
            ({"status": "RUNNING"}, "running"),
            ({"status": "FAILED"}, "not_completed"),
            ({"status": "CANCELED"}, "not_completed"),
        ):
            with self.subTest(update=update):
                self.set_runs(dict(self.good, **update))
                self.assertEqual(self.diagnose()["reason"], reason)
        self.set_runs(self.good, self.good)
        self.assertEqual(self.diagnose()["reason"], "ambiguous_runs")
        self.set_runs(
            dict(self.good, status="FAILED", run_number=12, workflow_run_id="new"),
            self.good,
        )
        self.assertEqual(self.diagnose()["reason"], "not_completed")
        self.set_runs(self.good)
        self.listing.update(pipeline_status="checking")
        self.assertEqual(self.diagnose()["reason"], "aggregate_pending")
        self.listing.update(pipeline_status="failed")
        self.assertEqual(self.diagnose()["reason"], "aggregate_failed")
        self.listing.update(pipeline_status="PrivateLabel")
        result = self.diagnose()
        self.assertEqual(result["reason"], "aggregate_pending")
        self.assertEqual(result["pipeline_status"], "unknown")

    def test_observation_is_separate_and_does_not_reveal_raw_responses(self):
        self.set_runs(dict(self.good, actor="private actor", title="private title"))
        before = self.collect("gitcode")
        self.assertIn("gitcode_check", before)
        self.assertFalse(any("workflows?" in x for x in self.calls))
        self.calls.clear()
        result = self.diagnose()
        self.assertEqual(result["reason"], "matched")
        self.assertEqual(result["schema"], "gitfab.gitcode-diagnosis.v1")
        self.assertEqual(result["sha"], self.sha)
        self.assertEqual(self.calls[0], self.calls[-1])
        self.assertEqual(self.calls.count("/pulls/3"), 2)
        self.assertEqual(self.calls.count("/actions/workflows?per_page=100"), 1)
        for word in ("private", "gitcode_check", "receipt_digest", "workflow_run_id", "actor"):
            self.assertNotIn(word, json.dumps(result))
        again = self.collect("gitcode")
        self.assertEqual(before["gitcode_check"], again["gitcode_check"])
        self.assertNotIn("reason", again)

    def test_bad_inputs_or_moving_pr_stop_the_diagnosis(self):
        for count in (True, 2, 101):
            with patch.dict(self.workflow_list, {"total_count": count}), self.assertRaises(ValueError):
                self.diagnose()
        with patch.dict(self.runs, {"total_count": 2}), self.assertRaises(ValueError):
            self.diagnose()
        self.calls.clear()
        with patch.dict(self.ci, {"verified": False}), self.assertRaises(ValueError):
            self.diagnose()
        with patch.dict(self.project, {"backend": "github"}), self.assertRaises(ValueError):
            self.diagnose()
        self.assertEqual(self.calls, [])
        self.move = True
        with self.assertRaises(ValueError):
            self.diagnose()
        self.assertIn("/actions/workflows?per_page=100", self.calls)


class GitCodeObservation(ObservationCase):
    def setUp(self):
        super().setUp()
        self.listing["pipeline_status"] = "passed"
        self.good = delivery_run(self.sha)
        self.set_runs(self.good)

    def set_runs(self, *rows):
        self.runs.update(total_count=len(rows), workflow_runs=list(rows))

    def test_only_the_delivery_run_and_receipt_are_projected(self):
        self.set_runs(
            dict(self.good, actor="private", title="confidential"),
            dict(self.good, run_number=7, workflow_run_id="job-7", status="FAILED"),
            dict(self.good, run_number=12, workflow_run_id="job-12", head_sha="1" * 40),
        )
        result = self.collect("gitcode")
        self.assertNotIn("private", json.dumps(result))
        self.assertNotIn("confidential", json.dumps(result))
        proof = result["gitcode_check"]
        self.assertEqual(
            proof,
            {
                "schema": "gitfab.gitcode-check.v1",
                "repo": self.slug,
                "number": 3,
                "base": "main",
                "receipt_digest": checks._status(self.ci, "success")[0],
                "pipeline_status": "passed",
                "run": self.good,
            },
        )
        self.assertIn("/actions/runs?pull_request_id=3&per_page=100", self.calls)
        self.assertEqual(self.calls.count("/pulls/3"), 2)

    def test_no_green_from_incomplete_unrelated_or_ambiguous_ci(self):
        for change in (
            {"event": "Push"},
            {"event": "Manual"},
            {"file_path": ".gitcode/workflows/lint.yml"},
            {"head_branch": "another"},
            {"head_sha": "1" * 40},
            {"workflow_id": ""},
            {"workflow_run_id": "bad/key"},
            {"run_number": True},
            {"run_number": -1},
            {"status": "SUSPEND"},
            {"status": "IGNORED"},
            {"status": "PAUSED"},
            {"status": "CANCELED"},
            {"status": "RUNNING"},
            {"status": "FAILED"},
        ):
            with self.subTest(change=change):
                self.set_runs(dict(self.good, **change))
                self.assertNotIn("gitcode_check", self.collect("gitcode"))
        for change in (
            {"run_number": 9, "status": "RUNNING"},
            {"run_number": 9, "status": "FAILED"},
            {"run_number": 8},
            {"run_number": 9, "workflow_id": "other-workflow"},
        ):
            self.set_runs(dict(self.good, workflow_run_id="job-9", **change), self.good)
            self.assertNotIn("gitcode_check", self.collect("gitcode"))
        self.set_runs(self.good)
        for value in ("", None, "checking", "failed", "error"):
            self.listing["pipeline_status"] = value
            self.assertNotIn("gitcode_check", self.collect("gitcode"))
        self.listing["pipeline_status"] = "success"
        self.assertEqual(
            self.collect("gitcode")["gitcode_check"]["pipeline_status"], "success"
        )

    def test_open_and_merged_are_not_interchangeable(self):
        from check_observation import gitcode_confirm

        self.project.update(backend="gitcode", branch="main", baseline="a" * 40)

        def read(merged):
            return gitcode_confirm(
                self.project,
                3,
                self.head,
                self.sha,
                self.ci,
                merged=merged,
                fetch=self.fetch,
            )

        self.assertEqual(read(False)["run"], self.good)
        with self.assertRaises(ValueError):
            read(True)
        self.pull.update(state="merged", merged_at="2026-10-10T01:02:03Z")
        self.assertEqual(read(True)["run"], self.good)
        with self.assertRaises(ValueError):
            read(False)
        self.set_runs()
        self.assertIsNone(read(True))
        self.set_runs(self.good)
        for changes in (
            {"sha": "b" * 40},
            {"project": "DEMO-05"},
            {"repo": "wrong/repo"},
            {"verified": False},
            {"exit_code": True},
        ):
            with (
                self.subTest(changes=changes),
                patch.dict(self.ci, changes),
                self.assertRaises(ValueError),
            ):
                read(True)
        for row, change in [
            (self.pull["base"], {"ref": "other"}),
            (self.pull["head"], {"ref": "other"}),
            (self.pull["head"]["repo"], {"full_name": "elsewhere/repo"}),
            (self.pull, {"number": True}),
        ]:
            with patch.dict(row, change), self.assertRaises(ValueError):
                read(True)


class GitCodeLifecycle(unittest.TestCase):
    def test_summary_alone_never_calls_a_reviewer_or_creates_a_release(self):
        with worker(1, backend="gitcode") as w:
            build(w)
            with (
                patch.object(
                    job, "gitcode_confirm", return_value=None, create=True
                ) as verify,
                patch.object(
                    job,
                    "adapter",
                    side_effect=AssertionError("unexpected reviewer request"),
                ),
            ):
                blocked = job.review()
                self.assertEqual(blocked["verdict"], "blocked")
                self.assertEqual(blocked["checks"], "pending")
                self.assertNotIn("agent", blocked)
                self.assertEqual(verify.call_args.kwargs, {"merged": False})
                self.assertEqual(
                    verify.call_args.args[:4], (job.PROJECT, 3, job.BRANCH, COMMIT)
                )
                self.assertNotIn("release", w.calls)

    def test_separate_observations_for_review_and_publication(self):
        with worker(3, backend="gitcode") as w:
            build(w)
            old = {
                "pipeline_status": "passed",
                "run": delivery_run(COMMIT, head_branch=job.BRANCH),
                "receipt_digest": sha(b"report"),
            }
            fresh = dict(
                old,
                run=dict(old["run"], run_number=9, workflow_run_id="job-9"),
                pipeline_status="success",
            )

            def agent(role, info, temp):
                self.assertEqual(role, "reviewer")
                self.assertNotIn("gitcode_check", info["binding"])
                return dict(
                    info["binding"],
                    verdict="approve",
                    reason="ok",
                    agent={"role": "reviewer"},
                )

            with (
                patch.object(
                    job, "gitcode_confirm", side_effect=[old, fresh], create=True
                ) as check,
                patch.object(job, "adapter", side_effect=agent),
            ):
                w.run["review"] = job.review()
                self.assertEqual(w.run["review"]["gitcode_check"], old)
                job.release()
                self.assertEqual(
                    [v.kwargs["merged"] for v in check.call_args_list], [False, True]
                )
                self.assertEqual(
                    check.call_args_list[0].args, check.call_args_list[1].args
                )
                self.assertEqual(
                    json.loads((w.root / "integration.json").read_text())[
                        "gitcode_check"
                    ],
                    fresh,
                )

    def test_disappeared_or_changed_evidence_stops_before_any_publication(self):
        old = {
            "run": delivery_run(COMMIT),
            "receipt_digest": sha(b"report"),
            "pipeline_status": "passed",
        }
        for new in (
            None,
            dict(old, run=dict(old["run"], workflow_id="new")),
            dict(old, run=dict(old["run"], run_number=4)),
            dict(old, run=dict(old["run"], workflow_run_id="duplicate")),
            dict(
                old,
                run=dict(
                    old["run"], run_number=9, workflow_run_id="job-9", head_sha="1" * 40
                ),
            ),
            dict(old, pipeline_status="failed"),
            dict(old, number=4),
            dict(old, receipt_digest=sha(b"other")),
        ):
            with self.subTest(new=new), worker(1, backend="gitcode") as w:
                build(w)
                w.run["review"].update(gitcode_check=old)
                job.write(w.root / "review-0.json", w.run["review"])
                with (
                    patch.object(job, "gitcode_confirm", return_value=new, create=True),
                    self.assertRaises(ValueError),
                ):
                    job.release()
                self.assertNotIn("release", w.calls)
                self.assertFalse((w.root / "integration.json").exists())


if __name__ == "__main__":
    unittest.main()
