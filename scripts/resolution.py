"""Three-way source integration for a pinned production review. No checkout or merge drivers."""

import re
import subprocess
import tempfile
from pathlib import Path

from production import DIGEST, EDITABLE, SHA, git, require, snapshot, verify

MARKERS = re.compile(r"(?m)^(?:<{7}|>{7}|\|{7}|={7})(?:\s|$)")


def _sources(code, project, commit):
    files = snapshot(code, commit)
    verify(files, project)
    view = {}
    for name in sorted(EDITABLE & files.keys()):
        value = files[name].decode()
        require(
            len(files[name]) <= 100_000 and "\0" not in value and "\r" not in value
            and not MARKERS.search(value),
            "unsupported conflict input",
        )
        view[name] = value
    main, marker, tests = view["src/main.rs"].partition("#[cfg(test)]")
    view["src/main.rs"] = main
    return view, marker + tests


def _combine(ours, common, theirs):
    # Only data files under a private directory, never project-specific filters or hooks.
    with tempfile.TemporaryDirectory() as tmp:
        for name, value in (("current", ours), ("common", common), ("target", theirs)):
            (Path(tmp) / name).write_bytes(value.encode())
        result = subprocess.run(
            ["git", "-c", "core.hooksPath=/dev/null", "merge-file", "--diff3", "--stdout",
             "-L", "candidate", "-L", "base", "-L", "target", "current", "common", "target"],
            cwd=tmp, timeout=15, capture_output=True, check=False,
        )
        merged = result.stdout.decode()
        require(0 <= result.returncode <= 127 and len(result.stdout) <= 100_000,
                "unsupported conflict size")
        require(bool(MARKERS.search(merged)) == bool(result.returncode), "ambiguous merge")
        return merged, bool(result.returncode)


def _prepare(code, project, head, target, spec):
    baseline = project["baseline"]
    require(all(SHA.fullmatch(c) for c in (head, target, baseline)) and DIGEST.fullmatch(spec),
            "invalid integration binding")
    for tip in (head, target):
        git(code, "merge-base", "--is-ancestor", baseline, tip)
    bases = git(code, "merge-base", "--all", head, target).decode().split()
    require(len(bases) == 1, "ambiguous merge base")
    common = bases[0]
    if common == target:
        return None, None
    require(common != head, "candidate has already entered target history")
    views = [_sources(code, project, commit) for commit in (baseline, common, head, target)]
    require(len({tests for _, tests in views}) == 1, "changes to original tests require a new pin")
    _, ancestor, before, after = (view for view, _ in views)
    require(ancestor.keys() <= before.keys() and ancestor.keys() <= after.keys(),
            "source deletion requires a new pin")
    result = dict(before)
    conflicts, incoming = [], []
    for name, right in after.items():
        base = ancestor.get(name, "")
        left = before.get(name, "")
        if right in (base, left):
            continue
        if left == base:
            result[name] = right
            incoming.append(name)
        else:
            result[name], unresolved = _combine(left, base, right)
            (conflicts if unresolved else incoming).append(name)
    return {
        "common": common, "head": head, "target": target, "spec_digest": spec,
        "incoming": incoming, "conflicts": conflicts,
    }, result


def plan(code, project, head, target, spec):
    return _prepare(code, project, head, target, spec)[0]


def preview(code, project, record, spec):
    require(git(code, "rev-parse", "HEAD").decode().strip() == record["head"], "stale candidate")
    expected, view = _prepare(code, project, record["head"], record["target"], spec)
    require(record == expected, "integration record changed")
    return view


def validate(view, result, record):
    require(set(result) == set(view), "unexpected integration paths")
    for name, previous in view.items():
        text = result[name]
        require(text.strip() and not MARKERS.search(text), "unresolved conflict")
        require((text != previous) == (name in record["conflicts"]), "unexpected resolution")


def commit(invoke, record, title):
    tree = invoke("write-tree").decode().strip()
    revision = invoke("commit-tree", tree, "-p", record["head"], "-p", record["target"],
                      "-m", title).decode().strip()
    require(SHA.fullmatch(revision), "bad integration commit")
    invoke("update-ref", "HEAD", revision, record["head"])


def binding(record, parent, spec, baseline):
    """Validate the shape at the runner boundary. The controller recomputes the merge itself."""
    require(set(record) == {"common", "head", "target", "spec_digest", "conflicts", "incoming"}
            and record["head"] == parent and record["spec_digest"] == spec
            and all(SHA.fullmatch(c) for c in (record["head"], record["target"], record["common"]))
            and len({record["common"], record["head"], record["target"]}) == 3
            and baseline not in (parent, record["target"]), "wrong integration provenance")
    for key in ("conflicts", "incoming"):
        names = record[key]
        require(names == sorted(set(names)) and set(names) <= EDITABLE, "wrong integration paths")
    require(not set(record["conflicts"]).intersection(record["incoming"]), "ambiguous integration")
    return record["target"]


def check_result(code, project, record, revision, spec):
    expected, view = _prepare(code, project, record["head"], record["target"], spec)
    require(expected == record, "changed integration decision")
    result, tests = _sources(code, project, revision)
    require(tests == _sources(code, project, record["head"])[1], "original tests changed")
    validate(view, result, record)
    require(git(code, "show", "-s", "--format=%P", revision).decode().split()
            == [record["head"], record["target"]], "wrong integration parents")
