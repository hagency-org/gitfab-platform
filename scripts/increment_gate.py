"""Run the same trusted acceptance program on a protected baseline and a reviewed change."""

import json
import re
import tempfile
from pathlib import Path

from setup import REPO, sha

from production import DIGEST, SHA, fingerprint, require, validate_report, verify

CONDITIONS = ["behavior", "limits"]
SCHEMA = "gitfab.increment.v1"


def inputs(ident):
    require(re.fullmatch(r"DEMO-0[1-5]", ident), "unknown increment")
    folder = REPO / "acceptance" / "increments"
    head = (folder / "http.inc").read_bytes() if ident in ("DEMO-01", "DEMO-02", "DEMO-03") else b""
    spec = (folder / (ident + ".md")).read_bytes()
    code = head + (folder / (ident + ".inc")).read_bytes()
    require(
        spec.startswith(f"# {ident} · ".encode()) and 0 < len(code) <= 32_000,
        "inconsistent acceptance program",
    )
    return {"milestones/increment.md": spec, "tests/increment.rs": code}


def digest(ident):
    data = inputs(ident)
    return sha(
        SCHEMA.encode() + b"\0" + data["milestones/increment.md"] + b"\0" + data["tests/increment.rs"]
    )


def probe(files, project, commit, image, runner=None):
    from project_ci import export_files, run_command

    verify(files, project)
    require(SHA.fullmatch(commit) and DIGEST.fullmatch(image), "invalid runner binding")
    ident = project["id"]
    extra = inputs(ident)
    require(not set(extra) & set(files), "acceptance path collision")
    with tempfile.TemporaryDirectory(prefix="gitfab-increment-") as tmp:
        tree = Path(tmp) / "work"
        export_files({**files, **extra}, tree)
        code, out, logs = (runner or run_command)(image, tree, ["increment"])
    log = logs + b"\n" + out
    result = {
        "project": ident,
        "sha": commit,
        "source": fingerprint(files, protected_only=False),
        "image": image,
        "gate": digest(ident),
        "exit_code": code,
        "log_digest": sha(log),
        "verdict": "failed",
    }
    if out:
        raw = json.loads(out)
        require(raw.get("id") == "increment" and len(raw["items"]) == 2, "bad increment report")
        items = raw["items"]
        require(
            [r["key"] for r in items] == CONDITIONS
            and all(r["source"] == "tests/increment.rs" and r["test"] for r in items),
            "unbound change criteria",
        )
        if code == 0:
            require(
                b"2 passed; 0 failed;" in logs and b"GITFAB_BEFORE:" not in logs,
                "inconsistent test rerun",
            )
            validate_report(raw, "increment", CONDITIONS)
            result["verdict"] = "passed"
        elif (
            all(r["verdict"] == "fail" and "GITFAB_BEFORE: " in r["detail"] for r in items)
            and logs.count(b"GITFAB_BEFORE: ") == 2
            and b"0 passed; 2 failed;" in logs
        ):
            result["verdict"] = "missing"
        # Never return raw compiler output, stack traces or file paths.
        result["items"] = [{k: r[k] for k in ("key", "test", "source", "verdict")} for r in items]
    return result, log


def validate_probe(report, project, image, commit, expected, source=None):
    ident = project["id"]
    valid = expected == "passed"
    require(
        isinstance(report, dict)
        and report.get("verdict") == expected
        and report.get("project") == ident
        and report.get("sha") == commit
        and report.get("gate") == digest(ident)
        and report.get("image") == image
        and DIGEST.fullmatch(report.get("source", ""))
        and (not source or report["source"] == source)
        and DIGEST.fullmatch(report.get("log_digest", ""))
        and type(report.get("exit_code")) is int
        and report["exit_code"] == (0 if valid else 1),
        "incorrect change test or source",
    )
    rows = report.get("items")
    require(
        isinstance(rows, list)
        and len(rows) == len(CONDITIONS)
        and all(
            isinstance(item, dict)
            and item.get("key") == key
            and item.get("source") == "tests/increment.rs"
            and item.get("verdict") == ("pass" if valid else "fail")
            and re.fullmatch("[a-z_][a-z0-9_]*", item.get("test", ""))
            for key, item in zip(CONDITIONS, rows)
        ),
        "unbound change test",
    )
    return [r["test"] for r in rows]


def validate(receipt, project):
    phase = receipt.get("increment")
    require(
        isinstance(phase, dict)
        and phase.get("schema") == SCHEMA
        and phase.get("spec") == receipt["spec_digest"]
        and receipt["spec_digest"]
        and receipt["sha"] != project["baseline"],
        "incorrect approved change",
    )
    old = validate_probe(phase.get("before"), project, receipt["image"], project["baseline"], "missing")
    new = validate_probe(
        phase.get("after"),
        project,
        receipt["image"],
        receipt["sha"],
        "passed",
        receipt["source_digest"],
    )
    require(
        old == new and phase["before"]["source"] != phase["after"]["source"],
        "test changed or no increment",
    )


def run_pair(receipt, project, before, after, runner=None):
    image = receipt["image"]
    old, baseline_log = probe(before, project, project["baseline"], image, runner)
    validate_probe(old, project, image, project["baseline"], "missing")
    new, change_log = probe(after, project, receipt["sha"], image, runner)
    receipt["increment"] = {
        "schema": SCHEMA,
        "spec": receipt["spec_digest"],
        "before": old,
        "after": new,
    }
    if new["verdict"] != "passed":
        receipt.update(verified=False, exit_code=new["exit_code"] or 1)
    else:
        validate(receipt, project)
    return b"\n--- before ---\n" + baseline_log + b"\n--- after ---\n" + change_log
