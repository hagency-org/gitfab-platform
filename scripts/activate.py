#!/usr/bin/env python3
"""Activate one signed, previously reviewed promotion on a Linux operations host.

The daemon can read selections but exposes no activation RPC. This administrator
command accepts no runtime ports, shell commands, container names or Git URLs.
All network locations and the approval public key are already installed locally.
"""

import argparse
import contextlib
import copy
import fcntl
import os
import tempfile
from pathlib import Path

from recovery import successful_link
from release_inputs import LABELS, STEPS, check_plan, checked, read
from runner_link import encode, private, strict
from setup import sha

from production import DIGEST, require


@contextlib.contextmanager
def gate(root, write=False):
    with private(root / "operations.json").open("rb") as f:
        fcntl.flock(f, fcntl.LOCK_EX if write else fcntl.LOCK_SH)
        yield


def selection(root, seed):
    path = root / "selection.json"
    if not os.path.lexists(path):
        require(not (root / "active").exists(), "missing active selection")
        return root, seed
    pointer = strict(read(path, 4096))
    code = pointer["config"]
    require(DIGEST.fullmatch(code), "invalid configuration digest")
    folder = root / "active" / code[7:]
    require(
        not folder.is_symlink() and not folder.parent.is_symlink(), "indirect selection"
    )
    raw = read(folder / "operations.json", 100_000)
    require(sha(raw) == code, "changed operations configuration")
    config = strict(raw)
    require(
        config["seed"] == sha(encode(seed))
        and config["changes"]
        and pointer["history"] == sha(encode(config["changes"])),
        "wrong deployment basis",
    )
    return folder, config


def trace(p, events, seed, chain):
    """Verify the exact healthy tail including both links of a restore."""
    count = STEPS.index(p["stage"]) + 1
    require(
        len(events) >= count + 1 and len(chain) == count, "incomplete deployment log"
    )
    base, issue, *switches = events[-(count + 1) :]
    required = {
        "project_id": p["id"],
        "repo_ref": p["repo"],
        "git_backend": p["backend"],
        "runner_id": "linux-" + seed["container"].split("-")[1],
    }
    for event in (base, issue, *switches):
        probe = event["healthcheck"]
        require(
            all(event[k] == v for k, v in required.items())
            and event["signature"]["key_id"] == "runner"
            and event["artifact_digest"] == event["image_digest"]
            and probe["result"] == "passed"
            and probe["exit_code"] == 0
            and probe["git_sha"] == event["commit_sha"]
            and probe["version"] == event["tag"],
            "wrong deployment, runner or health receipt",
        )
    require(
        base["release_id"] == p["from_receipt"]
        and base["commit_sha"] == p["from_commit"] == seed["sha"]
        and base["image_digest"] == seed["image"]
        and base["tag"] == p["from_tag"] == seed["tag"]
        and base["task_id"] == seed["run"],
        "wrong foundation",
    )
    require(
        issue["release_id"] == p["receipt"]
        and issue["task_id"] == p["run"]
        and issue["commit_sha"] == p["tag_commit"]
        and issue["tag"] == p["version"]
        and issue["deployed_at"] == p["date"]
        and issue["image_digest"] != seed["image"]
        and issue["rollback"]["result"] == "available"
        and issue["rollback"]["target_release_id"] == base["release_id"],
        "wrong original release",
    )
    a, b = base, issue
    for switch in switches:
        require(successful_link(b, a, switch), "wrong switch")
        a, b = b, switch
    require(
        all(
            row["receipt"] == d["release_id"] and row["active"] == d["commit_sha"]
            for row, d in zip(chain, events[-count:])
        )
        and b["release_id"] == p["release_id"]
        and b["commit_sha"] == p["sha"]
        and b["image_digest"] == p["image"]
        and b["tag"] == p["tag"],
        "receipt does not match active target",
    )
    return events[-(count + 1) :]


def receipts(gitfab, home, p, seed, changes):
    keys = home / "keys"
    directory = home / "deployments" / p["id"]
    file = directory / "receipts.jsonl"
    raw = read(file)
    checked(gitfab, "verify", "--keys", keys, file)
    require(raw == read(file), "receipt log changed during verification")
    events = [strict(line) for line in raw.splitlines()]
    events = [
        e
        for e in events
        if e.get("schema_version") == "gitfab.release.v1"
        and e["healthcheck"]["result"] == "passed"
    ]
    chain = [c for c in changes if c["project"] == p["id"]]
    for d in trace(p, events, seed, chain):
        sbom = directory / d["sbom_ref"]
        require(
            sbom.resolve(strict=True).is_relative_to(directory.resolve())
            and sha(read(sbom)) == d["sbom_digest"],
            "invalid SBOM",
        )
        checked(gitfab, "verify-sbom", "--keys", keys, sbom)


def validate_files(package, rows, root, home, gitfab):
    names = {"targets.json", "manifest.json"}
    if len(rows) >= 3:
        names.add("doc.md")
        require(
            sha(read(package / "doc.md", 8192)) == rows[2]["proposal"],
            "unapproved document",
        )
    if len(rows) >= 4:
        names.update({"records.json", "notes.json"})
        require(
            strict(read(package / "notes.json", 128))["source"] in LABELS[:2],
            "wrong notes source",
        )
    if len(rows) == 5:
        names.update({"events.jsonl", "runner.pub", "workshop.pub"})
        require(
            read(package / "runner.pub").strip()
            == read(home / "keys/runner.pub").strip()
            and read(package / "workshop.pub").strip()
            == read(root / "approval/online.pub").strip()
            and read(package / "workshop.pub").strip()
            != read(root / "approval/workshop.pub").strip(),
            "untrusted event source",
        )
        checked(gitfab, "verify", "--keys", package, package / "events.jsonl")
        events = {i: bytearray() for i in LABELS[:4]}
        for line in read(package / "events.jsonl").splitlines(keepends=True):
            event = strict(line)
            require(
                event["schema_version"] == "gitfab.memory.v1"
                and event["project"] in events,
                "unexpected ledger entry",
            )
            events[event["project"]].extend(line)
        require(
            all(sha(events[p["id"]]) == p["events"] for p in rows[:4]),
            "wrong ledger stream",
        )
    require({x.name for x in package.iterdir()} == names, "unexpected package path")
    return names


def derive(seed, prior, plan, root, package, names):
    changes = plan["changes"]
    before = prior.get("changes", [])
    require(changes[: len(before)] == before, "cannot replace an accepted history")
    rows = plan["targets"]
    config = copy.deepcopy(seed)
    projects = {p["id"]: p for p in config["projects"]}
    for row in rows:
        p = projects[row["id"]]
        p.update(
            previous_sha=p["sha"],
            revision=row["revision"],
            stage=row["stage"],
            sha=row["sha"],
            tag=row["tag"],
            image=row["image"],
            run=row["run"],
        )
    config.update(changes=changes, seed=sha(encode(seed)))
    bodies = {}
    for name, original in seed["inputs"].items():
        require(
            name
            in ("doc.md", "records.json", "runner.pub", "workshop.pub", "events.jsonl"),
            "unexpected input",
        )
        body = read((package if name in names else root) / name)
        require(name in names or sha(body) == original, "changed original snapshot")
        bodies[name] = body
    config["inputs"] = {k: sha(v) for k, v in bodies.items()}
    if len(rows) >= 3:
        config.update(doc_commit=rows[2]["tag_commit"])
    if len(rows) >= 4:
        source = strict(read(package / "notes.json"))["source"]
        data = rows[LABELS.index(source)]
        config.update(
            notes_source=source,
            notes_tag=data["version"],
            notes_from=data["from_tag"],
            notes_date=data["date"][:10],
            range=[data["from_tag"], data["version"]],
            merged=True,
            notes_repo=data["repo"],
        )
    if len(rows) == 5:
        config.update(ledger_basis="前四个项目正式任务的签名计量记录")
    if before == changes:
        require(config == prior, "cannot reinterpret the same history")
    for k in ("notes_source", "notes_repo"):
        require(
            k not in prior or prior[k] == config.get(k),
            "cannot replace selected notes source",
        )
    for label, files in [
        (3, ("doc.md",)),
        (4, ("records.json",)),
        (5, ("events.jsonl", "workshop.pub", "runner.pub")),
    ]:
        if any(
            p["id"] == LABELS[label - 1] and p.get("stage") for p in prior["projects"]
        ):
            require(
                all(config["inputs"][k] == prior["inputs"][k] for k in files),
                "cannot change reviewed inputs during a switch",
            )
    return config, bodies


def store(path, data):
    with path.open("xb") as file:
        os.fchmod(file.fileno(), 0o600)
        file.write(data)
        file.flush()
        os.fsync(file.fileno())


def publish(root, config, bodies):
    raw = encode(config)
    code = sha(raw)
    marker = encode({"config": code, "history": sha(encode(config["changes"]))})
    with tempfile.TemporaryDirectory(dir=root, prefix=".activating-") as tmp:
        stage = Path(tmp)
        dest = stage / "ops"
        dest.mkdir(mode=0o700)
        items = dict(bodies, **{"operations.json": raw})
        for key, body in items.items():
            store(dest / key, body)
        store(stage / "selected", marker)
        programs = root / "active"
        programs.mkdir(mode=0o700, exist_ok=True)
        require(not programs.is_symlink(), "linked release directory")
        final = programs / code[7:]
        if not os.path.lexists(final):
            dest.rename(final)
        require(
            not final.is_symlink()
            and all(read(final / k) == b for k, b in items.items()),
            "stored input mismatch",
        )
        os.replace(stage / "selected", root / "selection.json")
        for directory in [final, programs, root]:
            fd = os.open(directory, os.O_RDONLY | os.O_DIRECTORY)
            try:
                os.fsync(fd)
            finally:
                os.close(fd)


def activate(root, home, gitfab, package, expected, *, dry_run=False):
    from operations import check_scope, frozen, matches, probe

    require(
        sha(read(package / "manifest.json")) == expected,
        "not the specified signed delivery",
    )
    checked(gitfab, "check-manifest", "--keys", root / "approval", package)
    plan = strict(read(package / "targets.json", 100_000))
    rows = check_plan(plan)
    with gate(root, write=True):
        seed = strict(read(root / "operations.json"))
        original = check_scope(seed)
        base, prior = selection(root, seed)
        for key in prior["inputs"]:
            frozen(base, prior["inputs"], key)
        names = validate_files(package, rows, root, home, gitfab)
        for p in rows:
            receipts(gitfab, home, p, original[p["id"]], plan["changes"])
        config, inputs = derive(seed, prior, plan, root, package, names)
        for p in check_scope(config).values():
            require(
                matches(p, probe(p)),
                "running service differs from signed configuration",
            )
        checked(gitfab, "check-manifest", "--keys", root / "approval", package)
        require(
            sha(read(package / "manifest.json")) == expected,
            "delivery changed during verification",
        )
        if not dry_run:
            publish(root, config, inputs)
            require(
                selection(root, seed)[1] == config,
                "could not read back active configuration",
            )
        return {
            "count": len(rows),
            "history": plan["history"],
            "activated": not dry_run,
        }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for k in ("home", "runner", "gitfab", "package"):
        parser.add_argument("--" + k, required=True, type=Path)
    parser.add_argument("--manifest", required=True)
    parser.add_argument("--dry-run", action="store_true")
    args = parser.parse_args()
    result = activate(
        args.home.resolve(strict=True),
        args.runner.resolve(strict=True),
        args.gitfab.resolve(strict=True),
        args.package.resolve(strict=True),
        args.manifest,
        dry_run=args.dry_run,
    )
    print(encode(result).decode())


if __name__ == "__main__":
    os.umask(0o077)
    main()
