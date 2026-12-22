"""Remote tag visibility is measured, not inferred from a receipt date."""

import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))

import job

SHA = "a" * 40
REF = "refs/tags/v1.0.0"
MATCH = f"{SHA}\t{REF}\n".encode()


class TagProbe(unittest.TestCase):
    def test_read_before_and_after_the_same_tag(self):
        for initial in [b"", MATCH]:
            with patch.object(job, "git", side_effect=[initial, MATCH]) as remote:
                written = []
                result = job.observe_tag(
                    "v1.0.0",
                    SHA,
                    lambda written=written: written.append("publish") or "url",
                )
            self.assertEqual(written, ["publish"])
            self.assertEqual(remote.call_count, 2)
            for call in remote.call_args_list:
                self.assertEqual(call.args, ("ls-remote", "origin", REF))
            self.assertEqual(
                result,
                (
                    "url",
                    {
                        "schema": "gitfab.tag-probe.v1",
                        "tag": "v1.0.0",
                        "sha": SHA,
                        "before": "matching" if initial else "absent",
                        "after": "matching",
                    },
                ),
            )

    def test_local_repository_first_release_replay_and_conflict(self):
        with tempfile.TemporaryDirectory() as home:
            folder = Path(home)
            isolated = {
                "HOME": home,
                "PATH": os.environ["PATH"],
                "GIT_CONFIG_NOSYSTEM": "1",
                "GIT_ALLOW_PROTOCOL": "file",
                "GIT_TERMINAL_PROMPT": "0",
            }
            with patch.multiple(
                job, WORK=folder, LOG=folder / "log", ENV=isolated, create=True
            ):
                job.git("init", "--bare", "--initial-branch=main", "upstream.git")
                project = folder / "project"
                job.git("init", "--initial-branch=main", project)
                job.WORK = project
                job.git("remote", "add", "origin", str(folder / "upstream.git"))
                job.git("commit", "--allow-empty", "-m", "first")
                head = job.git("rev-parse", "HEAD").decode().strip()

                def publish():
                    job.git("push", "origin", f"{head}:{REF}")
                    return "url"

                for previous in ["absent", "matching"]:
                    url, evidence = job.observe_tag("v1.0.0", head, publish)
                    self.assertEqual(
                        (url, evidence["before"], evidence["after"]),
                        ("url", previous, "matching"),
                    )
                job.git("commit", "--allow-empty", "-m", "second")
                other = job.git("rev-parse", "HEAD").decode().strip()
                with self.assertRaisesRegex(ValueError, "existing tag"):
                    job.observe_tag(
                        "v1.0.0", other, lambda: self.fail("must not publish")
                    )
                self.assertEqual(
                    job.git("ls-remote", "origin", REF), f"{head}\t{REF}\n".encode()
                )

    def test_failure_or_unrelated_ref_is_never_a_sample(self):
        invalid = [
            MATCH.replace(b"a" * 40, b"b" * 40),
            MATCH * 2,
            MATCH.replace(b"v1.0.0", b"v2.0.0"),
            b"\n",
            RuntimeError("offline"),
        ]
        for first, last in [(v, MATCH) for v in invalid] + [
            (b"", v) for v in [*invalid, b""]
        ]:
            written = []
            with (
                patch.object(job, "git", side_effect=[first, last]),
                self.assertRaises((RuntimeError, ValueError)),
            ):
                job.observe_tag(
                    "v1.0.0",
                    SHA,
                    lambda written=written: written.append("publish") or "url",
                )
            self.assertEqual(len(written), 0 if first else 1)


if __name__ == "__main__":
    unittest.main()
