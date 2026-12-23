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


class Observation(production_case.Checkout):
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


if __name__ == "__main__":
    unittest.main()
