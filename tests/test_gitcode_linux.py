"""The Linux gate reads only a GitCode PR. No forge credentials or runner needed."""

import json
import sys
import unittest
from copy import deepcopy
from datetime import datetime
from pathlib import Path
from unittest.mock import Mock, call

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
from delivery_checks import receipt_digest
from gitcode_linux import snapshot, verify_progress


class GitCodeLinux(unittest.TestCase):
    def setUp(self):
        self.project = {
            "id": "DEMO-01",
            "repo": "team/demo",
            "backend": "gitcode",
            "branch": "release",
            "production": {"schema": "gitfab.project.gitcode-linux.v1"},
        }
        self.receipt = {
            "schema": "gitfab.project-ci.v1",
            "verified": True,
            "exit_code": 0,
            "project": "DEMO-01",
            "repo": "team/demo",
            "sha": "a" * 40,
            "tree": "b" * 40,
            "platform": "linux/amd64",
            "agent_spec": "2.0.0",
        }
        self.pull = {
            "number": 1,
            "state": "open",
            "merged_at": "",
            "head": {
                "ref": "gitfab/topic",
                "sha": self.receipt["sha"],
                "repo": {"full_name": "team/demo"},
            },
            "base": {"ref": "release", "repo": {"full_name": "team/demo"}},
            "assignees": [],
            "assignees_number": 0,
            "testers": [],
            "approval_reviewers": [],
            "mergeable": True,
            "can_merge_check": True,
            "mergeable_state": {"state": True, "check_tasks_num": 0},
            "title": "private PR metadata",
        }

    def read(self, pull=None, merged=False, **kwargs):
        row = pull if pull is not None else self.pull
        fetch = Mock(side_effect=[row, deepcopy(row)])
        args = dict(project=self.project, number=1, branch="gitfab/topic",
                    commit=self.receipt["sha"], receipt=self.receipt)
        result = snapshot(**{**args, **kwargs}, merged=merged, fetch=fetch)
        self.assertEqual(fetch.call_args_list, [call("gitcode", "team/demo", "/pulls/1")] * 2)
        return result

    def merged(self, **kwargs):
        return dict(self.pull, state="merged", merged_at="2026-10-10T01:02:03Z",
                    mergeable=False, can_merge_check=False,
                    mergeable_state={"state": False, "check_tasks_num": 0,
                                     "mr_state_passed": False, "status_without_user_auth": False},
                    **kwargs)

    def test_no_platform_review_or_pipeline_claim(self):
        data = self.read()
        datetime.fromisoformat(data.pop("last_read"))
        self.assertEqual(data, {
            "id": "DEMO-01", "platform": "gitcode", "slug": "team/demo", "pr": 1,
            "target": "release", "url": "https://gitcode.com/team/demo/merge_requests/1",
            "head": "gitfab/topic", "head_confirmed": True, "sha": "a" * 40,
            "state": "open", "merged": False, "same_sha": True, "ci": [],
            "pipeline_status": None, "platform_review": "none",
            "gitcode_check": {
                "schema": "gitfab.gitcode-linux.v1", "repo": "team/demo", "number": 1,
                "base": "release", "head": "gitfab/topic", "head_sha": "a" * 40,
                "tree": "b" * 40, "receipt_digest": receipt_digest(self.receipt),
                "phase": "open", "review": "none",
            },
        })

    def test_baseline_observes_open_or_merged_only(self):
        project = dict(self.project, branch="main")
        for row in (self.pull, self.merged()):
            pull = dict(row, base=dict(row["base"], ref="main"))
            data = self.read(pull, merged=None, project=project)
            self.assertEqual(data["gitcode_check"]["phase"], row["state"])
            self.assertEqual(data["gitcode_check"]["base"], "main")
            self.assertIs(data["merged"], row["state"] == "merged")
        self.assertEqual(self.read(dict(self.pull, merged_at=None))["state"], "open")
        for row, expected in (
            (dict(self.pull, merged_at=0), False), (dict(self.pull, merged_at=False), False),
            (self.pull, True), (self.merged(), False), (dict(self.pull, state="closed"), None),
            (dict(self.pull, merged_at="2026-10-10T01:02:03Z"), None),
            (dict(self.pull, merged=True), False), (dict(self.merged(), merged_at=None), True),
            (dict(self.merged(), merged_at=True), True),
            (dict(self.merged(), merged_at="bad"), True),
        ):
            with self.subTest(row=row), self.assertRaises(ValueError):
                self.read(row, merged=expected)

    def test_bad_inputs_do_not_read_the_forge(self):
        args = dict(project=self.project, number=1, branch="gitfab/topic",
                    commit=self.receipt["sha"], receipt=self.receipt, merged=False)
        fetch = Mock(side_effect=AssertionError("unexpected read"))
        changes = [
            {"number": True}, {"number": 0}, {"branch": "release"}, {"branch": ""},
            {"commit": "a"}, {"merged": 0}, {"project": {}}, {"receipt": None},
            {"branch": "refs/../other"}, {"branch": "bad branch"}, {"branch": "gitfab//task"},
        ]
        for patch in ({"backend": "github"}, {"production": {}},
                      {"production": {"schema": "gitfab.project.v1"}}, {"repo": "wrong/repo"}):
            changes.append({"project": dict(self.project, **patch)})
        for patch in (
            {"verified": 1}, {"exit_code": False}, {"exit_code": 1}, {"tree": None},
            {"tree": "b" * 39}, {"sha": "c" * 40}, {"repo": "other/team"},
            {"project": "DEMO-03"}, {"platform": "linux/arm64"}, {"agent_spec": "1.0.0"},
        ):
            changes.append({"receipt": dict(self.receipt, **patch)})
        for patch in changes:
            with self.subTest(change=patch), self.assertRaises(ValueError):
                snapshot(**{**args, **patch}, fetch=fetch)

    def test_invalid_pull_or_missing_evidence(self):
        for change in (
            {"number": True}, {"number": 2}, {"state": "unknown"}, {"head": None},
            {"head": dict(self.pull["head"], sha="c" * 40)},
            {"head": dict(self.pull["head"], ref="another")},
            {"base": dict(self.pull["base"], ref="another")},
            {"assignees": [{"accept": 1}], "assignees_number": 1},
            {"assignees": [{}], "assignees_number": 1},
            {"assignees_number": False}, {"check_tasks_num": -1}, {"testers": {}},
            {"approval_reviewers": None},
        ):
            with self.subTest(change=change), self.assertRaises(ValueError):
                self.read(dict(self.pull, **change))
        for end in ("head", "base"):
            row = deepcopy(self.pull)
            row[end]["repo"]["full_name"] = "fork/demo"
            with self.subTest(end=end), self.assertRaises(ValueError):
                self.read(row)
        for key in ("assignees", "assignees_number", "testers", "approval_reviewers", "merged_at"):
            with self.subTest(key=key), self.assertRaises(ValueError):
                self.read({k: v for k, v in self.pull.items() if k != key})

    def test_entire_pull_must_be_stable_even_if_fetch_reuses_a_dict(self):
        for change in ({"mergeable": 1}, {"title": "changed"}, {"state": "closed"},
                       {"assignees": [{"accept": False}]}, {"number": 2}):
            row = deepcopy(self.pull)

            def fetch(*args):
                if fetch.seen:
                    row.update(change)
                fetch.seen = True
                return row

            fetch.seen = False
            with self.subTest(change=change), self.assertRaises(ValueError):
                snapshot(self.project, 1, "gitfab/topic", self.receipt["sha"],
                         self.receipt, merged=False, fetch=fetch)

    def test_all_assignees_must_accept_without_explicit_rejection(self):
        for extra, expected in (
            ({"accept": True}, "approved"), ({"accept": False}, "pending"),
            ({"accept": False, "rejected": True}, "changes_requested"),
            ({"accept": True, "reject": True}, "changes_requested"),
            ({"accept": True, "state": "changes_requested"}, "changes_requested"),
        ):
            users = [{"login": "private-name", "accept": True}, extra]
            data = self.read(dict(self.pull, assignees=users, assignees_number=2))
            self.assertEqual(data["platform_review"], expected)
            self.assertNotIn("private-name", json.dumps(data))
            self.assertEqual("gitcode_check" in data, expected == "approved")

    def test_task_count_must_be_present_and_unambiguous(self):
        expected = self.read()["gitcode_check"]
        for gates in (self.pull["mergeable_state"], {"state": True}):
            data = self.read(dict(self.pull, mergeable_state=gates, check_tasks_num=0))
            self.assertEqual(data["gitcode_check"], expected)
        for patch in (
            {"mergeable_state": {"state": True}},
            {"mergeable_state": {"state": True, "check_tasks_num": False}},
            {"check_tasks_num": False},
            {"check_tasks_num": 1},
            {"check_tasks_num": 0, "mergeable_state": {"state": True, "check_tasks_num": 1}},
        ):
            with self.subTest(patch=patch), self.assertRaises(ValueError):
                self.read(dict(self.pull, **patch))

    def test_open_requires_reported_merge_conditions_even_when_force_merge_is_allowed(self):
        gates = dict(self.pull["mergeable_state"], can_force_merge=True)
        for flag in (
            "status_without_user_auth", "conflict_passed", "branch_missing_passed",
            "non_ff_passed", "mr_state_passed", "merged_by_user_passed",
            "work_in_progress_passed", "resolve_discussion_passed", "ci_state_passed",
            "merge_by_self_passed", "approval_reviewers_required_passed",
            "approval_approvers_required_passed", "approval_testers_required_passed",
            "all_depend_merge_request_merged_passed",
        ):
            with self.subTest(flag=flag):
                row = dict(self.pull, mergeable_state={**gates, flag: False})
                self.assertNotIn("gitcode_check", self.read(row))

    def test_formal_approval_and_testers_cannot_supersede_outstanding_checks(self):
        for row, merged in ((self.pull, False), (self.merged(), True)):
            accepted = dict(row, approval_reviewers=[{"accept": True}], testers=[{"accept": True}])
            result = self.read(accepted, merged)
            self.assertEqual(result["gitcode_check"]["review"], "approved")
            for key in ("approval_reviewers", "testers"):
                for item in ({"accept": True, "rejected": True}, {"accept": False}, {}):
                    with self.subTest(merged=merged, key=key, item=item):
                        data = self.read({**accepted, key: [item]}, merged)
                        self.assertNotIn("gitcode_check", data)
            for flag in (
                "conflict_passed", "resolve_discussion_passed", "ci_state_passed",
                "approval_reviewers_required_passed", "approval_approvers_required_passed",
                "approval_testers_required_passed",
            ):
                with self.subTest(merged=merged, flag=flag):
                    gates = {**accepted["mergeable_state"], flag: False}
                    data = self.read(dict(accepted, mergeable_state=gates), merged)
                    self.assertNotIn("gitcode_check", data)

    def test_merge_conditions_cannot_be_waived(self):
        for change in (
            {"mergeable": False}, {"can_merge_check": 1},
            {"mergeable_state": {"state": False, "check_tasks_num": 0}},
            {"mergeable_state": None, "check_tasks_num": 0}, {"mergeable": None},
        ):
            data = self.read(dict(self.pull, **change))
            self.assertNotIn("gitcode_check", data)
            self.assertEqual(data["platform_review"], "none")
        for change in (
            {"approval_reviewers": [{"accept": False}]}, {"approval_reviewers": [{}]},
            {"testers": [{"accept": False}]}, {"assignees_number": 1},
            {"mergeable_state": {"state": True, "check_tasks_num": 1}},
            {"pipeline_status": "pending"}, {"pipeline_status": "failed"},
            {"draft": True}, {"has_conflicts": True}, {"review_status": "rejected"},
            {"test_status": "failed"}, {"testers": [{"accept": True, "passed": False}]},
            {"assignees": [{"accept": True, "status": "pending"}], "assignees_number": 1},
            {"mergeable_state": {"state": True, "conflict_passed": False, "check_tasks_num": 0}},
        ):
            for row, merged in ((self.pull, False), (self.merged(), True)):
                with self.subTest(change=change, merged=merged):
                    self.assertNotIn("gitcode_check", self.read(dict(row, **change), merged))

    def test_progress_binds_all_fields_allows_new_approval_only(self):
        before = self.read()["gitcode_check"]
        after = self.read(self.merged(), merged=True)["gitcode_check"]
        verify_progress(before, after)
        accepted = {"assignees": [{"accept": True}], "assignees_number": 1}
        reviewed = self.read(dict(self.pull, **accepted))["gitcode_check"]
        published = self.read(self.merged(**accepted), merged=True)["gitcode_check"]
        verify_progress(before, published)
        verify_progress(reviewed, published)
        another = dict(self.receipt, log_digest="sha256:" + "c" * 64)
        replaced = self.read(self.merged(), merged=True, receipt=another)["gitcode_check"]
        for first, last in ((before, replaced), (reviewed, after), (before, before), (after, after),
                            (None, after), (before, None), ({}, {})):
            with self.assertRaises(ValueError):
                verify_progress(first, last)
        for key, value in (
            ("repo", "team/another"), ("number", 2), ("number", True), ("base", "main"),
            ("head", "gitfab/next"), ("head_sha", "c" * 40), ("tree", "d" * 40),
            ("receipt_digest", "sha256:" + "e" * 64), ("schema", "gitfab.gitcode-check.v1"),
            ("review", "pending"), ("unexpected", True),
        ):
            with self.subTest(key=key, phase="open"), self.assertRaises(ValueError):
                verify_progress(dict(before, **{key: value}), after)
            with self.subTest(key=key, phase="merged"), self.assertRaises(ValueError):
                verify_progress(before, dict(after, **{key: value}))
        for key in before:
            with self.subTest(missing=key), self.assertRaises(ValueError):
                verify_progress({k: v for k, v in before.items() if k != key}, after)


if __name__ == "__main__":
    unittest.main()
