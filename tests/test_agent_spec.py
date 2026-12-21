"""The five reports must stay independent, current, redacted and attributable."""

import io
import json
import os
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
import agent_spec as board
import agent_spec_release as signed


def archive(files):
    buffer = io.BytesIO()
    with tarfile.open(fileobj=buffer, mode="w:gz") as tar:
        for name, data in files:
            entry = tarfile.TarInfo(name)
            entry.size = len(data)
            tar.addfile(entry, io.BytesIO(data))
    return buffer.getvalue()


class Presentation(unittest.TestCase):
    def project(self, name):
        return {
            "name": name,
            "issues": [],
            "ael_issues": [],
            "groups": [{"items": [{"text": "</script><script>alert(1)</script>"}]}],
            "ael_reports": [
                {
                    "context_match": True,
                    "diagnostics": [],
                    "assurance": {"observations": [{"record": {}}], "revision": name},
                }
            ],
        }

    def page(self, project):
        data = {"schema": 1, "updated_at": 123, "projects": [project]}
        encoded = json.dumps(data).replace("<", "\\u003c")
        page = f'<body><script type="application/json" id="snapshot">{encoded}</script></body>'
        return page, data, True

    def test_one_redacted_report_per_project_preserves_order_and_escapes_html(self):
        pages = [self.page(self.project(name)) for name in board.PROJECTS]
        page = board.compose(pages, "1" * 40, "参考实现")
        self.assertNotIn("</script><script>alert", page)
        data = json.loads(board.SNAPSHOT.search(page)[2])
        self.assertEqual(
            [p["ael_reports"][0]["assurance"]["revision"] for p in data["projects"]],
            list(board.PROJECTS),
        )
        with self.assertRaises(ValueError):
            board.compose(pages[:-1], "1" * 40, "参考实现")
        with self.assertRaises(ValueError):
            board.compose(pages[::-1], "1" * 40, "参考实现")

    def test_missing_stale_foreign_or_unredacted_report_is_rejected(self):
        for edit in (
            lambda p: p.update(name="other"),
            lambda p: p.update(ael_reports=[]),
            lambda p: p.update(issues=["unreadable"]),
            lambda p: p["ael_reports"][0].update(context_match=False),
            lambda p: p["ael_reports"][0].update(context_match=None),
            lambda p: p["ael_reports"][0].update(diagnostics=["secret"]),
            lambda p: p["groups"][0]["items"][0].update(detail="secret"),
            lambda p: p["ael_reports"][0]["assurance"]["observations"][0]["record"].update(
                artifact="private"
            ),
        ):
            project = self.project("DEMO-01")
            edit(project)
            with self.assertRaises(ValueError):
                board.published_project(self.page(project)[0], "DEMO-01")


class TrustBoundary(unittest.TestCase):
    def test_replay_does_not_extract_paths_or_extra_build_inputs(self):
        for names in (
            ["../escape"],
            ["source/../escape"],
            ["source/build.rs"],
            ["source/.cargo/config.toml"],
            ["source/src/main.rs"] * 2,
        ):
            inner = archive([(name, b"x") for name in names])
            with self.assertRaises(ValueError):
                signed.source_files(archive([("release.tar.gz", inner)]))

    def test_reject_keys_from_inside_the_archive_before_verification(self):
        with tempfile.TemporaryDirectory() as path, mock.patch.object(signed, "offline") as offline:
            root = Path(path)
            with self.assertRaisesRegex(ValueError, "outside"):
                signed.load_releases(root, root / "public", root, False)
            offline.assert_not_called()

    def test_only_live_suites_with_all_five_projects_are_eligible(self):
        with tempfile.TemporaryDirectory() as path, mock.patch.object(signed, "offline") as offline:
            root = Path(path)
            board.write(root / "summary.json", {"runs": []})
            offline.return_value = {"ok": True, "mode": "rehearsal"}
            with self.assertRaisesRegex(ValueError, "live"):
                signed.load_releases(root, root.parent, root, False)
            offline.return_value["mode"] = "live"
            with self.assertRaisesRegex(ValueError, "one signed"):
                signed.load_releases(root, root.parent, root, True)

    def test_frozen_cases_have_no_gaps_or_overlap(self):
        counts = []
        for project in board.PROJECTS:
            root = ROOT / "acceptance"
            cases = board.read(root / "fixtures" / project / "cases.json")
            contract = (board.ASSURANCE / project / "contract.rs").read_text()
            groups = board.re.findall(r'support::check\("(\w+)", (\d+), (\d+)\)', contract)
            selected = [
                (key, i)
                for key, start, count in groups
                for i in range(int(start), int(start) + int(count))
            ]
            expected = [
                (key, i)
                for key in ("startup", "http", "cli")
                for i in range(len(cases.get(key, [])))
            ]
            self.assertEqual(sorted(selected), sorted(expected))
            counts.append(len(selected))
        self.assertEqual(counts, [7, 20, 8, 2, 5])

    def test_fixture_drift_changes_the_verifier_digest(self):
        with tempfile.TemporaryDirectory() as path:
            root = Path(path) / "DEMO-01"
            board.stage(root, root.name, "a" * 40)
            digest = board.inputs(root)
            (root / "fixtures/cases.json").write_text("{}")
            self.assertNotEqual(board.inputs(root), digest)
            self.assertFalse((root / ".agent-spec").exists())
            self.assertFalse((root / ".ael/ael.pins").exists())


@unittest.skipUnless(
    os.getenv("AGENT_SPEC_BIN") and os.getenv("AEL_BIN"), "requires both pinned CLIs"
)
class AssuranceIntegration(unittest.TestCase):
    def prepare(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        root = Path(folder.name) / "DEMO-01"
        board.stage(root, root.name, "a" * 40)
        return root

    @mock.patch.dict(os.environ, {"RUST_TEST_THREADS": "1"})
    def test_serial_checks_preserve_cargo_test_result_lines(self):
        root = self.prepare()
        board.freeze(root)
        _, data, passed = board.evaluate(
            board.executable(os.environ["AGENT_SPEC_BIN"]),
            board.executable(os.environ["AEL_BIN"]),
            root,
        )
        self.assertTrue(passed)
        proof = data["projects"][0]["ael_reports"][0]["assurance"]
        self.assertEqual(proof["coverage"]["supported_scopes"], 2)
        self.assertEqual(proof["coverage"]["critical_gaps"], 0)

    def test_broken_health_response_cannot_pass_or_publish_a_diagnostic(self):
        root = self.prepare()
        source = root / "src/main.rs"
        source.write_text(source.read_text().replace('"status":"ok"', '"status":"broken"', 1))
        board.freeze(root)
        page, data, passed = board.evaluate(
            board.executable(os.environ["AGENT_SPEC_BIN"]),
            board.executable(os.environ["AEL_BIN"]),
            root,
        )
        self.assertFalse(passed)
        project = data["projects"][0]
        self.assertIn("fail", [row["verdict"] for row in project["groups"][0]["items"]])
        proof = project["ael_reports"][0]["assurance"]
        self.assertFalse(proof["passed"])
        self.assertEqual(proof["coverage"]["critical_gaps"], 1)
        self.assertEqual(proof["coverage"]["supported_scopes"], 1)
        self.assertNotIn(str(root), page)
        self.assertNotIn("panicked at", page)

    def test_altered_cases_cannot_pass_under_existing_pins(self):
        root = self.prepare()
        f = root / "fixtures/cases.json"
        f.write_text(f.read_text() + "\n")
        (root / "checks/inputs.sha256").write_text(board.inputs(root))
        board.freeze(root)
        result, ok = board.verify(
            board.executable(os.environ["AGENT_SPEC_BIN"]),
            root,
            "--ael",
            board.executable(os.environ["AEL_BIN"]),
        )
        self.assertFalse(ok)
        self.assertFalse(result.get("assurance"))
        self.assertTrue(result["diagnostics"])


if __name__ == "__main__":
    unittest.main()
