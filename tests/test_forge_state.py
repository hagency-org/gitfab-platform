"""A remote pull listing may lag a push. Never write twice or trust another revision."""

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
from forge_state import observe_pull


class PullReadback(unittest.TestCase):
    def setUp(self):
        self.calls = []
        self.delays = []
        self.pull = {"number": 12, "url": "https://example.test/pr/12", "headSha": "old"}

    def read(self, op, arg, *, allow_failure=False):
        self.calls.append(op)
        if op == "branch":
            self.assertEqual(arg, "gitfab/test")
            return {"sha": "new"}
        self.assertIn(op, {"checks", "review"})
        self.assertTrue(allow_failure)
        self.assertEqual(arg, 12)
        return {"number": arg, "headSha": "new", op: "none"}

    def observe(self, read):
        return observe_pull(read, self.pull, "gitfab/test", "new", pause=self.delays.append)

    def test_old_listing_and_old_first_check(self):
        def read(*args, **kwargs):
            reply = self.read(*args, **kwargs)
            if len(self.calls) == 1:
                reply["headSha"] = "old"
            return reply

        result, checks, review = self.observe(read)
        self.assertEqual(result, {**self.pull, "headSha": "new"})
        self.assertEqual((checks, review), ("none", "none"))
        self.assertEqual(self.calls, ["checks", "checks", "review", "branch"])
        self.assertEqual(self.delays, [1])

    def test_refuses_persistent_mismatch_in_any_read(self):
        for field in ("checks", "review", "branch"):
            self.delays.clear()

            def read(op, arg, *, allow_failure=False, drift=field):
                reply = self.read(op, arg, allow_failure=allow_failure)
                if op == drift:
                    reply["sha" if op == "branch" else "headSha"] = "unexpected"
                return reply

            with self.assertRaisesRegex(ValueError, "head mismatch"):
                self.observe(read)
            self.assertEqual(self.delays, [1, 2, 4, 8])

    def test_refuses_a_different_pr_even_at_matching_sha(self):
        with self.assertRaisesRegex(ValueError, "unexpected PR"):
            self.observe(lambda *a, **kw: {"number": 13, "headSha": "new"})
        self.assertFalse(self.delays)

    def test_current_listing_no_extra_fetch(self):
        self.pull["headSha"] = "new"
        self.assertEqual(self.observe(self.read)[0], self.pull)
        self.assertEqual(self.calls, ["checks", "review"])
        self.assertFalse(self.delays)


if __name__ == "__main__":
    unittest.main()
