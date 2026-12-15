"""The PostgreSQL bootstrap runs as a different user from the private rehearsal."""

import os
from pathlib import Path
import stat
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
import workshop


class RehearsalPermissions(unittest.TestCase):
    def test_non_root_postgres_reads_only_static_init_script(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            for folder in ("public", "templates", "cedar"):
                (root / "pasion" / folder).mkdir(parents=True)
            (root / "gitfab-platform").touch()
            exe = root / "hagency-server"
            exe.touch(mode=0o700)
            args = SimpleNamespace(
                home=root / "lab",
                resources=root / "pasion",
                server=exe,
                bin_dir=root,
                database=55440,
                registry=15101,
                matrix=8102,
                port=17869,
                service_port=18300,
                platform="linux/amd64",
            )
            old = os.umask(0o077)
            try:
                with (
                    patch.object(workshop, "available", return_value=True),
                    patch.object(workshop, "call"),
                ):
                    workshop.new(args)
            finally:
                os.umask(old)
            lab = workshop.Lab(args.home)
            service = lab.svc
            for p in [args.home, service, service / "data"]:
                self.assertEqual(stat.S_IMODE(p.stat().st_mode), 0o700, p.name)
            for p in [
                args.home / "runtime.json",
                *(
                    service / name
                    for name in (
                        "database.env",
                        "admin-password",
                        "hagency.toml",
                        "palpo.toml",
                        "pasion.toml",
                    )
                ),
            ]:
                self.assertEqual(stat.S_IMODE(p.stat().st_mode), 0o600, p.name)
            sql = service / "databases.sql"
            self.assertEqual(stat.S_IMODE(sql.stat().st_mode), 0o644)
            self.assertEqual(
                sql.read_text(),
                "CREATE DATABASE palpo OWNER hagency;\nCREATE DATABASE pasion OWNER hagency;\n",
            )


if __name__ == "__main__":
    unittest.main()
