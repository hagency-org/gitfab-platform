#!/usr/bin/env python3
"""Compare a GitCode delivery checkout with four local Release assets, entirely offline."""

import argparse
import hashlib
import re
import tarfile
from pathlib import Path

from check_observation import DELIVERY
from production import SLUG, require, suites
from setup import PROJECTS, REPO

RUNNER = REPO / "ci/project-runner/Dockerfile"
BUNDLE = "gitfab-assurance-linux-x86_64.tar.xz"
PROJECT_IDS = {f"DEMO-{i:02}" for i, (_, backend) in enumerate(PROJECTS, 1) if backend == "gitcode"}


def regular(root, name):
    path = root / name
    require(path.resolve() == root / name and path.is_file(), f"missing or linked input: {name}")
    return path


def checksum(stream):
    digest = hashlib.sha256()
    for block in iter(lambda: stream.read(1024 * 1024), b""):
        digest.update(block)
    return digest.hexdigest()


def check_lock(stream, project, lock):
    # Read the pinned lock manifest without extracting or running the archive.
    stream.seek(0)
    with tarfile.open(fileobj=stream, mode="r|xz") as archive:
        entry = next((m for m in archive if m.name in ("demos.sha256", "./demos.sha256")), None)
        require(entry and entry.isfile() and entry.size <= 4096, "invalid demos.sha256")
        lines = archive.extractfile(entry).read().decode().splitlines()
    key = f"  demos/{project}/Cargo.lock"
    expected = hashlib.sha256(lock).hexdigest() + key
    require(
        [line for line in lines if line.endswith(key)] == [expected],
        "Cargo.lock differs from tool archive",
    )


def check(code, project, repo, archives):
    require(
        project in PROJECT_IDS and SLUG.fullmatch(repo), "expected a GitCode project and owner/repo"
    )
    code, archives = code.resolve(), archives.resolve()

    def read(name):
        path = regular(code, name)
        require(path.stat().st_size <= 2_000_000, f"oversized input: {name}")
        return path.read_bytes()

    # Inspect fixed template declarations only. Never source checkout scripts or evaluate YAML.
    workflow = read(DELIVERY).decode().splitlines()
    prefixes = ("GITFAB_CACHE_TOKEN:", "run: bash ci/", "bash ci/")
    require(
        [line.strip() for line in workflow if line.strip().startswith(prefixes)] == [
            "GITFAB_CACHE_TOKEN: ${{ secrets.ATOMGIT_TOKEN }}",
            "run: bash ci/linux-tools.sh",
            "bash ci/verify.sh",
        ],
        "expected delivery tool and verification steps",
    )
    tools = read("ci/linux-tools.sh").decode()
    root = f"https://api.gitcode.com/api/v5/repos/{repo}"
    base = root + '/releases/ci-tools-${pin:0:12}/attach_files'
    require(re.findall(r"^base=(.*)$", tools, re.M) == [f'"{base}"'], "unexpected Release source")
    require(re.findall(r"^asset=(.*)$", tools, re.M) == [BUNDLE], "unexpected tool archive")
    selectors = re.findall(r'^awk \'\$2=="(.*?)"', tools, re.M)
    require(selectors == [f"demos/{project}/Cargo.lock"], "unexpected project lock selector")

    # Use the reviewed runner as the reference, never a digest supplied by the checkout alone.
    entries = re.findall(r"'([a-f0-9]{64})  ([\w.-]+\.tar\.xz)'", RUNNER.read_text(encoding="utf-8"))
    pins = {name: digest for digest, name in entries}
    require(len(entries) == len(pins) == 4 and BUNDLE in pins, "invalid runner asset list")
    pin = pins[BUNDLE]
    require(re.findall(r"^pin=(.*)$", tools, re.M) == [pin], "tool archive pin differs from runner")

    # The bootstrap uses 'while read' and skips an unterminated final line.
    manifest = read("ci/rust.sha256").decode()
    rows = re.findall(r"^([0-9a-f]{64})  \d{4}-\d\d-\d\d/([\w.-]+\.tar\.xz)\n", manifest, re.M)
    require(
        len(rows) == len(manifest.splitlines()) == 3
        and sorted(rows) == sorted(row for row in entries if row[1] != BUNDLE),
        "expected three runner Rust pins with LF terminators",
    )
    verify = read("ci/verify.sh").decode().splitlines()
    require(
        """test "$(agent-spec --version)" = 'agent-spec 2.0.0'""" in verify
        and "cargo test --locked --offline" in verify
        and any(line.strip().startswith('agent-spec verify "$id" --format json | tee ') for line in verify),
        "expected pinned agent-spec and offline Cargo tests",
    )
    suites({name: read(name) for name in ("milestones/delivery.md", "tests/delivery.rs")})
    for name, expected in pins.items():
        with regular(archives, name).open("rb") as stream:
            require(checksum(stream) == expected, f"local asset checksum mismatch: {name}")
            if name == BUNDLE:
                check_lock(stream, project, read("Cargo.lock"))
    return f"ci-tools-{pin[:12]}"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("code", type=Path)
    parser.add_argument("--project", required=True)
    parser.add_argument("--repo", required=True)
    parser.add_argument("--archives", type=Path, required=True)
    args = parser.parse_args()
    try:
        tag = check(args.code, args.project, args.repo, args.archives)
    except (OSError, UnicodeError, tarfile.TarError, RuntimeError):
        parser.error("cannot read local inputs")
    except ValueError as exc:
        parser.error(str(exc))
    print(f"{args.project} {tag} | four local assets match | GitCode Actions not queried")


if __name__ == "__main__":
    main()
