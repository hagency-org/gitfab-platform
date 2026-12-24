"""Immutable, explicit project inputs for production work.

Only operators may capture a pin. A preflight or job may compare a pin, never
mint a replacement for a moved branch or for a changed acceptance condition.
"""

import argparse
import hashlib
import json
import re
import subprocess
from pathlib import Path, PurePosixPath

from setup import sha

SCHEMA = "gitfab.project.v1"
GITCODE_LINUX = "gitfab.project.gitcode-linux.v1"
ENTRY = "specs/next.md"
EDITABLE = frozenset({"src/main.rs", "src/increment.rs", "src/index.html", "src/app.js", "src/app.css"})
SHA = re.compile(r"[0-9a-f]{40}")
DIGEST = re.compile(r"sha256:[0-9a-f]{64}")
SLUG = re.compile(r"[A-Za-z0-9_-][A-Za-z0-9_.-]*/[A-Za-z0-9_-][A-Za-z0-9_.-]*")
KEY = re.compile(r"[a-z][a-z0-9_-]{0,47}")


def require(value, description):
    if not value:
        raise ValueError(description)


def git(path, *args):
    result = subprocess.run(
        ["git", "-C", path, "-c", "core.hooksPath=/dev/null", "--no-replace-objects", *args],
        timeout=40,
        capture_output=True,
        check=False,
    )
    require(not result.returncode, "cannot read the pinned Git object")
    return result.stdout


def snapshot(path, commit):
    """Read a bounded committed tree. Never clone submodules, run filters or read untracked files."""
    require(SHA.fullmatch(commit), "full commit required")
    require(git(path, "cat-file", "-t", commit) == b"commit\n", "not a commit")
    files = {}
    used = 0
    for row in git(path, "ls-tree", "-rlz", commit).split(b"\0"):
        if not row:
            continue
        meta, raw = row.split(b"\t", 1)
        mode, kind, obj, size = meta.split()
        name = raw.decode("utf-8")
        file = PurePosixPath(name)
        require(
            kind == b"blob"
            and mode == b"100644"
            and len(files) < 240
            and 0 <= int(size) <= 2_000_000
            and len(raw) < 240
            and name == file.as_posix()
            and not file.is_absolute()
            and all(re.fullmatch(r"[\w.-]+", part) for part in file.parts)
            and not {p.lower() for p in file.parts}
            & {
                "..",
                ".git",
                ".cargo",
                ".agent-spec",
                ".gitmodules",
                ".gitattributes",
                ".env",
                "build.rs",
                "target",
                "rust-toolchain",
                "rust-toolchain.toml",
            }
            and file.suffix.lower() not in {".key", ".pem", ".p12", ".token", ".pfx", ".seed"}
            and not (file.name.lower() == "cargo.toml" and name != "Cargo.toml"),
            "unsupported file, mode or build input",
        )
        used += int(size)
        require(used <= 12_000_000, "project tree too large")
        files[name] = git(path, "cat-file", "blob", obj.decode())
    return files


def fingerprint(files, *, protected_only=True):
    """Length-independent record framing and byte-order sorting are shared with the verifier."""
    h = hashlib.sha256()
    for name, body in sorted(files.items()):
        if not protected_only or name not in EDITABLE:
            h.update(name.encode() + b"\0" + sha(body).encode() + b"\n")
    return "sha256:" + h.hexdigest()


def suites(files):
    result = {}
    for path in sorted(files):
        if not path.startswith("milestones/"):
            continue
        name = path[len("milestones/") :].removesuffix(".md")
        require(KEY.fullmatch(name) and path == f"milestones/{name}.md", "invalid milestone path")
        keys = re.findall(r"^- `([a-z][a-z0-9_-]{0,47})` ", files[path].decode(), re.MULTILINE)
        require(0 < len(keys) <= 20 and len(keys) == len(set(keys)), "missing or duplicate condition")
        test = files.get(f"tests/{name}.rs", b"").decode()
        bound = re.findall(r"(?m)^\s*// @spec: " + re.escape(name) + r"/([\w-]+)\s*$", test)
        require(sorted(bound) == sorted(keys), "unbound acceptance condition")
        result[name] = keys
    require("delivery" in result and len(result) <= 8, "missing delivery milestone")
    return result


def capture(files, ident, prd_digest, *, gitcode_linux=False):
    require(re.fullmatch("DEMO-0[1-5]", ident), "bad project")
    required = {
        "PRD.md",
        ENTRY,
        "src/main.rs",
        "Cargo.toml",
        "Cargo.lock",
        "Dockerfile",
        "milestones/delivery.md",
        "tests/delivery.rs",
        "ci/verify.sh",
    }
    require(
        required <= files.keys() and all(files[n].strip() for n in required),
        "incomplete business baseline",
    )
    require(
        sha(files["PRD.md"]) == prd_digest and files["PRD.md"].startswith(f"# PRD-{ident} ".encode()),
        "unapproved PRD or project",
    )
    require(
        "milestones/increment.md" not in files and "tests/increment.rs" not in files,
        "reserved independent acceptance files",
    )
    proposal = files[ENTRY].decode("utf-8")
    require(
        proposal.startswith(f"# {ident} · ")
        and len(files[ENTRY]) <= 3000
        and "\0" not in proposal
        and "\r" not in proposal,
        "invalid proposal",
    )
    return {
        "schema": GITCODE_LINUX if gitcode_linux else SCHEMA,
        "proposal": proposal,
        "proposal_digest": sha(files[ENTRY]),
        "protected_digest": fingerprint(files),
        "suites": suites(files),
    }


def linux_policy(project):
    """An explicit pin only. Missing provider data cannot switch policies."""
    if (project.get("production") or {}).get("schema") != GITCODE_LINUX:
        return False
    require(project["backend"] == "gitcode", "independent GitCode checks require GitCode")
    return True


def verify(files, project):
    pin = project["production"]
    require(
        pin == capture(files, project["id"], project["prd_digest"], gitcode_linux=linux_policy(project)),
        "protected project inputs changed",
    )
    return pin


def validate_report(report, name, keys):
    """Only executable Rust bindings in the protected suite can satisfy this gate."""
    require(isinstance(report, dict), "missing project result")
    items = report.get("items", [])
    require(
        report.get("id") == name
        and report.get("state") == "verified"
        and type(report.get("passed")) is int
        and report["passed"] == len(keys) > 0
        and report.get("reviewed") == 0
        and isinstance(items, list)
        and len(items) == len(keys)
        and all(
            isinstance(item, dict)
            and item.get("key") == key
            and item.get("verdict") == "pass"
            and item.get("source") == f"tests/{name}.rs"
            and item.get("test")
            for key, item in zip(keys, items)
        ),
        "failed, missing or unbound project check",
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("code", type=Path)
    parser.add_argument("--project", required=True)
    parser.add_argument("--backend", choices=["gitcode", "github"], required=True)
    parser.add_argument(
        "--gitcode-linux", action="store_true",
        help="Bind independent Linux tests and GitCode PR review before Human approval",
    )
    parser.add_argument("--repo", required=True)
    parser.add_argument("--commit", required=True)
    parser.add_argument(
        "--prd-digest", required=True, help="trusted digest from the prior signed delivery"
    )
    parser.add_argument("--branch", default="main")
    args = parser.parse_args()
    if args.gitcode_linux and args.backend != "gitcode":
        parser.error("--gitcode-linux requires --backend gitcode")
    require(
        SLUG.fullmatch(args.repo) and DIGEST.fullmatch(args.prd_digest),
        "invalid repository or PRD digest",
    )
    files = snapshot(args.code, args.commit)
    target = {
        "id": args.project,
        "backend": args.backend,
        "repo": args.repo,
        "branch": args.branch,
        "baseline": args.commit,
        "prd_digest": args.prd_digest,
        "production": capture(files, args.project, args.prd_digest, gitcode_linux=args.gitcode_linux),
    }
    print(json.dumps([target], indent=2, ensure_ascii=False))


if __name__ == "__main__":
    main()
