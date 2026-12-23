#!/usr/bin/env python3
"""One-shot Linux endpoint for a private SSH transport. No shell or forge RPC."""

import os
import platform
import sys
import tempfile
from pathlib import Path

import job
import project_ci
import resolution
from runner_link import (
    MAX_PACKET,
    SCHEMA,
    b64,
    check_request,
    checked_tree,
    encode,
    private,
    project_lease,
    strict,
)
from setup import fixture_digest, sha

from production import fingerprint, require


def load_state(home, request, project):
    """Serialize writes per run and require a verified original parent for every retry."""
    folder = home / "candidates" / request["id"]
    folder.mkdir(mode=0o700, parents=True, exist_ok=True)
    state_file = folder / "state.json"
    state = strict(private(state_file).read_bytes()) if state_file.exists() else None
    if state is not None:
        for field in ("id", "spec", "project", "baseline", "contract", "cases", "image"):
            require(state[field] == request[field], "changed request")
    if request["op"] == "test":
        parent = request["candidate"]["parent"]
        record = request["candidate"].get("integration")
        if request["round"] == 0:
            require(parent == project["baseline"] and record is None, "wrong baseline")
        if record is not None:
            resolution.binding(record, parent, request["spec"], project["baseline"])
        if state and state["round"] == request["round"]:
            require(state["sha"] == request["sha"] and state["parent"] == parent
                    and state.get("integration") == record, "replaced candidate")
        elif state:
            require(state["round"] + 1 == request["round"] and parent == state["sha"], "skipped round")
        else:
            require(request["round"] == 0, "missing earlier candidate")
    else:
        require(
            state
            and state["sha"] == request["sha"]
            and state["round"] == request["round"]
            and state["passed"] is True,
            "no matching passed test",
        )
    return folder, state


def run_test(home, message, project, config, folder):
    commit = message["sha"]
    with tempfile.TemporaryDirectory(dir=home) as temp:
        tmp = Path(temp)
        db = tmp / "objects.git"
        db.mkdir()
        record = message["candidate"].get("integration")
        target = record["target"] if record is not None else None
        files = checked_tree(db, message["candidate"], commit, project, merge_target=target)
        control = tmp / "baseline.git"
        control.mkdir()
        checked_tree(control, message["control"], project["baseline"], project)
        tree = tmp / "tree"
        project_ci.export_files(files, tree)
        tests = job.docker_test(commit, tree)
        ci, log = project_ci.execute(
            db, commit, project, config["image"], message["spec"], baseline_code=control
        )
        require(ci["log_digest"] == sha(log), "unbound runner diagnostics")
        job.write(job.LOG.with_suffix(".project.log"), log)
        if record is not None:
            tests["integration"] = record
        tests["project_ci"] = ci
        tests["passed"] = tests["passed"] is True and ci["verified"] is True
        if tests["passed"]:
            require(
                tests["exit_code"] == 0
                and tests["blackbox"]["ok"] is True
                and tests["machine"] == "x86_64"
                and tests["image_platform"] == "linux/amd64"
                and tests["sha"] == ci["sha"] == commit
                and tests["spec_digest"] == message["spec"]
                and tests["cases_digest"] == message["cases"],
                "wrong runner result",
            )
        # The controller cannot substitute test data, a Dockerfile or a test image during deploy.
        checkout = folder / commit
        if not checkout.exists():
            tree.rename(checkout)
        raw = encode(tests)
        job.write(folder / (commit + ".json"), raw)
        state = {
            key: message[key]
            for key in (
                "id",
                "spec",
                "project",
                "baseline",
                "contract",
                "cases",
                "sha",
                "round",
                "image",
            )
        }
        state.update(
            parent=message["candidate"]["parent"],
            integration=record,
            passed=tests["passed"],
            source=ci["source_digest"],
            report=sha(raw),
            tested_image=tests.get("tested_image"),
        )
        job.write(folder / "state.json", state)
        return tests


def deploy(message, folder, state):
    commit = state["sha"]
    restore = message["op"] == "restore"
    request_rollback = message["op"] == "rollback" or restore
    raw = private(folder / (commit + ".json")).read_bytes()
    require(sha(raw) == state["report"], "saved test data changed")
    tests = strict(raw)
    if request_rollback:
        done = strict(private(folder / (commit + ".deployed")).read_bytes())
        job.RUN["deployment"] = done
        current = done
        if restore:
            current = strict(private(folder / (commit + ".reverted")).read_bytes())
            require(
                done["receipt_id"] == message["target"]
                and done["sha"] == commit
                and done["image"] == message["tested_image"] == state["tested_image"],
                "wrong restore target",
            )
            job.RUN["rollback"] = current
        require(
            current["receipt_id"] == message["receipt_id"]
            and current["previous"] == message["previous"]
            and current["previous"],
            "different rollback target",
        )
        deployment = job.deploy(True, restore=restore)
        job.write(folder / (commit + (".restored" if restore else ".reverted")), deployment)
    else:
        require(
            message["report"] == state["report"]
            and message["tested_image"] == state["tested_image"]
            and tests["passed"] is True
            and tests["project_ci"]["verified"] is True
            and tests["tested_image"] == state["tested_image"],
            "different image or report",
        )
        tree = folder / commit
        require(tree.is_dir() and not tree.is_symlink(), "missing verified source")
        names = list(tree.rglob("*"))
        require(not any(p.is_symlink() for p in names), "unsafe staged files")
        contents = {p.relative_to(tree).as_posix(): p.read_bytes() for p in names if p.is_file()}
        require(fingerprint(contents, protected_only=False) == state["source"], "staged files changed")
        job.write(job.OUT / f"tests-{job.ROUND}.json", raw)
        job.RUN["release"] = {"sha": commit}
        deployment = job.deploy(False, staged=(tests, tree))
        job.write(folder / (commit + ".deployed"), deployment)
    prefix = "restore-" if restore else "rollback-" if request_rollback else ""
    receipt = prefix + "receipt.json"
    receipt_body = strict((job.OUT / receipt).read_bytes())
    sbom = prefix + Path(receipt_body["sbom_ref"]).name
    names = (receipt, sbom, sbom + ".sha256", sbom + ".sig")
    return {"deployment": deployment, "artifacts": {n: b64((job.OUT / n).read_bytes()) for n in names}}


def baseline_check(message, home, config):
    """Run only the frozen checks on an operator-pinned baseline. No task or deployment."""
    require(
        set(message) == {"schema", "op", "project", "baseline", "candidate"}
        and message["schema"] == SCHEMA
        and message["op"] == "baseline",
        "invalid baseline request",
    )
    matches = [p for p in config["projects"] if p["id"] == message["project"]]
    require(len(matches) == 1 and matches[0]["baseline"] == message["baseline"], "unapproved baseline")
    target = matches[0]
    with tempfile.TemporaryDirectory(dir=home) as folder:
        database = Path(folder)
        checked_tree(database, message["candidate"], target["baseline"], target)
        report, log = project_ci.execute(database, target["baseline"], target, config["image"])
        logs = home / "checks" / target["id"]
        logs.mkdir(exist_ok=True, parents=True)
        job.write(logs / (report["log_digest"][7:] + ".log"), log)
        return {"schema": SCHEMA, "request": sha(encode(message)), "result": report}


def handle(message, home, binary, config):
    require(
        config["platform"] == "linux/amd64"
        and platform.system() == "Linux"
        and platform.machine() == "x86_64",
        "a Linux x86_64 runner is required",
    )
    if message.get("op") == "probe":
        import node_status

        return node_status.reply(message, config)
    if message.get("op") == "baseline":
        return baseline_check(message, home, config)
    project = check_request(message, config)
    task = {
        "id": message["id"],
        "project": project,
        "round": message["round"],
        "mode": "live",
        "spec": {"digest": message["spec"]},
        "version": message["round"],
    }
    job.configure(home, binary, task, config)
    require(fixture_digest(job.FIX) == project["tests_digest"], "different frozen tests")
    lane = project["id"] if int(os.environ.get("GITFAB_PARALLELISM", "1")) > 1 else None
    with project_lease(home, "linux", lane):
        folder, state = load_state(home, message, project)
        result = (
            run_test(home, message, project, config, folder)
            if message["op"] == "test"
            else deploy(message, folder, state)
        )
        return {"schema": SCHEMA, "request": sha(encode(message)), "result": result}


def main():
    os.umask(0o077)
    home = Path(sys.argv[1]).resolve(strict=True)
    binary = Path(sys.argv[2]).resolve(strict=True)
    config = strict(private(home / "runner.json").read_bytes())
    require(config["mode"] == "live" and config["registry"], "unconfigured runner")
    message = strict(sys.stdin.buffer.read(MAX_PACKET + 1))
    result = encode(handle(message, home, binary, config))
    require(len(result) <= MAX_PACKET, "oversized response")
    sys.stdout.buffer.write(result)


if __name__ == "__main__":
    try:
        main()
    except Exception as error:  # noqa: BLE001 - do not leak transport or provider details
        # Do not return source, prompts, tool output or private paths across the transport.
        print(f"Linux operation failed ({type(error).__name__})", file=sys.stderr)
        sys.exit(1)
