"""Exercise the service examples with stub transports, without Docker or external accounts."""

import json
import sys
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import service_examples as demo

IMG = "sha256:" + "a" * 64
CID = "8" * 64


def task(n, text=None):
    name = f"DEMO-{n:02d}"
    return {
        "project": name,
        "port": 18000 + n,
        "tag": "v1.1",
        "sha": "a" * 40,
        "tests": demo.fixture_digest(demo.REPO / "acceptance/fixtures" / name),
        "image": IMG,
        "text": text,
    }


class ServiceExamples(unittest.TestCase):
    def test_input_and_fixture_guard(self):
        for d in [
            dict(task(4), project="../demo"),
            dict(task(4), tests="old"),
            dict(task(3), port=73),
            dict(task(2), image="repo:latest"),
            task(5, "path"),
            task(3, "中" * 2900),
        ]:
            with (
                self.subTest(project=d["project"]),
                patch.object(demo, "req") as request,
                patch.object(demo, "docker") as docker,
            ):
                with self.assertRaises(ValueError):
                    demo.example(d)
                docker.assert_not_called()
                request.assert_not_called()

    def test_health_version_and_expected_failures(self):
        d = task(1)
        with patch.object(
            demo,
            "req",
            side_effect=[
                {"status": "ok"},
                {"version": d["tag"], "git_sha": d["sha"]},
                {"error": "not_found"},
                {"error": "method_not_allowed"},
            ],
        ) as req:
            self.assertEqual(demo.example(d)["health"], {"status": "ok"})
            self.assertEqual(
                [c.args[1] for c in req.call_args_list],
                ["/health", "/version", "/not-defined", "/version"],
            )
            self.assertEqual(
                [c.kwargs.get("code", 200) for c in req.call_args_list],
                [200, 200, 404, 405],
            )

    def test_task_copy_cleanup_on_failure(self):
        def docker(*args, **_):
            if args[0] == "run":
                self.assertIn("--pull=never", args)
                self.assertIn("--read-only", args)
                self.assertIn("127.0.0.1::8080", args)
                self.assertEqual(args[-1], IMG)
                return SimpleNamespace(stdout=CID.encode())
            if args[0] == "port":
                return SimpleNamespace(stdout=b"127.0.0.1:34567")
            return SimpleNamespace(returncode=1)

        with (
            patch.object(demo, "docker", side_effect=docker) as run,
            patch.object(demo, "req", return_value={}) as req,
        ):
            with self.assertRaises(ValueError):
                demo.example(task(2, "样例标题"))
            req.assert_called_once_with(34567, "/version")
            run.assert_any_call("rm", "-f", CID, check=False)
            run.assert_any_call("container", "inspect", CID, check=False)

    def test_markdown_supplied_as_data(self):
        text = "## 说明\n[案例]()\n<&>"
        with patch.object(demo, "req", return_value={"findings": []}) as req:
            result = demo.example(task(3, text))
            req.assert_called_once_with(
                18003,
                "/check",
                "POST",
                text.encode(),
                200,
                "text/markdown; charset=utf-8",
            )
            self.assertEqual(result["input"], text)

    def test_notes_only_mount_selected_file(self):
        fixture = demo.REPO / "acceptance/fixtures/DEMO-04"
        mounts = []

        def cli(*args, **_):
            self.assertIn("--network=none", args)
            self.assertIn("--pull=never", args)
            spec = args[args.index("--mount") + 1]
            self.assertTrue(spec.endswith(",target=/samples,readonly"))
            temp = Path(spec.split("source=")[1].split(",")[0])
            mounts.append(temp)
            self.assertEqual(list(temp.iterdir()), [temp / "input.json"])
            self.assertEqual(
                (temp / "input.json").read_bytes(),
                (fixture / "input.json").read_bytes(),
            )
            self.assertEqual((temp / "input.json").stat().st_mode & 0o777, 0o644)
            file = "expected.digest" if "--digest" in args else "expected.md"
            return SimpleNamespace(returncode=0, stdout=(fixture / file).read_bytes())

        with patch.object(demo, "docker", side_effect=cli):
            result = demo.example(task(4))
            self.assertEqual((result["raw"], result["unique"]), (10, 9))
            self.assertFalse(any(m.exists() for m in mounts))

    def test_ledger_expects_rejections(self):
        folder = demo.REPO / "acceptance/fixtures/DEMO-05"
        fails = demo.read(folder / "failures.expected.json")

        def cli(*args, code=0):
            filename = Path(args[-1]).name
            if filename in fails:
                self.assertEqual(code, 1)
                return json.dumps(dict(fails[filename], ok=False)).encode()
            self.assertEqual(code, 0)
            return (folder / filename.replace(".jsonl", ".expected.json")).read_bytes()

        with patch.object(demo, "cli", side_effect=cli):
            data = demo.example(task(5))
            self.assertEqual(data["valid"]["total"], data["duplicate"]["total"])
        with (
            patch.object(demo, "cli", return_value=b'{"ok":true}'),
            self.assertRaises(ValueError),
        ):
            demo.example(task(5))
