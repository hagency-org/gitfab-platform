"""Exercise the same baseline checks used by preflight and the worker, without network access."""

import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
from scaffold import files_for, inspect_tree, pending_prd
from scaffold import test_fixture_layer as fixture_layer
from setup import sha

ROOT = Path(__file__).resolve().parents[1]


class Scaffold(unittest.TestCase):
    def git(self, *args, path=None):
        return subprocess.check_output(
            [
                "git",
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@localhost",
                "-c",
                "commit.gpgSign=false",
                "-c",
                "core.hooksPath=/dev/null",
                *args,
            ],
            env=dict(os.environ, GIT_TERMINAL_PROMPT="0"),
            cwd=path or self.source,
            stderr=subprocess.PIPE,
            text=True,
        ).strip()

    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="gitfab test-")
        self.addCleanup(tmp.cleanup)
        self.source = Path(tmp.name) / "original"
        self.dest = Path(tmp.name) / "no checkout"
        self.source.mkdir()
        self.git("init", "-q", "-b", "main")
        (self.source / "README.md").write_text("readme\n")
        self.project = {"id": "DEMO-01", "prd_digest": sha(b"frozen\n")}
        self.commit()

    def commit(self):
        self.git("add", "--all")
        self.git("commit", "-q", "-m", "fix baseline")
        self.project["baseline"] = self.git("rev-parse", "HEAD")

    def test_resume_only_unmodified_untracked_prd_at_baseline(self):
        def ready():
            status = self.git("status", "--porcelain=v1", "-z", "--untracked-files=all")
            return pending_prd(self.source, self.project, self.git("rev-parse", "HEAD"), status.encode())

        file = self.source / "PRD.md"
        file.write_bytes(b"frozen\n")
        self.assertTrue(ready())
        self.assertFalse(pending_prd(self.source, self.project, "0" * 40, b"?? PRD.md\0"))
        file.write_bytes(b"changed")
        self.assertFalse(ready())
        file.write_bytes(b"frozen\n")
        other = self.source / "other"
        other.write_bytes(b"unexpected")
        self.assertFalse(ready())
        other.unlink()
        self.git("add", "PRD.md")
        self.assertFalse(ready())
        self.git("reset", "HEAD", "--", "PRD.md")
        file.rename(self.dest)
        file.symlink_to(self.dest)
        self.assertFalse(ready())

    def test_no_checkout_then_task_branch(self):
        self.git(
            "clone",
            "--no-checkout",
            "--no-tags",
            "--single-branch",
            "--branch",
            "main",
            str(self.source),
            str(self.dest),
        )
        readme = self.dest / "README.md"
        self.assertFalse(readme.exists())
        info = inspect_tree(self.dest, self.project)
        self.assertTrue(info["readme_only"])
        self.assertFalse(readme.exists())
        self.git("switch", "-c", "gitfab/test", self.project["baseline"], path=self.dest)
        self.assertEqual(self.git("status", "--porcelain", path=self.dest), "")
        self.assertEqual(readme.read_text(), "readme\n")

    def test_baseline_drift_and_prd_conflict(self):
        (self.source / "PRD.md").write_text("frozen\n")
        self.commit()
        self.assertEqual(inspect_tree(self.source, self.project)["prd"], "matches")
        old = self.project.copy()
        (self.source / "PRD.md").write_text("replaced\n")
        self.commit()
        with self.assertRaisesRegex(RuntimeError, "baseline changed"):
            inspect_tree(self.source, old)
        with self.assertRaisesRegex(RuntimeError, "tracked PRD"):
            inspect_tree(self.source, self.project)

    def test_dockerfile_mismatch_and_symlinks(self):
        file = self.source / "Dockerfile"
        file.write_bytes(files_for("DEMO-01")["Dockerfile"])
        self.commit()
        self.assertEqual(inspect_tree(self.source, self.project)["scaffold"], "compatible")
        file.write_text("unexpected input")
        self.commit()
        with self.assertRaisesRegex(RuntimeError, "conflict"):
            inspect_tree(self.source, self.project)
        file.unlink()
        file.symlink_to("README.md")
        self.commit()
        with self.assertRaisesRegex(RuntimeError, "file type"):
            inspect_tree(self.source, self.project)

    def test_linux_worker_includes_only_pinned_ledger_fixtures(self):
        ledger = ROOT / "demos/DEMO-05"
        frozen = ROOT / "acceptance/fixtures/DEMO-05"
        self.assertEqual(fixture_layer(self.source, frozen, "DEMO-01"), "")
        self.assertEqual(
            fixture_layer(ledger, frozen, "DEMO-05"), "COPY tests/fixtures/ ./tests/fixtures/"
        )
        shutil.copytree(ledger / "tests", self.source / "tests")
        with self.assertRaisesRegex(RuntimeError, "unexpected"):
            fixture_layer(self.source, frozen, "DEMO-01")
        invalid = self.source / "tests/fixtures/valid.jsonl"
        invalid.write_text("changed")
        with self.assertRaisesRegex(RuntimeError, "differs"):
            fixture_layer(self.source, frozen, "DEMO-05")
        invalid.unlink()
        with self.assertRaisesRegex(RuntimeError, "unexpected"):
            fixture_layer(self.source, frozen, "DEMO-05")

    def test_no_unexpected_build_script(self):
        (self.source / "build.rs").write_text("fn main(){}")
        self.commit()
        with self.assertRaisesRegex(RuntimeError, "build input"):
            inspect_tree(self.source, self.project)


if __name__ == "__main__":
    unittest.main()
