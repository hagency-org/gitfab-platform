"""Exercise the offline operator check without a credential or forge."""

import hashlib
import io
import sys
import tarfile
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import gitcode_assets as assets


def digest(data):
    return hashlib.sha256(data).hexdigest()


class GitCodeAssets(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        self.code, self.archives = root / "code", root / "archives"
        self.archives.mkdir()
        lock = b"version = 4\n"
        data = f"{digest(lock)}  demos/DEMO-01/Cargo.lock\n".encode()
        bundle = self.archives / assets.BUNDLE
        with tarfile.open(bundle, "w:xz") as archive:
            entry = tarfile.TarInfo("./demos.sha256")
            entry.size = len(data)
            archive.addfile(entry, io.BytesIO(data))
        self.pin = digest(bundle.read_bytes())
        self.rows = []
        runner = root / "Dockerfile"
        lines = [f"'{self.pin}  {assets.BUNDLE}'"]
        for tool in ("cargo", "rust-std", "rustc"):
            name = f"{tool}-1.100.0-x86_64-unknown-linux-gnu.tar.xz"
            (self.archives / name).write_bytes(tool.encode())
            sha = digest(tool.encode())
            self.rows.append(f"{sha}  2026-11-12/{name}\n")
            lines.append(f"'{sha}  {name}'")
        runner.write_text("\n".join(lines))
        mock = patch.object(assets, "RUNNER", runner)
        mock.start()
        self.addCleanup(mock.stop)
        self.files = {
            assets.DELIVERY: (
                "          GITFAB_CACHE_TOKEN: ${{ secrets.ATOMGIT_TOKEN }}\n"
                "        run: bash ci/linux-tools.sh\n          bash ci/verify.sh\n"
            ),
            "ci/linux-tools.sh": (
                f"pin={self.pin}\nasset={assets.BUNDLE}\n"
                'base="https://api.gitcode.com/api/v5/repos/org/project/'
                'releases/ci-tools-${pin:0:12}/attach_files"\n'
                'awk \'$2=="demos/DEMO-01/Cargo.lock" {print $1}\'\n'
            ),
            "ci/rust.sha256": "".join(self.rows),
            "ci/verify.sh": (
                "test \"$(agent-spec --version)\" = 'agent-spec 2.0.0'\n"
                "cargo test --locked --offline\n"
                '    agent-spec verify "$id" --format json | tee "target/delivery-receipts/$id.json"\n'
            ),
            "Cargo.lock": lock.decode(),
            "milestones/delivery.md": "## 验收\n- `one` 兼容性\n",
            "tests/delivery.rs": "// @spec: delivery/one\n#[test]\nfn check() {}\n",
        }
        for name, value in self.files.items():
            path = self.code / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(value.encode())

    def check(self):
        return assets.check(self.code, "DEMO-01", "org/project", self.archives)

    def test_reads_only_local_assets(self):
        with patch("subprocess.run", side_effect=AssertionError), patch(
            "socket.socket", side_effect=AssertionError
        ):
            self.assertEqual(self.check(), f"ci-tools-{self.pin[:12]}")
        self.assertEqual({k: (self.code / k).read_bytes().decode() for k in self.files}, self.files)
        self.assertFalse((self.code / "target").exists())

    def test_cli_separates_local_summary_from_live_observations(self):
        argv = [
            "gitcode_assets.py", str(self.code), "--project", "DEMO-01",
            "--repo", "org/project", "--archives", str(self.archives),
        ]
        out, err = io.StringIO(), io.StringIO()
        with patch.object(sys, "argv", argv), redirect_stdout(out), redirect_stderr(err):
            assets.main()
            self.assertEqual(
                out.getvalue(),
                f"DEMO-01 ci-tools-{self.pin[:12]} | four local assets match | GitCode Actions not queried\n",
            )
            out.seek(0)
            out.truncate()
            (self.code / assets.DELIVERY).write_bytes(b"private-workflow")
            with self.assertRaises(SystemExit) as exc:
                assets.main()
        self.assertEqual(exc.exception.code, 2)
        self.assertFalse(out.getvalue())
        self.assertNotIn("private-workflow", err.getvalue())
        self.assertNotIn("org/project", err.getvalue())

    def test_checkout_drift(self):
        for name, before, after in (
            (assets.DELIVERY, "secrets.ATOMGIT_TOKEN", "private-token"),
            ("ci/linux-tools.sh", "org/project", "other/project"),
            ("ci/linux-tools.sh", "DEMO-01", "DEMO-03"),
            ("ci/linux-tools.sh", self.pin, "0" * 64),
            ("ci/rust.sha256", self.rows[0], self.rows[1]),
            ("ci/rust.sha256", self.rows[-1], self.rows[-1].rstrip()),
            ("ci/verify.sh", "2.0.0", "1.4.0"),
            ("ci/verify.sh", "agent-spec verify", "# agent-spec verify"),
            ("Cargo.lock", "4", "3"),
            ("tests/delivery.rs", "delivery/one", "delivery/other"),
        ):
            with self.subTest(name=name, before=before):
                path = self.code / name
                path.write_bytes(self.files[name].replace(before, after).encode())
                with self.assertRaises(ValueError):
                    self.check()
                path.write_bytes(self.files[name].encode())

    def test_missing_modified_or_linked_asset(self):
        path = self.archives / assets.BUNDLE
        other = path.rename(self.code / "other")
        with self.assertRaisesRegex(ValueError, "missing"):
            self.check()
        path.write_bytes(b"invalid archive")
        with self.assertRaisesRegex(ValueError, "checksum mismatch"):
            self.check()
        path.unlink()
        path.symlink_to(other)
        with self.assertRaisesRegex(ValueError, "linked"):
            self.check()


if __name__ == "__main__":
    unittest.main()
