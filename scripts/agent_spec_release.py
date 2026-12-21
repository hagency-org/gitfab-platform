"""Explicit, private replay of the signed GitFab suite. No network or repo credentials needed."""

import io
import json
import re
import tarfile
from dataclasses import dataclass
from pathlib import Path

from setup import REPO, sha
from verify_suite import PROJECTS, offline, require


def fixture_hash(directory, prd):
    # Public copies may have editorial changes to the PRD. Reconstruct the
    # signed input using that release's original PRD and today's test material.
    return sha(
        b"".join(
            p.relative_to(directory).as_posix().encode()
            + b"\0"
            + sha(prd if p.name == f"PRD-{directory.name}-v1.md" else p.read_bytes()).encode()
            + b"\n"
            for p in sorted(directory.rglob("*"))
            if p.is_file() and p.name != ".DS_Store"
        )
    )


def source_files(bundle):
    # Never expand a tar path on disk or accept Cargo configuration/build scripts.
    with tarfile.open(fileobj=io.BytesIO(bundle), mode="r:gz") as archive:
        members = [m for m in archive if m.name == "release.tar.gz"]
        require(len(members) == 1 and members[0].isfile(), "missing or duplicate release")
        payload = archive.extractfile(members[0]).read(16_000_001)
        require(len(payload) <= 16_000_000, "oversized source archive")
    files = {}
    with tarfile.open(fileobj=io.BytesIO(payload), mode="r:gz") as archive:
        for entry in archive:
            if entry.isdir():
                continue
            require(entry.isfile() and entry.name.startswith("source/"), "unexpected archive entry")
            name = entry.name.removeprefix("source/")
            require(
                name not in files and 0 <= entry.size <= 4_000_000, "duplicate or oversized source"
            )
            require(
                name
                in {
                    "Cargo.toml",
                    "Cargo.lock",
                    "src/main.rs",
                    "src/runtime.rs",
                    "Dockerfile",
                    "README.md",
                    ".dockerignore",
                    "PRD.md",
                },
                f"unexpected release file: {name}",
            )
            files[name] = archive.extractfile(entry).read()
    return files


@dataclass
class Release:
    suite: Path
    row: dict

    def materialize(self, root):
        row = self.row
        require(row["project"] == root.name, "wrong signed project")
        require(re.fullmatch(r"gf-[0-9a-f]{20}", row["run"]), "invalid signed run")
        bundle = (self.suite / (row["run"] + ".tar.gz")).read_bytes()
        require(sha(bundle) == row["bundle_digest"], "signed archive changed")
        files = source_files(bundle)
        for name in ("Cargo.toml", "Cargo.lock"):
            require(files[name] == (root / name).read_bytes(), f"unreviewed {name}")
        require(sha(files["PRD.md"]) == row["prd_digest"], "different release PRD")
        fixtures = REPO / "acceptance/fixtures" / root.name
        require(
            fixture_hash(fixtures, files["PRD.md"]) == row["tests_digest"], "test material drift"
        )
        (root / "src").mkdir()
        (root / "src/main.rs").write_bytes(files["src/main.rs"])
        if root.name != "DEMO-01":
            runtime = REPO / "demos" / root.name / "src/runtime.rs"
            require(files["src/runtime.rs"] == runtime.read_bytes(), "runtime drift")
            (root / "src/runtime.rs").write_bytes(files["src/runtime.rs"])
        # Display historical observations separately from the fresh AEL result.
        # No identities, private URLs, event records, discussion or raw prompts.
        history = {
            "title": f"{root.name} · {row['version']} · 历史签名记录",
            "tasks": [
                {"status": "done", "text": f"已核对批准的 Spec · {row['spec']}"},
                {
                    "status": "done",
                    "text": f"发布时测试记录 · 单测 {row['tests']} 项，黑盒 {row['blackbox']} 项",
                },
                {"status": "done", "text": f"已核对签名交付包及部署回执 · 提交 {row['sha']}"},
            ],
        }
        if row["stage"] == "rolled_back":
            history["tasks"].append(
                {"status": "done", "text": f"已核对回退至 {row['rollback']['tag']} 的回执"}
            )
        (root / "delivery.json").write_text(
            json.dumps(history, ensure_ascii=False), encoding="utf-8"
        )


def load_releases(suite, keys, bins, rollback):
    suite, keys = suite.resolve(), keys.resolve()
    require(not keys.is_relative_to(suite), "use trusted keys outside the suite")
    before = (suite / "summary.json").read_bytes()
    verified = offline(suite, keys, bins.resolve(), False)
    require(verified["ok"] and verified["mode"] == "live", "expected a verified live suite")
    require(before == (suite / "summary.json").read_bytes(), "summary changed during verification")
    stage = "rolled_back" if rollback else "complete"
    rows = [row for row in json.loads(before)["runs"] if row["stage"] == stage]
    require(
        sorted(row["project"] for row in rows) == PROJECTS,
        "expected one signed release per project",
    )
    return {row["project"]: Release(suite, row) for row in rows}
