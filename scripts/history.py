"""Attest the committed Git journal prefix at every observed revision, without exporting other tasks."""

import hashlib
import json
import os
import re
import subprocess
from setup import sha

FILES = ("events.jsonl", "context.jsonl")
OID = r"[a-f0-9]{40}"


def require(value, reason):
    if not value:
        raise ValueError(reason)


def cases(evidence):
    for row in json.loads((evidence / "index.json").read_bytes()):
        require(re.fullmatch(r"ac-[a-f0-9-]{36}", row["acceptance_run_id"]), "unexpected case ID")
        case = evidence / row["acceptance_run_id"]
        for ident, folder in [(row["run"], case), (row["rollback_run"], case / "rollback")]:
            require(re.fullmatch(r"gf-[a-f0-9]{20}", ident), "unexpected task ID")
            yield ident, folder


def git(folder, *args, data=None):
    result = subprocess.run(
        ["git", "-C", folder, *args],
        input=data,
        capture_output=True,
        env=dict(os.environ, GIT_OPTIONAL_LOCKS="0"),
        timeout=90,
    )
    require(result.returncode == 0, "cannot read Git journal")
    return result.stdout.decode("ascii")


def capture(memory, evidence):
    head = git(memory, "rev-parse", "HEAD").strip()
    require(re.fullmatch(OID, head), "expected SHA-1 Git object IDs")
    result = {"schema": "gitfab.journal-observations.v1", "head": head, "runs": {}}
    objects = set()
    for ident, folder in cases(evidence):
        entries = []
        raw = git(
            memory,
            "log",
            "--reverse",
            "--no-abbrev",
            "--raw",
            "--no-renames",
            "--format=C %H",
            head,
            "--",
            ident + "/",
        )
        for line in raw.splitlines():
            if not line:
                continue
            if line.startswith("C "):
                entries.append({"commit": line[2:]})
                continue
            attrs, file = line.split("\t", 1)
            parent, name = file.split("/", 1)
            before, after, old, new, operation = attrs.split()
            require(
                parent == ident
                and name in FILES
                and name not in entries[-1]
                and before in (":000000", ":100644")
                and after == "100644"
                and operation in ("A", "M")
                and re.fullmatch(OID, new),
                "unexpected change in journal",
            )
            previous = entries[-2][name]["object"] if len(entries) > 1 else "0" * 40
            require(old == previous, "journal history has a gap")
            objects.add(new)
            entries[-1][name] = {"object": new}
        require(entries, "no Git journal for task")
        for name in FILES:
            local = memory / ident / name
            require(
                not local.is_symlink() and local.read_bytes() == (folder / name).read_bytes(),
                "journal differs from evidence",
            )
        result["runs"][ident] = entries
    data = ("\n".join(sorted(objects)) + "\n").encode()
    info = git(memory, "cat-file", "--batch-check=%(objectname) %(objecttype) %(objectsize)", data=data)
    sizes = {}
    for line in info.splitlines():
        oid, kind, size = line.split()
        require(kind == "blob", "unexpected Git object type")
        sizes[oid] = int(size)
    for ident, folder in cases(evidence):
        for name in FILES:
            content = (folder / name).read_bytes()
            for entry in result["runs"][ident]:
                item = entry[name]
                end = sizes[item["object"]]
                item.update(bytes=end, sha256=sha(content[:end]))
    verify_history(result, evidence)
    return result


def verify_history(record, evidence):
    require(
        record["schema"] == "gitfab.journal-observations.v1" and re.fullmatch(OID, record["head"]),
        "unexpected journal observation",
    )
    projects = dict(cases(evidence))
    require(set(projects) == set(record["runs"]), "journal task list differs")
    count = 0
    for ident, folder in projects.items():
        entries = record["runs"][ident]
        require(
            entries and len({item["commit"] for item in entries}) == len(entries),
            "empty or reused revision",
        )
        for name in FILES:
            full = (folder / name).read_bytes()
            previous = 0
            for entry in entries:
                item = entry[name]
                end = item["bytes"]
                require(
                    re.fullmatch(OID, entry["commit"])
                    and type(end) is int
                    and previous < end <= len(full)
                    and full[end - 1 : end] == b"\n",
                    "invalid Git journal boundary",
                )
                prefix = full[:end]
                git_hash = hashlib.sha1(f"blob {end}\0".encode() + prefix).hexdigest()
                require(
                    git_hash == item["object"] and sha(prefix) == item["sha256"],
                    "journal prefix differs",
                )
                previous = end
            require(previous == len(full), "journal incomplete")
        count += len(entries)
    return count
