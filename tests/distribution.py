"""Fault checks for a locally built, trusted delivery. No changes to the original; no network."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


def audit(folder, keys):
    passed = []
    with tempfile.TemporaryDirectory(prefix="gitfab-verify-") as base:
        root = Path(base) / "signed copy"
        shutil.copytree(folder, root, symlinks=True)

        def expect(case, marker, supplied=keys, success=False, extra=()):
            p = subprocess.run(
                [root / "verify.sh", "--keys", supplied, *extra],
                cwd=root,
                capture_output=True,
                text=True,
                timeout=900,
            )
            if (p.returncode == 0) != success or marker not in (p.stdout if success else p.stderr):
                raise RuntimeError("unexpected verification for " + case + " " + p.stderr[:300])
            passed.append(case)

        expect("unaltered", '"ok": true', success=True)
        fake = Path(base) / "wrong"
        fake.mkdir()
        for name in ("runner.pub", "workshop.pub"):
            (fake / name).write_bytes((keys / name).read_bytes())
        (fake / "runner.pub").write_bytes((keys / "workshop.pub").read_bytes())
        expect("wrong key", "公钥与此批次不同", fake)

        if (root / "repeat").is_dir():
            expect("using display keys for separate replay", "校验未通过", extra=("--repeat-keys", keys))
        extra = root / "extra.txt"
        extra.write_text("not a signed file")
        expect("unlisted", "未列入清单")
        extra.unlink()
        extra.symlink_to("index.html")
        expect("symlink", "符号链接")
        extra.unlink()

        case = json.loads((root / "evidence/index.json").read_bytes())[0]["acceptance_run_id"]
        payload = root / "evidence" / case / "delivery.tar.gz"
        data = payload.read_bytes()
        payload.unlink()
        expect("missing archive", "缺少文件")
        payload.write_bytes(data + b"x")
        expect("changed archive", "文件摘要不符")
        sums = root / "seal/SHA256SUMS"
        listing = sums.read_bytes()
        old = hashlib.sha256(data).hexdigest().encode() + b"  " + str(payload.relative_to(root)).encode()
        new = (
            hashlib.sha256(data + b"x").hexdigest().encode()
            + b"  "
            + str(payload.relative_to(root)).encode()
        )
        if listing.count(old) != 1:
            raise RuntimeError("expected a single archive entry")
        sums.write_bytes(listing.replace(old, new))
        expect("changed archive and recomputed list", "校验未通过 gitfab / check-manifest")
        payload.write_bytes(data)
        sums.write_bytes(listing)
        manifest = root / "seal/manifest.json"
        original = manifest.read_bytes()
        record = json.loads(original)
        signature = record["signature"]["signature_base64"]
        record["signature"]["signature_base64"] = ("A" if signature[0] != "A" else "B") + signature[1:]
        manifest.write_text(json.dumps(record))
        expect("signature mismatch", "校验未通过 gitfab / check-manifest")
        manifest.write_bytes(original)
    return passed


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    parser.add_argument("--keys", type=Path, required=True)
    args = parser.parse_args()
    cases = audit(args.folder.resolve(), args.keys.resolve())
    print(json.dumps({"ok": True, "cases": cases}))
