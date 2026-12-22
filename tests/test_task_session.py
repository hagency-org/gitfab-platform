"""Local DEMO-02 isolation, lifecycle and fixture checks. No Docker or network calls."""

import json
import subprocess
import sys
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import service_examples as examples
import task_session as sessions

IMAGE = "sha256:" + "a" * 64
CID = "d" * 64
SID = "a" * 32


def fixture(n, **extra):
    pid = f"DEMO-{n:02d}"
    folder = examples.REPO / "acceptance/fixtures" / pid
    return dict(
        project=pid,
        run="one",
        revision=4,
        port=18900 + n,
        image=IMAGE,
        tag="v1",
        sha="b" * 40,
        tests=examples.fixture_digest(folder),
        **extra,
    )


class Session(unittest.TestCase):
    def test_inputs_match_pinned_files(self):
        for n in [3, 4]:
            with self.subTest(n=n):
                d = fixture(n, sample="inputs")
                folder = examples.REPO / "acceptance/fixtures" / d["project"]
                data = examples.example(d)
                if n == 3:
                    for k in ("combined", "clean"):
                        self.assertEqual(
                            data[k].encode(), (folder / "samples" / f"{k}.md").read_bytes()
                        )
                else:
                    self.assertEqual(
                        data["entries"], json.loads((folder / "input.json").read_bytes())
                    )
                    self.assertEqual(
                        data["expected"], (folder / "expected.digest").read_text().strip()
                    )
                with self.assertRaises(ValueError):
                    examples.example(dict(d, tests="changed"))
        for invalid in (
            fixture(2, sample="inputs"),
            fixture(3, sample="inputs", text="input"),
            fixture(4, task={"op": "start"}),
            fixture(5, sample="file.json"),
        ):
            with self.assertRaises(ValueError):
                examples.example(invalid)

    def test_invalid_actions_never_use_transport(self):
        docker, req = Mock(), Mock()
        for action in (
            {"op": "start", "command": "extra"},
            {"op": "start", "session": SID},
            {"op": "get", "session": SID, "id": True},
            {"op": "list"},
            {"op": "list", "session": "bad"},
            {"op": "stop", "session": SID},
        ):
            with self.assertRaises(ValueError):
                sessions.run_session(fixture(2, task=action), docker, req)
        docker.assert_not_called()
        req.assert_not_called()

    def test_lookup_bound_to_deployment_and_session(self):
        docker = Mock(return_value=SimpleNamespace(stdout=b""))
        d = fixture(2, task={"op": "close", "session": SID})
        labels = set()
        for item in (
            d,
            dict(d, run="two"),
            dict(d, revision=5),
            dict(d, image="sha256:" + "e" * 64),
            dict(d, task={"op": "close", "session": "0" * 32}),
        ):
            self.assertEqual(sessions.run_session(item, docker, Mock()), {"closed": True})
            label = docker.call_args.args[-1]
            self.assertTrue(label.startswith("label=" + sessions.LABEL + "="))
            self.assertNotIn(SID, label)
            labels.add(label)
        self.assertEqual(len(labels), 5)

    def test_bound_and_cleanup_on_startup_failure(self):
        docker = Mock(
            return_value=SimpleNamespace(stdout=((CID + "\n") * sessions.MAX_SESSIONS).encode())
        )
        with self.assertRaises(ValueError):
            sessions.start(docker, IMAGE, "label")
        self.assertEqual(docker.call_count, 1)
        with (
            patch.object(sessions, "start", return_value=CID),
            patch.object(sessions, "close") as close,
        ):
            docker = Mock(side_effect=subprocess.TimeoutExpired("inspect", 5))
            with self.assertRaises(subprocess.TimeoutExpired):
                sessions.run_session(fixture(2, task={"op": "start"}), docker, Mock())
            close.assert_called_once_with(docker, CID)

    def test_close_waits_for_removal(self):
        docker = Mock(
            side_effect=[None, SimpleNamespace(returncode=0), SimpleNamespace(returncode=1)]
        )
        with patch.object(sessions.time, "sleep"):
            sessions.close(docker, CID)
        self.assertEqual(docker.call_count, 3)

    def test_refuse_different_service_or_overfull_list(self):
        docker = Mock(return_value=SimpleNamespace(stdout=b"127.0.0.1:21518\n"))
        req = Mock(return_value={"version": "unrelated"})
        with self.assertRaises(ValueError):
            sessions.connect(docker, req, CID, {"version": "v1"}, False)
        req.assert_called_once_with(21518, "/version")
        req = Mock(return_value=[{}] * sessions.MAX_TASKS)
        with self.assertRaises(ValueError):
            sessions.apply(req, 21518, {"op": "add"}, "one more")
        req.assert_called_once_with(21518, "/tasks")
