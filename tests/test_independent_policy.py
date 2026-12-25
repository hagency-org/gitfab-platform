"""Production worker transitions with a local forge double. No live writes or credentials."""
import copy
import json
import unittest
from contextlib import contextmanager
from unittest.mock import patch

from test_publication import COMMIT, build, job, worker
from test_production import Checkout


class LinuxPin(Checkout):
    def test_protected_inputs_are_identical_and_backend_cannot_be_swapped(self):
        p = dict(self.project, backend="gitcode")
        files = job.production.snapshot(self.root, self.sha)
        old = job.production.verify(files, p)
        pin = job.production.capture(files, p["id"], p["prd_digest"], gitcode_linux=True)
        self.assertEqual({**old, "schema": "gitfab.project.gitcode-linux.v1"}, pin)
        p["production"] = pin
        self.assertEqual(job.production.verify(files, p), pin)
        with self.assertRaises(ValueError):
            job.production.verify(files, dict(p, backend="github"))
        with self.assertRaises(ValueError):
            job.production.verify({**files, "ci/verify.sh": b"exit 0\n# changed"}, p)


@contextmanager
def project(number=1):
    with worker(number, backend="gitcode") as w:
        repo = "example/project"
        url = f"https://gitcode.com/{repo}/merge_requests/3"
        job.PROJECT.update(repo=repo, production={"schema": "gitfab.project.gitcode-linux.v1"})
        ci = job.runner_link.test_project.return_value["project_ci"]
        ci.update(
            schema="gitfab.project-ci.v1", project=job.DEMO, repo=repo, sha=COMMIT,
            tree=COMMIT, exit_code=0, platform="linux/amd64", agent_spec="2.0.0",
        )
        job.checked_merge.return_value["tree"] = COMMIT
        forge = job.forge
        w.pr = dict(
            number=3, state="open", merged_at="", mergeable=True, can_merge_check=True,
            assignees=[], testers=[], approval_reviewers=[], assignees_number=0,
            mergeable_state={"state": True, "check_tasks_num": 0},
            head={"sha": COMMIT, "ref": job.BRANCH, "repo": {"full_name": repo}},
            base={"ref": "main", "repo": {"full_name": repo}},
        )
        w.reads = []

        def local(op, *args, **opts):
            if op == "checks":
                raise AssertionError("unexpected provider CI request")
            if op == "branch" and args[0] == job.BRANCH:
                return {"sha": COMMIT}
            result = forge(op, *args, **opts)
            if op == "pull":
                result["url"] = url
            if op == "review":
                result["review"] = "none"
            return result

        def read(backend, slug, tail):
            if (backend, slug, tail) != ("gitcode", repo, "/pulls/3"):
                raise AssertionError("unexpected external call")
            w.reads.append(w.pr["state"])
            return copy.deepcopy(w.pr)

        def agent(role, info, temp):
            if role != "reviewer" or info["binding"]["checks"] != "none":
                raise AssertionError("wrong reviewer or misleading provider status")
            return dict(
                info["binding"], verdict="approve", reason="checked",
                agent={"role": "reviewer"}, gitcode_check={"untrusted": True},
            )

        with patch.object(job, "forge", side_effect=local), patch.object(
            job.check_observation, "read", side_effect=read
        ):
            build(w)
            with patch.object(job, "adapter", side_effect=agent) as model:
                w.reviewer = model
                yield w
            job.gitcode_confirm.assert_not_called()
            job.delivery_checks.publish.assert_not_called()


class Independent(unittest.TestCase):
    def test_two_fresh_reads_at_each_boundary_without_any_native_workflow(self):
        for project_id in (1, 3):
            with self.subTest(project=project_id), project(project_id) as w:
                self.assertEqual(w.run["build"]["checks"], "none")
                w.run["review"] = job.review()
                w.reviewer.assert_called_once()
                before = w.run["review"]["gitcode_check"]
                self.assertEqual(before["phase"], "open")
                self.assertEqual(before["schema"], "gitfab.gitcode-linux.v1")
                self.assertNotIn("untrusted", before)
                w.pr.update(state="merged", merged_at="2026-11-01T00:00:00Z", mergeable=False)
                job.release()
                self.assertEqual(w.reads, ["open", "open", "merged", "merged"])
                link = json.loads((w.root / "integration.json").read_text())
                self.assertEqual(link["checks"], "none")
                self.assertEqual(link["review"], "none")
                self.assertEqual(link["gitcode_check"], dict(before, phase="merged"))
                self.assertIn("release", w.calls)

    def test_unauthorized_or_pending_cannot_get_a_review(self):
        for change in (
            {"mergeable": False},
            {"assignees": [{"accept": False}], "assignees_number": 1},
            {"testers": [{"accept": False}]},
        ):
            with self.subTest(change=change), project() as w:
                w.pr.update(change)
                result = job.review()
                self.assertEqual(result["verdict"], "blocked")
                self.assertEqual(result["checks"], "none")
                self.assertNotIn("gitcode_check", result)
                w.reviewer.assert_not_called()
                self.assertNotIn("release", w.calls)

    def test_moved_pr_changed_receipt_or_wrong_tree_stops_before_release(self):
        for invalid in ("unmerged", "head", "tree", "receipt", "pending", "policy"):
            with self.subTest(invalid=invalid), project() as w:
                w.run["review"] = job.review()
                if invalid != "unmerged":
                    w.pr.update(state="merged", merged_at="2026-11-01T00:00:00Z")
                if invalid == "head":
                    w.pr["head"]["sha"] = "0" * 40
                elif invalid == "tree":
                    job.checked_merge.return_value["tree"] = "1" * 40
                elif invalid == "receipt":
                    w.run["review"]["gitcode_check"]["receipt_digest"] = "sha256:" + "1" * 64
                    job.write(w.root / "review-0.json", w.run["review"])
                elif invalid == "pending":
                    w.pr.update(assignees=[{"accept": False}], assignees_number=1)
                elif invalid == "policy":
                    w.run["review"]["checks"] = "success"
                    job.write(w.root / "review-0.json", w.run["review"])
                with self.assertRaises(ValueError):
                    job.release()
                self.assertNotIn("release", w.calls)
                self.assertFalse((w.root / "integration.json").exists())


if __name__ == "__main__":
    unittest.main()
