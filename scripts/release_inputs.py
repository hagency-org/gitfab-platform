#!/usr/bin/env python3
"""Prepare signed read-only business inputs from a verified GitFab promotion.

Run on the operator's machine. --expected is the digest returned by the private
portal's --materialize operation over the authenticated admin connection.
Repositories must already contain the fetched release tags. Never checkout,
fetch, invoke a project's tools, or read files from an uncommitted worktree.
"""

import argparse
import datetime as dt
import os
import re
import subprocess
from pathlib import Path

from runner_link import TASK, encode, private, strict
from setup import sha

from production import DIGEST, SHA, SLUG, git, require

LABELS = tuple(f"DEMO-0{i}" for i in range(1, 6))
TAG = re.compile(r"v[0-9]+\.[0-9]+\.[0-9]+")
STEPS = ("released", "rolled_back", "restored")


def read(path, limit=4_000_000):
    private(path)
    require(0 < path.stat().st_size <= limit, "unexpected materialized input size")
    return path.read_bytes()


def check_plan(plan):
    changes = plan["changes"]
    rows = plan["targets"]
    require(
        plan["schema"] == "gitfab.targets.v1"
        and isinstance(changes, list)
        and isinstance(rows, list)
        and 1 <= len(changes) <= 15
        and 1 <= len(rows) <= 5
        and plan["history"] == sha(encode(changes)),
        "invalid selection history",
    )
    index = {}
    for change in changes:
        key = change["project"]
        if key not in index:
            require(
                len(index) < 5
                and key == LABELS[len(index)]
                and not any(h[-1]["state"] == "rolled_back" for h in index.values()),
                "out of order delivery",
            )
            index[key] = []
        history = index[key]
        require(
            len(history) < len(STEPS)
            and change["state"] == STEPS[len(history)]
            and type(change["revision"]) is int
            and change["revision"] > 0
            and (
                not history
                or (
                    change["revision"] > history[-1]["revision"]
                    and history[-1]["run"] == change["run"]
                )
            )
            and DIGEST.fullmatch(change["digest"])
            and TASK.fullmatch(change["run"])
            and SHA.fullmatch(change["active"])
            and change["receipt"],
            "invalid transition",
        )
        history.append(change)
    require(
        list(index) == [p["id"] for p in rows]
        and len({p["run"] for p in rows}) == len(rows),
        "incomplete target list",
    )
    for p in rows:
        history = index[p["id"]]
        last = history[-1]
        require(
            p["backend"] in ("github", "gitcode")
            and SLUG.fullmatch(p["repo"])
            and p["stage"] == last["state"]
            and p["revision"] == last["revision"]
            and type(p["revision"]) is int
            and p["archive"] == last["digest"]
            and p["run"] == last["run"]
            and p["receipt"] == history[0]["receipt"]
            and p["release_id"] == last["receipt"]
            and p["sha"] == last["active"]
            and p["tag_commit"] == history[0]["active"]
            and SHA.fullmatch(p["from_commit"])
            and p["from_commit"] != p["tag_commit"]
            and TAG.fullmatch(p["version"])
            and TAG.fullmatch(p["from_tag"])
            and p["version"] != p["from_tag"]
            and DIGEST.fullmatch(p["image"])
            and DIGEST.fullmatch(p["events"])
            and DIGEST.fullmatch(p["proposal"]),
            "wrong active release",
        )
        for event in history:
            key = "from_commit" if event["state"] == "rolled_back" else "tag_commit"
            require(event["active"] == p[key], "wrong rollback commit")
        require(
            p["tag"] == p["from_tag" if p["stage"] == "rolled_back" else "version"],
            "wrong rollback tag",
        )
        require(
            dt.datetime.fromisoformat(p["date"].replace("Z", "+00:00")).tzinfo
            is not None,
            "unknown publication date",
        )
    return rows


def approved(directory, expected):
    raw = read(directory / "targets.json", 100_000)
    require(sha(raw) == expected, "target list differs from verified private export")
    plan = strict(raw)
    check_plan(plan)
    return plan


def resolve(path, tag, commit):
    require(
        TAG.fullmatch(tag) and SHA.fullmatch(commit),
        "expected complete release identity",
    )
    obj = git(path, "rev-parse", "--verify", "refs/tags/" + tag + "^{commit}")
    require(obj == (commit + "\n").encode(), "release tag differs from approved commit")


def document(path, p):
    commit = p["tag_commit"]
    resolve(path, p["version"], commit)
    entry = commit + ":specs/next.md"
    size = int(git(path, "cat-file", "-s", entry))
    require(0 < size <= 8192, "document exceeds limit")
    raw = git(path, "cat-file", "blob", entry)
    require(sha(raw) == p["proposal"] and len(raw) == size, "wrong reviewed document")
    return raw


def clean(value, n):
    require(
        0 < len(value) <= n
        and value.isprintable()
        and not re.search(r"[\w.+-]+@[\w.-]+\.\w+", value)
        and not re.search(
            r"(?:https?://\S+@|gh[pousr]_|github_pat_|-----BEGIN |Bearer )",
            value,
            re.IGNORECASE,
        ),
        "commit metadata needs private review",
    )
    # Markdown is downloaded, never interpreted by the console.
    return re.sub(r"([\\<>`*\[\]_])", r"\\\1", value)


def records(path, p):
    start, stop = p["from_commit"], p["tag_commit"]
    resolve(path, p["from_tag"], start)
    resolve(path, p["version"], stop)
    git(path, "merge-base", "--is-ancestor", start, stop)
    require(
        git(path, "rev-parse", "--is-shallow-repository").strip() == b"false",
        "complete tag history required",
    )
    revs = (
        git(
            path,
            "rev-list",
            "--topo-order",
            "--reverse",
            "--max-count=501",
            start + ".." + stop,
        )
        .decode()
        .splitlines()
    )
    require(0 < len(revs) <= 500 and revs[-1] == stop, "empty or oversized range")
    result = []
    for rev in revs:
        require(SHA.fullmatch(rev), "invalid commit")
        meta = git(
            path,
            "log",
            "--no-show-signature",
            "--no-notes",
            "-1",
            "--format=%s%x00%an",
            rev,
        )
        title, author = meta.decode().removesuffix("\n").split("\0")
        result.append(
            {
                "id": rev,
                "kind": "commit",
                "ref": rev[:12],
                "title": clean(title, 360),
                "author": clean(author, 100),
                "labels": [],
            }
        )
    return encode(result)


def ledger_inputs(directory, rows):
    """Preserve approved signed bytes. Only the first four distinct streams may be used."""
    lines, seen = [], set()
    require(len(rows) == 5, "ledger must be enabled by the fifth result")
    for p in rows[:4]:
        raw = read(directory / (p["id"] + ".jsonl"))
        require(
            sha(raw) == p["events"] and raw.endswith(b"\n"),
            "missing approved accounting input",
        )
        for line in raw.splitlines(keepends=True):
            record = strict(line)
            require(
                record["schema_version"] == "gitfab.memory.v1"
                and record["task_id"] == p["run"]
                and record["project"] == p["id"]
                and record["event_id"] not in seen
                and type(record["token_delta"]) is int,
                "misattributed or repeated memory",
            )
            lines.append(line)
            seen.add(record["event_id"])
    require(0 < len(lines) <= 5000, "unexpected event count")
    return b"".join(lines)


def checked(*args):
    run = subprocess.run(
        args, stdin=subprocess.DEVNULL, capture_output=True, timeout=60, check=False
    )
    require(run.returncode == 0, "signature or evidence check failed")


def prepare(directory, expected, repos, source, output):
    require(source in LABELS[:2], "unapproved source")
    plan = approved(directory, expected)
    rows = plan["targets"]
    files = {"targets.json": read(directory / "targets.json")}
    require(sha(files["targets.json"]) == expected, "changed plan")
    if len(rows) >= 3:
        files["doc.md"] = document(repos / LABELS[2], rows[2])
    if len(rows) >= 4:
        source_row = rows[LABELS.index(source)]
        files["records.json"] = records(repos / source, source_row)
        files["notes.json"] = encode({"source": source})
    if len(rows) == 5:
        files["events.jsonl"] = ledger_inputs(directory, rows)
        for name in ("workshop.pub", "runner.pub"):
            files[name] = read(directory / name, 256)
    output.mkdir(mode=0o700)
    for name, raw in files.items():
        with (output / name).open("xb") as dest:
            os.fchmod(dest.fileno(), 0o600)
            dest.write(raw)
    return plan


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--materialized", required=True, type=Path)
    parser.add_argument("--expected", required=True)
    parser.add_argument("--repos", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--source", choices=LABELS[:2], default=LABELS[0])
    parser.add_argument("--board-key", required=True, type=Path)
    parser.add_argument("--gitfab", required=True, type=Path)
    args = parser.parse_args()
    output = args.output.absolute()
    gitfab = args.gitfab.resolve(strict=True)
    signer = private(args.board_key.absolute())
    plan = prepare(
        args.materialized.absolute(),
        args.expected,
        args.repos.resolve(strict=True),
        args.source,
        output,
    )
    if (output / "events.jsonl").exists():
        checked(gitfab, "verify", "--keys", output, output / "events.jsonl")
    checked(gitfab, "manifest", "--workshop-key", signer, output)
    checked(gitfab, "check-manifest", "--keys", signer.parent, output)
    print(
        encode(
            {
                "history": plan["history"],
                "count": len(plan["targets"]),
                "manifest": sha(read(output / "manifest.json")),
            }
        ).decode()
    )


if __name__ == "__main__":
    os.umask(0o077)
    main()
