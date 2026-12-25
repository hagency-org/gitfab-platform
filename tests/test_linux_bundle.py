"""Inspect the real tar stream without running a compiler or a container."""

import shutil
import subprocess
import tarfile
import tempfile
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]


class LinuxBundle(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.work = Path(tmp.name)
        for folder in ("scripts", "bin", "crates", "src", "ui", "tests", "acceptance/increments", "acceptance/lib"):
            (self.work / folder).mkdir(parents=True)
        self.inputs = {
            "acceptance/worksheet.json", "acceptance/increments/http.inc",
            "tests/workshop.rs", "tests/ledger-reimport.cjs",
            "acceptance/lib/blackbox.py", "acceptance/lib/container_check.py",
        }
        self.inputs.update(
            f"acceptance/increments/DEMO-{project:02}.{ext}"
            for project in range(1, 6)
            for ext in ("inc", "md")
        )
        files = {"scripts/build_linux.sh", "Cargo.toml", "Cargo.lock"}
        for path in self.inputs | files:
            shutil.copyfile(REPO / path, self.work / path)
        for other in ("acceptance/notes.json", "acceptance/increments/private.md", "acceptance/lib/private.py", "tests/private.json"):
            (self.work / other).write_text("unrelated local data")
        for command, body in (
            ("cargo", 'test "$1" = vendor && mkdir -p var/vendor-linux'),
            ("docker", 'test "$1" = run && cat > builder-input.tar'),
        ):
            script = self.work / "bin" / command
            script.write_text(f"#!/bin/sh\nset -eu\n{body}\n")
            script.chmod(0o700)
        self.archive = self.work / "builder-input.tar"

    def invoke(self):
        return subprocess.run(
            ["sh", "scripts/build_linux.sh"],
            cwd=self.work,
            env={"PATH": f"{self.work}/bin:/usr/bin:/bin"},
            capture_output=True,
            timeout=15,
        )

    def test_exact_compiled_inputs(self):
        result = self.invoke()
        self.assertEqual(result.returncode, 0, result.stderr)
        with tarfile.open(self.archive) as archive:
            files = [m for m in archive if m.name.startswith(("acceptance/", "tests/"))]
            self.assertCountEqual([m.name for m in files], self.inputs)
            for member in files:
                self.assertTrue(member.isfile(), member.name)
                self.assertEqual(archive.extractfile(member).read(), (REPO / member.name).read_bytes())

    def test_missing_or_redirected_input_never_starts_builder(self):
        for path in sorted(self.inputs):
            file = self.work / path
            for link in (False, True):
                with self.subTest(path=path, symlink=link):
                    file.unlink()
                    if link:
                        file.symlink_to(REPO / path)
                    result = self.invoke()
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn(path.encode(), result.stderr)
                    self.assertFalse(self.archive.exists())
                if file.is_symlink():
                    file.unlink()
                shutil.copyfile(REPO / path, file)

    def test_input_directories_must_be_local(self):
        for name in ("acceptance", "acceptance/increments", "acceptance/lib", "tests"):
            with self.subTest(name=name):
                folder = self.work / name
                original = folder.rename(self.work / "moved")
                folder.symlink_to(original, target_is_directory=True)
                result = self.invoke()
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(name.encode(), result.stderr)
                self.assertFalse(self.archive.exists())
                folder.unlink()
                original.rename(folder)


if __name__ == "__main__":
    unittest.main()
