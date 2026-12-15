"""The signed observation must match every prior Git blob, including batched appends."""

import copy
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
from history import FILES, capture, verify_history


class Journal(unittest.TestCase):
    def git(self, *args):
        subprocess.run(
            [
                "git",
                "-c",
                "user.name=Journal sample",
                "-c",
                "user.email=test@localhost",
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "commit.gpgSign=false",
                *args,
            ],
            cwd=self.memory,
            capture_output=True,
            check=True,
            timeout=35,
        )

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        self.memory = root / "Git storage"
        self.evidence = root / "evidence"
        self.memory.mkdir()
        self.git("init", "-q")
        self.runid = "gf-" + "1" * 20
        back = "gf-" + "2" * 20
        case = "ac-" + "a" * 36
        self.base = self.evidence / case
        (self.base / "rollback").mkdir(parents=True)
        (self.evidence / "index.json").write_text(
            json.dumps([dict(acceptance_run_id=case, run=self.runid, rollback_run=back)])
        )
        self.paths = {self.runid: self.base, back: self.base / "rollback"}
        for key in self.paths:
            (self.memory / key).mkdir()
        self.append(1)
        self.append(2, 3)

    def append(self, *items):
        for ident, base in self.paths.items():
            for name in FILES:
                for item in items:
                    with (self.memory / ident / name).open("a") as f:
                        f.write(json.dumps(dict(v=item, task=ident, label=name)) + "\n")
                (base / name).write_bytes((self.memory / ident / name).read_bytes())
        self.git("add", "--all")
        self.git("commit", "-q", "-m", f"Record {items[-1]}")

    def test_prefixes_are_verified_offline(self):
        history = capture(self.memory, self.evidence)
        self.assertEqual(verify_history(history, self.evidence), 4)
        for prop, bad in [("bytes", 0), ("object", "0" * 40), ("sha256", "sha256:" + "0" * 64)]:
            with self.subTest(prop=prop):
                changed = copy.deepcopy(history)
                changed["runs"][self.runid][0]["context.jsonl"][prop] = bad
                with self.assertRaises(ValueError):
                    verify_history(changed, self.evidence)
        history["runs"][self.runid].pop()
        with self.assertRaisesRegex(ValueError, "incomplete"):
            verify_history(history, self.evidence)

    def test_rewriting_an_old_line_breaks_the_capture(self):
        path = self.memory / self.runid / "events.jsonl"
        path.write_bytes(path.read_bytes().replace(b'"v": 1', b'"v": 9'))
        self.append(4)
        with self.assertRaisesRegex(ValueError, "prefix differs"):
            capture(self.memory, self.evidence)


if __name__ == "__main__":
    unittest.main()
