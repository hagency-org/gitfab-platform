"""Explicit, private replay of the signed GitFab suite. No network or repo credentials needed."""

import io
import json
import re
import tarfile
from dataclasses import dataclass
from pathlib import Path

from setup import REPO, fixture_digest, sha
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


# No archived cargo config, build script, binary, symlink or workflow is ever
# executed by this reader. Only approved application files leave the archive.
EXTENSIONS = frozenset({
    ".gitignore", ".gitcode/workflows/delivery.yml", ".github/workflows/delivery.yml",
    "ci/linux-tools.sh", "ci/rust.sha256", "ci/verify.sh",
    "milestones/delivery.md", "specs/next.md",
    "src/increment.rs", "src/app.css", "src/app.js", "src/index.html",
    "tests/delivery.rs",
})


def extra_file(name):
    return name in EXTENSIONS or re.fullmatch(
        r"tests/(?:data/[a-zA-Z0-9_.-]+\.(?:json|md|digest)|fixtures/"
        r"(?:[a-zA-Z0-9_.-]+\.jsonl|keys/[a-zA-Z0-9_.-]+\.pub))",
        name,
    ) is not None


def approved_context(bundle, row):
    # load_releases has already verified the outer manifest and the signed run
    # with independently supplied keys. Recheck those exact bytes and identity.
    from runner_link import strict
    require(sha(bundle) == row["bundle_digest"], "untrusted bundle")
    with tarfile.open(fileobj=io.BytesIO(bundle), mode="r:gz") as archive:
        def one(name):
            matches = [m for m in archive if m.name == name]
            require(len(matches) == 1 and matches[0].isfile() and matches[0].size <= 4_000_000,
                    "missing or duplicate evidence")
            return archive.extractfile(matches[0]).read()

        run = strict(one("task.json"))["run"]
        project = run["project"]
        if not project.get("production"):
            return None
        require(run["id"] == row["run"] and project["id"] == row["project"]
                and run["mode"] == "live" and run["spec"]["digest"] == row["spec"]
                and run["build"]["sha"] == run["release"]["sha"] == row["sha"]
                and run["spec"]["approved_by"] == run["input"]["sender"] == row["approver"]
                and run["spec"]["approval_event"] == row["approval_event"], "production receipt mismatch")
        raw = one(f"tests-{run['round']}.json")
        require(sha(raw) == run["build"]["report_digest"], "test receipt changed")
        ci = strict(raw)["project_ci"]
        from delivery_checks import validate
        require(validate(ci, project, row["sha"], ci["tree"], row["spec"], ci["image"]) == "success",
                "unverified change")
        return project, ci


def source_files(bundle, *, approved=None):
    # Never expand a tar path on disk or accept Cargo configuration/build scripts.
    with tarfile.open(fileobj=io.BytesIO(bundle), mode="r:gz") as archive:
        members = [m for m in archive if m.name == "release.tar.gz"]
        require(len(members) == 1 and members[0].isfile(), "missing or duplicate release")
        payload = archive.extractfile(members[0]).read(16_000_001)
        require(len(payload) <= 16_000_000, "oversized source archive")
    files = {}
    total = 0
    with tarfile.open(fileobj=io.BytesIO(payload), mode="r:gz") as archive:
        for entry in archive:
            total += entry.size
            require(total <= 12_000_000 and len(files) < 240, "oversized release")
            if entry.isdir():
                require(entry.name == "source" or entry.name.startswith("source/")
                        and all(p not in {"", ".", ".."} for p in entry.name.split("/")), "unexpected directory")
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
                } or (approved is not None and extra_file(name)),
                f"unexpected release file: {name}",
            )
            files[name] = archive.extractfile(entry).read()
    if approved is not None:
        from production import fingerprint, verify
        project, ci = approved
        verify(files, project)
        require(fingerprint(files, protected_only=False) == ci["source_digest"],
                "recorded production source differs")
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
        approved = approved_context(bundle, row)
        files = source_files(bundle, approved=approved)
        for name in ("Cargo.toml", "Cargo.lock"):
            require(files[name] == (root / name).read_bytes(), f"unreviewed {name}")
        require(sha(files["PRD.md"]) == row["prd_digest"], "different release PRD")
        fixtures = REPO / "acceptance/fixtures" / root.name
        if approved is None:
            # Archived runs used the original project PRD inside the fixture digest.
            digest = fixture_hash(fixtures, files["PRD.md"])
        else:
            # Production stores the repository PRD and the complete fixture
            # directory independently. Substitution here would hide fixture edits.
            project, _ = approved
            require(
                project["prd_digest"] == row["prd_digest"]
                and project["tests_digest"] == row["tests_digest"],
                "signed project inputs differ from the summary",
            )
            digest = fixture_digest(fixtures)
        require(digest == row["tests_digest"], "test material drift")
        (root / "src").mkdir()
        (root / "src/main.rs").write_bytes(files["src/main.rs"])
        if approved is not None:
            for asset in ("increment.rs", "app.css", "app.js", "index.html"):
                if "src/" + asset in files:
                    (root / "src" / asset).write_bytes(files["src/" + asset])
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
        if approved is not None:
            history["tasks"].append({"status":"done", "text":"受保护的业务增量检查已通过，两项原版失败记录可复核"})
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
