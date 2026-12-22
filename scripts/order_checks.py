"""Evaluate the exact approved milestone against trusted, isolated receipt tests."""

import json
import os
import shutil
import subprocess
import tempfile
from pathlib import Path

from setup import REPO, sha


class OrderError(ValueError):
    """A safe diagnostic code that can be surfaced without a raw prompt or credentials."""


def toolchain():
    program = shutil.which(os.environ.get("AGENT_SPEC_BIN", "agent-spec"))
    if not program:
        raise OrderError("agent_spec_missing")
    program = str(Path(program).resolve(strict=True))
    out = subprocess.run([program, "--version"], capture_output=True, timeout=10, check=False)
    if out.returncode or out.stdout.strip() != b"agent-spec 2.0.0":
        raise OrderError("agent_spec_missing")
    return program


def verify(run, report, commit, output):
    """Never use the proposed tree as Cargo's cwd or as the source of test code."""
    cli = toolchain()
    spec = run["spec"]
    order = run["order"]
    project = run["project"]
    ui = order["ui"]
    expected = {
        "spec": spec,
        "task_id": run["id"],
        "round": run["round"],
        "project": project["id"],
        "cases_digest": project["tests_digest"],
        "implementer": order["agents"]["implementer"],
        "human": run["input"]["sender"],
        "room": run["input"]["room"],
        "sha": commit,
    }
    inputs = json.dumps(
        {"expected": expected, "observed": report}, sort_keys=True, ensure_ascii=False
    ).encode()
    contract = REPO / "acceptance/order-check"
    with tempfile.TemporaryDirectory(prefix="gitfab-order-") as working:
        root = Path(working)
        (root / "milestones").mkdir()
        (root / "src").mkdir()
        for path in ("Cargo.toml", "Cargo.lock", "src/lib.rs"):
            shutil.copyfile(contract / path, root / path)
        body = spec["body"].encode()
        milestone = root / "milestones/delivery.md"
        milestone.write_bytes(body)
        (root / "evidence.json").write_bytes(inputs)
        env = {
            name: os.environ[name]
            for name in (
                "PATH",
                "HOME",
                "LANG",
                "TMPDIR",
                "RUSTUP_HOME",
                "RUSTUP_TOOLCHAIN",
                "CARGO_HOME",
            )
            if name in os.environ
        }
        env.update(CARGO_NET_OFFLINE="true", CARGO_TARGET_DIR=str(root / "target"))
        result = subprocess.run(
            [cli, "verify", "delivery", "--code", root, "--format", "json"],
            env=env,
            cwd=root,
            capture_output=True,
            timeout=180,
            check=False,
        )
        if result.returncode not in (0, 1) or milestone.read_bytes() != body:
            raise OrderError("agent_spec_failed")
        evidence = json.loads(result.stdout)
        if (root / "Cargo.lock").read_bytes() != (contract / "Cargo.lock").read_bytes():
            raise OrderError("agent_spec_failed")
    items = evidence["items"]
    keys = ["binding", "scope", "syntax"] if ui else ["binding", "locked_tests", "blackbox"]
    if (
        evidence["id"] != "delivery"
        or [item["key"] for item in items] != keys + ([None] * 3 if ui else [])
        or any(item["verdict"] != "pending" for item in items[3:])
        or any(item["verdict"] not in {"pass", "fail"} for item in items[:3])
    ):
        raise OrderError("agent_spec_failed")
    passed = all(item["verdict"] == "pass" for item in items[:3])
    if (result.returncode == 0) != (passed and not ui):
        raise OrderError("agent_spec_failed")
    (output / f"delivery-v{spec['revision']}.md").write_bytes(body)
    return {
        "version": "2.0.0",
        "milestone": "delivery",
        "spec_digest": spec["digest"],
        "body_digest": sha(body),
        "inputs_digest": sha(inputs),
        "checker_digest": sha((contract / "src/lib.rs").read_bytes()),
        "sha": commit,
        "automatic_passed": passed,
        "manual_pending": len(items) - len(keys),
        "report": evidence,
    }
