"""Replay public, minimal API and git shapes. No network, credentials or git checkout required."""

import io
import json
import urllib.error
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import project_metrics as m

SOURCE = {"id": "alpha-github", "name": "Alpha", "host": "github", "repo": "org/project"}
CLOCK = 1781568000  # UTC
TIP = "e" * 40


def batch(rows):
    return b"\0".join((sha * 40 + " " + str(ts) + " " + mail).encode() for sha, ts, mail in rows)


class Read(m.Remote):
    def read(self, resource="", **args):
        if not resource:
            return {
                "full_name": "org/project",
                "default_branch": "main",
                "private": False,
                "stargazers_count": 0,
                "forks_count": 10,
                "open_issues_count": 5,
            }, ""
        if resource == "/commits":
            return [{"sha": TIP}], ""
        if resource == "/pulls":
            row = lambda n: {"number": n, "state": "open"}
            if self.host == "github":
                return (
                    [row(1)],
                    '<https://api.github.com/repositories/4/pulls?state=open&per_page=1&page=2>; rel="last"',
                )
            return [[row(1), row(3)], [row(1), row(2)], []][args["page"] - 1], ""
        raise AssertionError("unexpected API")


class Collect(unittest.TestCase):
    def test_credential_is_per_platform_and_header_only(self):
        tokens = {"GITHUB_TOKEN": "gh.sample", "ATOMGIT_TOKEN": "atom.sample", "GITEE_TOKEN": "ge.sample"}
        for host, origin, wanted in [
            ("github", "api.github.com", "Bearer gh.sample"),
            ("gitcode", "api.gitcode.com", "Bearer atom.sample"),
            ("gitee", "gitee.com", "token ge.sample"),
        ]:
            with self.subTest(host=host), patch.dict(m.os.environ, tokens, clear=True):
                remote = m.Remote({**SOURCE, "host": host})
                raw = io.BytesIO(b"[]")
                raw.status, raw.headers = 200, {}
                with patch.object(remote.opener, "open", return_value=raw) as send:
                    self.assertEqual(remote.read("/pulls", state="open", page=1), ([], ""))
                req = send.call_args.args[0]
                self.assertEqual((req.type, req.host, req.get_method()), ("https", origin, "GET"))
                self.assertEqual(req.get_header("Authorization"), wanted)
                self.assertNotIn("Authorization", req.headers)  # never copy to a redirected request
                self.assertEqual(m.urllib.parse.urlsplit(req.full_url).query, "state=open&page=1")
                for token in tokens.values():
                    self.assertNotIn(token, req.full_url)
                self.assertIsNone(m.NoRedirect().redirect_request(req, None, 302, "", {}, "https://other.invalid"))

    def test_gitee_anonymous_and_malformed_credential(self):
        with patch.dict(m.os.environ, {"GITHUB_TOKEN": "gh.sample", "ATOMGIT_TOKEN": "atom.sample"}, clear=True):
            remote = m.Remote({**SOURCE, "host": "gitee"})
            raw = io.BytesIO(b"{}")
            raw.status, raw.headers = 200, {}
            with patch.object(remote.opener, "open", return_value=raw) as send:
                remote.read()
            self.assertFalse(send.call_args.args[0].has_header("Authorization"))
            for bad in ("token untrimmed", "bad\nheader", "中文"):
                with patch.dict(m.os.environ, {"GITEE_TOKEN": bad}), patch.object(remote.opener, "open") as send:
                    with self.assertRaises(m.Invalid) as error:
                        remote.read()
                    send.assert_not_called()
                    self.assertNotIn(bad, str(error.exception))

    def test_gitee_rejection_does_not_replay_or_change_the_success_time(self):
        source = {**SOURCE, "host": "gitee"}
        cache = {"source": source, "metrics": {"success": CLOCK, "stars": 12}}
        with patch.dict(m.os.environ, {"GITEE_TOKEN": "ge.sample"}, clear=True):
            remote = m.Remote(source)
            for status, body, reason in [(403, b"rate limit exceeded", "rate"), (401, b"denied", "access")]:
                failure = urllib.error.HTTPError(remote.root, status, "error", {}, io.BytesIO(body + b" ge.sample"))
                with patch.object(remote.opener, "open", side_effect=failure) as send:
                    saved, row = m.sample(source, cache, Path(), CLOCK + 3700, client=lambda _: remote)
                self.assertEqual(send.call_count, 1)
                self.assertEqual((saved, row["reason"]), (cache, reason))
                self.assertEqual((row["metrics"]["success"], row["attempt"]), (CLOCK, CLOCK + 3700))
                self.assertNotIn("ge.sample", json.dumps([saved, row]))

    def test_git_fetch_does_not_inherit_api_tokens(self):
        env = {"PATH": "/usr/bin", "GITEE_TOKEN": "ge.sample", "GITHUB_TOKEN": "gh.sample", "ATOMGIT_TOKEN": "atom.sample"}
        with patch.dict(m.os.environ, env, clear=True), patch.object(m.subprocess, "run") as cmd:
            cmd.return_value.returncode = 0
            m.repository(Path("cache"), "rev-parse", "HEAD")
        self.assertTrue({"GITEE_TOKEN", "GITHUB_TOKEN", "ATOMGIT_TOKEN"}.isdisjoint(cmd.call_args.kwargs["env"]))
        for value in ("ge.sample", "gh.sample", "atom.sample"):
            self.assertNotIn(value, str(cmd.call_args))

    def test_per_forge_counts(self):
        for host in ("github", "gitcode", "gitee"):
            obj = Read({**SOURCE, "host": host}).measure()
            self.assertEqual(obj["issue_field"], 5)
            self.assertEqual(obj["stars"], 0)
            self.assertEqual((obj["issues"], obj["prs"]), (3, 2) if host == "github" else (5, 3))

    def test_fail_closed_on_untrusted_host_path_or_counter(self):
        for k, v in [
            ("host", "mirror"),
            ("repo", "t/p/extra"),
            ("repo", "a/.."),
            ("name", "<html>"),
            ("id", "../a"),
            ("repo", "evil@domain/a"),
            ("repo", "file:/a"),
        ]:
            with self.assertRaises(ValueError):
                m.validate([{**SOURCE, k: v}])
        for v in (-1, 0.2, False, "1", None):
            with self.assertRaises(ValueError):
                m.count(v)
        with self.assertRaises(ValueError):
            m.validate([SOURCE, SOURCE])
        self.assertIsNone(m.NoRedirect().redirect_request(None))

    def test_incomplete_or_private_rows(self):
        with (
            patch.object(Read, "read", return_value=({"private": True}, "")),
            self.assertRaises(ValueError),
        ):
            Read(SOURCE).measure()
        row = [{"number": 1, "state": "open"}]
        for host, link in (("gitee", ""), ("github", '<http://other.example/p>; rel="last"')):
            with patch.object(Read, "read", return_value=(row, link)), self.assertRaises(ValueError):
                Read({**SOURCE, "host": host}).pull_requests()


class Growth(unittest.TestCase):
    def test_utc_distinct_first_seen_and_no_pii(self):
        t = CLOCK
        rows = batch(
            [
                ("a", t - 95 * 86400, "Alice@dev.test"),
                ("b", t - 1, "alice@dev.test"),
                ("c", t, "bob@dev.test"),
                ("c", t, "bob@dev.test"),
            ]
        )
        result = m.accumulate({}, rows, t)
        self.assertNotIn("dev.test", json.dumps(result))
        series = m.window(result, t)
        self.assertEqual(len(series), 90)
        self.assertEqual([r["authors"] for r in series[-2:]], [1, 2])
        self.assertEqual([r["commits"] for r in series[-2:]], [1, 1])
        advance = m.accumulate(result, batch([("d", t - 3 * 86400, "Bob@dev.test")]), t)
        self.assertEqual(m.window(advance, t)[-2]["authors"], 2)
        self.assertEqual(m.window(advance, t)[-1]["new"], 0)
        with self.assertRaises(ValueError):
            m.accumulate({}, batch([("e", t + 6000, "mail")]), t)

    def test_rebuild_on_rewrite_or_branch_change(self):
        meta = {"sha": TIP, "branch": "main"}
        prior = {
            **m.accumulate({}, batch([("a", CLOCK, "x@dev.test")]), CLOCK),
            "cursor": "b" * 40,
            "branch": "main",
        }
        calls = []

        def git(root, *args, **kwargs):
            calls.append(args)
            data = b""
            if args[0] == "rev-parse":
                data = TIP.encode()
            elif args[0] == "log":
                data = batch([("e", CLOCK, "y@dev.test")])
            return subprocess.CompletedProcess(
                args, 1 if args[0] == "merge-base" and rewrite else 0, stdout=data
            )

        with tempfile.TemporaryDirectory() as name, patch.object(m, "repository", git):
            root = Path(name)
            for branch, rewrite, mode, expected in [
                ("main", False, "incremental", 2),
                ("main", True, "rebuilt", 1),
                ("other", False, "rebuilt", 1),
            ]:
                result = m.history(root, SOURCE, {**meta, "branch": branch}, prior, CLOCK)
                self.assertEqual(result["mode"], mode)
                self.assertEqual(len(result["authors"]), expected)
                self.assertEqual(".." in calls[-1][-2], mode == "incremental")
            self.assertIn("--filter=tree:0", next(row for row in calls if row[0] == "fetch"))
            with self.assertRaises(ValueError):
                m.history(root, SOURCE, {**meta, "sha": "c" * 40}, prior, CLOCK)


class Freshness(unittest.TestCase):
    def test_quota_replies_are_not_permission_errors(self):
        for code, headers, raw, expected in [
            (403, {}, b"403 Forbidden (Rate Limit Exceeded)", "rate"),
            (403, {"X-RateLimit-Remaining": "0"}, b"", "rate"),
            (403, {"Retry-After": "120"}, b"", "rate"),
            (403, {}, b"repository access denied", "access"),
            (401, {}, b"forbidden", "access"),
            (429, {}, b"", "rate"),
        ]:
            error = urllib.error.HTTPError("https://gitee.com", code, "failure", headers, io.BytesIO(raw))
            with patch.object(Read, "measure", side_effect=error):
                _, row = m.sample(SOURCE, {}, Path(), CLOCK, client=Read)
            self.assertEqual(row["reason"], expected)
            self.assertIsNone(row["metrics"])
            self.assertNotIn("forbidden", json.dumps(row))

    def test_outage_preserves_prior_sample_without_zeros(self):
        def load(*args):
            return {
                **m.accumulate({}, batch([("a", CLOCK, "a@example.org")]), CLOCK),
                "mode": "rebuilt",
            }

        cache, row = m.sample(SOURCE, {}, Path(), CLOCK, client=Read, load=load)
        self.assertIsNone(row["reason"])
        with patch.object(Read, "measure", side_effect=TimeoutError):
            _, next_row = m.sample(SOURCE, cache, Path(), CLOCK + 1000, client=Read)
            self.assertEqual(next_row["metrics"], row["metrics"])
            self.assertEqual(next_row["reason"], "transport")
            self.assertEqual(next_row["metrics"]["success"], CLOCK)
            _, no_data = m.sample(
                {**SOURCE, "repo": "org/other"}, cache, Path(), CLOCK + 1000, client=Read
            )
            self.assertIsNone(no_data["metrics"])
        cache, row = m.sample(SOURCE, cache, Path(), CLOCK + 50, client=Read, load=load)
        self.assertEqual(len(row["metrics"]["snapshots"]), 1)
        _, row = m.sample(SOURCE, cache, Path(), CLOCK + 86400, client=Read, load=load)
        self.assertEqual(len(row["metrics"]["snapshots"]), 2)
        self.assertNotIn("example.org", json.dumps(row))

    def test_idle_cursor_skips_git_fetch_and_rotates_the_window(self):
        from observatory import INTERVAL

        self.assertLessEqual(INTERVAL, 1800)
        with tempfile.TemporaryDirectory() as td, patch.object(m, "repository") as remote:
            root = Path(td)
            (root / "alpha-github.git").mkdir()
            (root / "alpha-github.git/HEAD").touch()
            cached = {
                **m.accumulate({}, batch([("a", CLOCK, "dev")]), CLOCK),
                "cursor": TIP,
                "branch": "main",
            }
            stats = m.history(root, SOURCE, {"sha": TIP, "branch": "main"}, cached, CLOCK + 86400)
            self.assertEqual(stats["mode"], "unchanged")
            self.assertEqual(m.window(stats, CLOCK + 86400)[-1]["commits"], 0)
            remote.assert_not_called()


if __name__ == "__main__":
    unittest.main()
