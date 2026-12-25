#!/usr/bin/env python3
"""Reconcile pinned upstream deliveries offline, preserving the signed DEMO-05 input bytes."""

import argparse
import base64
import io
import os
from pathlib import Path
import stat
import subprocess
import sys
import tarfile
import tempfile

from evidence import uses_lab_identity
from production import DIGEST, SHA
from runner_link import TASK, encode, strict
from setup import sha
from verify_suite import GROUPS, PROJECTS, ledger

UPSTREAM = set(PROJECTS[:4])
FILES = {"archive": "delivery.tar.gz", "index": "handoff.json", "anchors": "matrix-anchors.json"}
FIELDS = {"project", "task", "version", "spec", "snapshot", *FILES}


class Rejected(Exception):
    """Only these fixed messages and validated project/line numbers may reach the console."""


class PendingReceipts(Rejected):
    """A verified, intermediate deployment is ineligible for ledger input."""


def require(value, reason):
    if not value:
        raise Rejected(reason)


def read(path, limit):
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), "rb") as f:
        info = os.fstat(f.fileno())
        require(stat.S_ISREG(info.st_mode) and 0 < info.st_size <= limit, "invalid input file")
        data = f.read(limit + 1)
        require(len(data) == info.st_size, "input changed during read")
        return data


def write(path, data):
    with path.open("xb") as f:
        os.fchmod(f.fileno(), 0o600)
        f.write(data)


def pin(path, digest, limit):
    raw = read(path, limit)
    require(sha(raw) == digest, "input differs from pinned digest")
    return raw


def selection(plan, partial):
    require(
        isinstance(plan, dict) and set(plan) == {"keys", "sources"}
        and isinstance(plan["keys"], dict) and set(plan["keys"]) == {"workshop", "runner"},
        "expected independent workshop and runner key pins",
    )
    rows = plan["sources"]
    require(isinstance(rows, list) and 1 <= len(rows) <= 4, "expected one to four sources")
    for row in rows:
        require(
            isinstance(row, dict) and set(row) == FIELDS
            and row["project"] in UPSTREAM and TASK.fullmatch(row["task"])
            and type(row["version"]) is int and 0 < row["version"] <= 5000
            and isinstance(row["snapshot"], str) and row["snapshot"]
            and all(DIGEST.fullmatch(row[key]) for key in ("spec", *FILES)),
            "invalid upstream selection",
        )
    for key in ("project", "task", "archive"):
        require(len({r[key] for r in rows}) == len(rows), "repeated " + key)
    missing = sorted(UPSTREAM - {r["project"] for r in rows})
    require(not missing or partial, "missing upstream: " + ", ".join(missing))
    require(missing or not partial, "omit --allow-partial for all four upstreams")
    return sorted(rows, key=lambda row: row["project"]), missing


def checked(operation, *cmd):
    result = subprocess.run(
        cmd, stdin=subprocess.DEVNULL, capture_output=True, timeout=60, check=False,
        env={"PATH": os.environ["PATH"]},
    )
    require(result.returncode == 0, operation + " failed")
    obj = strict(result.stdout)
    require(obj["ok"] is True, operation + " rejected input")
    return obj


def contents(data):
    # Called only after gitfab-platform verified the full, bounded archive. Never extract to disk.
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as archive:
        def one(name):
            members = [m for m in archive if m.name == name]
            require(len(members) == 1 and members[0].isfile() and members[0].size <= 4_000_000,
                    "missing, duplicated or oversized archive member")
            return archive.extractfile(members[0]).read()

        return strict(one("task.json"))["run"], strict(one("ledger.json")), one("events.jsonl")


def bind(row, run, report, index, anchors):
    src, spec, review = run["input"], run["spec"], run["review"]
    require(
        run["mode"] == report["mode"] == "live" and run["stage"] == report["stage"]
        and run["stage"] in ("complete", "rolled_back")
        and run["id"] == report["run"] == row["task"]
        and run["project"]["id"] == src["project"] == report["project"] == row["project"]
        and run["project"].get("production") and src["matrix"] is True
        and type(run["version"]) is int and run["version"] == index["revision"] == row["version"]
        and spec["digest"] == index["spec"] == review["spec_digest"] == row["spec"]
        and index["bundle_digest"] == row["archive"],
        "unselected task, revision or Spec",
    )
    require(
        not uses_lab_identity(run) and src["room"] == anchors["room"]
        and src["root"] == anchors["root"]["event_id"] and spec["approval_event"]
        and spec["approval_event"] == anchors["approval"]["event_id"]
        and src["sender"] == spec["approved_by"] == anchors["root"]["sender"]
        and src["sender"] == anchors["approval"]["sender"],
        "unrelated approval",
    )
    require(
        review["verdict"] == "approve" and index["pr"] == run["build"]["pr"]
        and SHA.fullmatch(report["sha"]) and review["sha"] == report["sha"],
        "review or restored deployment mismatch",
    )
    # The verifier omits "restored" until it has authenticated a restoration.
    # Neither intermediate state can contribute events, even in partial mode.
    rollback, restored = report["rollback"], report.get("restored")
    label = f'{row["project"]} v{row["version"]}'
    if run["stage"] == "complete" and rollback is None and restored is None:
        raise PendingReceipts(label + " (rollback and restore)")
    require(isinstance(rollback, dict) and rollback.get("healthy") is True, "rollback deployment mismatch")
    if run["stage"] == "rolled_back" and restored is None:
        raise PendingReceipts(label + " (restore)")
    require(
        run["stage"] == "complete" and isinstance(restored, dict) and restored.get("healthy") is True
        and restored["sha"] == report["sha"] and restored["image"] == report["image"]
        and restored["tag"] == report["version"],
        "restored deployment mismatch",
    )


def memory(row, events, seen):
    rows, lines = [], []
    task, approved, specs = None, False, set()
    for number, line in enumerate(events.splitlines(keepends=True), 1):
        event = strict(line)
        where = f"{row['project']} events line {number}"
        if event["schema_version"] == "gitfab.identity.v1":
            require(task is None, where + ": missing memory")
            continue
        if event["schema_version"] == "gitfab.task.v1":
            require(
                task is None and event["task_id"] == row["task"]
                and event["project_id"] == row["project"]
                and event["event_id"] == f"{row['task']}-{len(rows) + 1}"
                and event["signature"]["key_id"] == "workshop",
                where + ": missing memory or unrelated task",
            )
            task = event
            continue
        require(
            line.endswith(b"\n") and event["schema_version"] == "gitfab.memory.v1"
            and event["signature"]["key_id"] == "workshop" and type(event["token_delta"]) is int
            and event["task_id"] == row["task"] and event["project"] == row["project"]
            and task is not None and task["spec_ref"] == event["spec"] and DIGEST.fullmatch(event["spec"]),
            where + ": invalid or unrelated memory",
        )
        ident = event["event_id"]
        if ident in seen:
            raise Rejected(where + ": repeated event, first at " + seen[ident])
        require(ident == f"{row['task']}-{len(rows) + 1}-memory", where + ": wrong revision")
        # Platform check verified these pairs against the state at each revision.
        action, digest = event["action"], event["spec"]
        if not rows:
            require(action == "task_created", where + ": missing initial Spec")
        elif action == "spec_revised":
            require(not approved and digest not in specs, where + ": invalid Spec revision")
        else:
            require(digest == rows[-1]["spec"], where + ": unexpected Spec change")
        specs.add(digest)
        require(type(task["spec_revision"]) is int and task["spec_revision"] == len(specs),
                where + ": wrong Spec revision")
        if action == "spec_approved":
            require(not approved and digest == row["spec"], where + ": wrong Spec approval")
            approved = True
        task = None
        seen[ident] = where
        rows.append(event)
        lines.append(line)
    require(task is None and len(rows) == row["version"], "missing or replayed revisions")
    require(approved, "missing Spec approval")
    return rows, b"".join(lines)


def source(args, row, work, keys, seen):
    snapshot = args.manifest.parent / row["snapshot"]
    folder = work / row["project"]
    folder.mkdir()
    raw = {}
    for key, name in FILES.items():
        raw[key] = pin(snapshot / name, row[key], 64 * 1024 * 1024 if key == "archive" else 4_000_000)
        write(folder / name, raw[key])
    report = checked(
        row["project"] + " platform check", args.platform, "check", folder / FILES["archive"],
        "--index", folder / FILES["index"], "--keys", keys, "--anchors", folder / FILES["anchors"],
    )
    run, summary, events = contents(raw["archive"])
    index = strict(raw["index"])
    bind(row, run, report, index, strict(raw["anchors"]))
    records, data = memory(row, events, seen)
    totals = ledger(records)
    require(
        summary["ledger_digest"] == report["ledger_digest"]
        and encode(summary["token_total"]) == encode(report["tokens"]) == encode(totals["total"]),
        "workshop ledger mismatch",
    )
    for group in GROUPS:
        key = "by_" + group
        require(encode(totals[key]) == encode(summary[key]), "workshop mismatch by " + group)
    receipt = {k: row[k] for k in FIELDS - {"snapshot"}}
    receipt.update(sha=report["sha"], release=report["version"], image=report["image"],
                   pr_digest=sha(index["pr"].encode()), hash=sha(data), rows=len(records),
                   units=totals["total"])
    return records, data, receipt


def reconcile(args, work, output):
    plan = strict(read(args.manifest, 100_000))
    selected, missing = selection(plan, args.allow_partial)
    keys = work / "keys"
    keys.mkdir()
    trusted = {}
    for role in ("workshop", "runner"):
        name = role + ".pub"
        raw = pin(args.keys / name, plan["keys"][role], 256)
        trusted[role] = base64.b64decode(raw.strip(), validate=True)
        require(len(trusted[role]) == 32, "invalid public key")
        write(keys / name, raw)
        if role == "workshop":
            write(output / name, raw)
    require(trusted["workshop"] != trusted["runner"], "independent keys required")

    rows, data, sources, seen = [], bytearray(), [], {}
    pending = []
    for row in selected:
        try:
            records, piece, receipt = source(args, row, work, keys, seen)
        except PendingReceipts as exc:
            pending.append(str(exc))
            continue
        rows.extend(records)
        data.extend(piece)
        sources.append(receipt)
        require(len(data) <= 1_000_000 and len(rows) <= 5000, "ledger input exceeds limit")

    if pending:
        raise Rejected("pending receipts: " + ", ".join(pending))
    events = output / "events.jsonl"
    write(events, data)
    verified = checked("gitfab verify", args.gitfab, "verify", "--keys", keys, events)
    require(
        encode(verified["events"]) == encode(verified["signed"]) == encode(len(rows))
        and verified["failures"] == [],
        "not all memory events are signed",
    )
    result = checked("ledger", args.ledger, "--keys", keys, events)
    expected = dict(ledger(rows), ok=True, duplicates=0)
    for key, value in expected.items():
        require(encode(result[key]) == encode(value), "ledger mismatch: " + key)
    require(events.read_bytes() == data, "ledger input changed")
    dimensions = {}
    for group in GROUPS:
        sums = expected["by_" + group]
        dimensions[group] = dict(groups=len(sums), total=sum(sums.values()))
    audit = dict(ok=True, events=len(rows), duplicates=0, total=expected["total"], dimensions=dimensions)
    report = dict(ok=not missing, scope="partial" if missing else "complete", remaining=missing,
                  sources=sources, source_sha=sha(data), keys=plan["keys"], expected=audit)
    write(output / "expected.json", encode(audit))
    write(output / "report.json", encode(report) + b"\n")
    return report


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    for name in ("manifest", "keys", "out"):
        parser.add_argument("--" + name, type=Path, required=True)
    for name in ("platform", "gitfab", "ledger"):
        parser.add_argument("--" + name, required=True)
    parser.add_argument("--allow-partial", action="store_true",
                        help="offline qualification of a proper subset only (exit 3)")
    args = parser.parse_args(argv)
    try:
        require(not os.path.lexists(args.out), "output must be new")
        with tempfile.TemporaryDirectory(dir=args.out.parent) as temp:
            work = Path(temp)
            output = work / "input"
            output.mkdir(mode=0o700)
            report = reconcile(args, work, output)
            require(not os.path.lexists(args.out), "output must be new")
            output.rename(args.out)
    except Rejected as exc:
        print("ledger input rejected:", exc, file=sys.stderr)
        return 1
    except (
        OSError, KeyError, TypeError, ValueError, AttributeError, RecursionError,
        subprocess.SubprocessError, tarfile.TarError, EOFError,
    ):
        print("ledger input rejected: invalid evidence, file or verifier", file=sys.stderr)
        return 1
    status = {k: report[k] for k in ("ok", "scope", "remaining", "source_sha")}
    status.update({k: report["expected"][k] for k in ("events", "duplicates", "total", "dimensions")})
    print(encode(status).decode())
    return 0 if report["ok"] else 3


if __name__ == "__main__":
    sys.exit(main())
