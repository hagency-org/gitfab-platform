"""Live profile construction and worker gate tests, with no network access or publications."""

import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
BIN = Path(os.environ.get("GITFAB_BIN", ROOT / "target/debug/gitfab-platform")).resolve()
sys.path.insert(0, str(ROOT / "scripts"))
from setup import PROJECTS, fixture_digest, sha


class Profiles(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.home = self.root / "run"
        self.env = dict(os.environ, GITFAB_MODEL_CONFIG=str(self.root))
        self.env.pop("GITFAB_LIVE_WRITE", None)
        self.cfg = json.loads((ROOT / "config/live.example.json").read_text())
        for key in ("token_file", "reader_token_file"):
            path = self.root / (key + ".token")
            path.write_text("test-only-" + key)
            path.chmod(0o600)
            self.cfg["hagency"][key] = str(path)
        for role in ("implementer", "reviewer"):
            path = self.root / (role + ".json")
            path.write_text(
                json.dumps(
                    dict(
                        role=role,
                        model="local-" + role,
                        endpoint="http://127.0.0.1:1/chat/completions",
                    )
                )
            )
            path.chmod(0o600)
        fixture = ROOT / "acceptance/fixtures/DEMO-01"
        self.target = dict(
            id="DEMO-01",
            backend="gitcode",
            repo="test/demo",
            title=PROJECTS[0][0],
            branch="main",
            baseline="1" * 40,
            port=18501,
            prd_digest=sha((fixture / "PRD-DEMO-01-v1.md").read_bytes()),
            tests_digest=fixture_digest(fixture),
        )

    def invoke(self, *cmd, **kw):
        return subprocess.run(cmd, env=self.env, text=True, capture_output=True, timeout=20, **kw)

    def profile(self):
        cfg = self.root / "live.json"
        cfg.write_text(json.dumps(self.cfg))
        report = self.root / "baseline.json"
        report.write_text(json.dumps({"verified": [self.target], "unverified": []}))
        return self.invoke(
            sys.executable,
            ROOT / "scripts/live_setup.py",
            "--home",
            self.home,
            "--baseline",
            report,
            "--config",
            cfg,
            "--bin-dir",
            BIN.parent,
        )

    def test_config_check_only_and_live_publication_gate(self):
        p = self.profile()
        self.assertEqual(p.returncode, 0, p.stderr)
        self.assertFalse(json.loads(p.stdout)["remote_writes"])
        self.assertEqual(json.loads(self.invoke(BIN, "--home", self.home, "status").stdout), [])
        for action in ("step", "sync", "serve"):
            run = self.invoke(BIN, "--home", self.home, action)
            self.assertNotEqual(run.returncode, 0)
            self.assertIn("operations disabled", run.stderr)
        self.assertNotEqual(self.profile().returncode, 0)

    def test_room_profiles_do_not_need_provider_credentials(self):
        for role in ("implementer", "reviewer"):
            (self.root / (role + ".json")).unlink()
        self.cfg["hagency"]["agents"] = {
            "implementer": "@_hagency_impl:example.invalid",
            "reviewer": "@_hagency_review:example.invalid",
        }
        p = self.profile()
        self.assertEqual(p.returncode, 0, p.stderr)
        output = json.loads((self.home / "config.json").read_text())
        self.assertIsNone(output["implementer"])
        self.assertIsNone(output["reviewer"])
        self.assertEqual(output["hagency"]["agents"], self.cfg["hagency"]["agents"])

    def test_ui_only_no_registry_or_service_baseline(self):
        self.cfg["hagency"].update(ui_only=True, agents={"implementer": "@a:x", "reviewer": "@b:x"})
        path = self.root / "ui.json"
        args = (
            sys.executable,
            ROOT / "scripts/live_setup.py",
            "--home",
            self.home,
            "--config",
            path,
            "--bin-dir",
            BIN.parent,
            "--source-commit",
            "e" * 40,
        )
        path.write_text(json.dumps(self.cfg))
        self.assertNotEqual(self.invoke(*args).returncode, 0)
        self.cfg["registry"] = None
        path.write_text(json.dumps(self.cfg))
        p = self.invoke(*args)
        self.assertEqual(p.returncode, 0, p.stderr)
        result = json.loads((self.home / "config.json").read_bytes())
        self.assertTrue(result["hagency"]["ui_only"])
        self.assertFalse(result["registry"])
        self.assertEqual(len(result["projects"]), 5)
        self.assertEqual({r["baseline"] for r in result["projects"]}, {"e" * 40})

    def test_baseline_or_identity_mismatch(self):
        self.target["tests_digest"] = "sha256:" + "0" * 64
        self.assertNotEqual(self.profile().returncode, 0)
        self.assertFalse(self.home.exists())
        self.cfg["hagency"]["token_file"] = self.cfg["hagency"]["reader_token_file"]
        self.assertIn("distinct", self.profile().stderr)
        self.assertFalse(self.home.exists())

    def test_remote_registry_refused_in_local_lab(self):
        p = self.invoke(
            sys.executable,
            ROOT / "scripts/setup.py",
            "--home",
            self.home,
            "--registry",
            "registry.example/project",
            "--bin-dir",
            BIN.parent,
        )
        self.assertNotEqual(p.returncode, 0)
        self.assertFalse((self.home / "config.json").exists())

    def test_cold_wal_reader_and_stale_job(self):
        p = self.invoke(
            sys.executable, ROOT / "scripts/setup.py", "--home", self.home, "--bin-dir", BIN.parent
        )
        self.assertEqual(p.returncode, 0, p.stderr)
        self.assertEqual(self.invoke(BIN, "--home", self.home, "status").returncode, 0)
        cfg = json.loads((self.home / "config.json").read_text())
        task = dict(
            id="gf-" + "f" * 20,
            version=9,
            round=0,
            mode="rehearsal",
            project=cfg["projects"][0],
            stage="executing",
        )
        file = self.home / "workshop.sqlite"
        db = sqlite3.connect(file)
        self.assertEqual(db.execute("PRAGMA journal_mode").fetchone()[0], "wal")
        db.execute(
            "INSERT INTO runs(id,version,updated,snapshot) VALUES(?,?,?,?)",
            (task["id"], 9, 0, json.dumps(task)),
        )
        db.commit()
        db.close()
        for version, msg in [(8, "stale job"), (9, "missing task Spec")]:
            p = self.invoke(
                sys.executable,
                ROOT / "scripts/job.py",
                self.home,
                BIN.parent,
                input=json.dumps({**task, "version": version}),
            )
            self.assertEqual(p.returncode, 2)
            diagnostic = (self.home / "logs" / (task["id"] + f"-{version}.log")).read_text()
            self.assertIn(msg, diagnostic)
            self.assertNotIn("KeyError", diagnostic)
            self.assertNotIn(str(self.home), diagnostic)
        self.assertEqual(list((self.home / "work").iterdir()), [])


if __name__ == "__main__":
    unittest.main()
