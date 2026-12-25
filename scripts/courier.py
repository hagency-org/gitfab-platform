#!/usr/bin/env python3
"""Exchange one approved job over a private operator-supplied SSH command.

The native coordinator keeps its Matrix grants, SQLite and workshop key. A worker
can claim only the approved project selected at startup. The worker owns the five Git checkouts and
credentials. It has no generic Matrix endpoint or way to submit a Human action.
"""

import argparse
import base64
import contextlib
import json
import os
import re
import secrets
import sqlite3
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import increment_gate
import node_status
from order_checks import OrderError
from runner_link import (
    MAX_PACKET,
    TASK,
    b64,
    encode,
    private,
    project_id,
    project_lease,
    strict,
    transport,
    unpack,
)
from setup import REPO, fixture_digest, sha

from production import DIGEST, linux_policy, require

VERSION = "gitfab.dispatch.v2"
ACTIVE = {
    "executing",
    "reviewing",
    "releasing",
    "deploying",
    "rolling_back",
    "restoring",
}
PUBLIC_FIELDS = (
    "owner",
    "projects",
    "platform",
    "registry",
    "public_url",
    "timeout_secs",
    "mode",
)


def public_config(config):
    room = config["hagency"]
    return {
        **{key: config[key] for key in PUBLIC_FIELDS},
        "hagency": {
            **{key: room[key] for key in ("base", "coordinator", "space", "project", "agents")},
            **({"review_room": room["review_room"]} if "review_room" in room else {}),
        },
    }


def node_scope(home, config):
    """Only public fingerprints cross the first-use review boundary."""
    image = os.environ.get("GITFAB_PROJECT_CI_IMAGE", "")
    require(DIGEST.fullmatch(image), "expected pinned runner image")
    trust = {}
    for name in ("runner", "workshop"):
        path = home / "keys" / (name + ".pub")
        require(path.is_file() and not path.is_symlink(), "missing public key")
        raw = base64.b64decode(path.read_bytes().strip(), validate=True)
        require(len(raw) == 32, "unexpected public key")
        trust[name] = sha(raw)
    require(
        trust["runner"] != trust["workshop"],
        "runner and coordinator must be independent",
    )
    return {**public_config(config), "nodes": {**trust, "image": image}}


def accepted_scope(home, config):
    expected = node_scope(home, config)
    require(
        config == expected, "worker configuration differs from approved fingerprints"
    )
    return sha(encode(expected))


def validate(config, run):
    team = config["hagency"]["agents"]
    project = run["project"]
    spec = run["spec"]
    order = run["order"]
    inputs = run["input"]
    # Mirror Order::route_line on the worker. A changed configuration and order
    # can agree with each other while disagreeing with the Human-approved Spec.
    review_room = order.get("review_room")
    route = ""
    if review_room is not None:
        require(
            isinstance(review_room, str)
            and re.fullmatch(r"![a-zA-Z0-9._~:+/=\[\]-]{1,254}", review_room)
            and review_room not in (config["hagency"]["space"], inputs["room"]),
            "invalid review destination",
        )
        route = f"- 独立审查频道 {sha(encode(review_room))}\n"
    binding = f"\n- 实现 {team['implementer']}\n- 审查 {team['reviewer']}\n{route}- 服务基线 "
    require(
        config["mode"] == run["mode"] == "live"
        and config["platform"] == "linux/amd64"
        and config["hagency"]["space"].startswith("!")
        and config["hagency"]["base"].startswith("https://")
        and config["owner"] == inputs["sender"] == spec["approved_by"]
        and len(
            {
                config["owner"],
                config["hagency"]["coordinator"],
                team["implementer"],
                team["reviewer"],
            }
        )
        == 4
        and inputs["matrix"] is True
        and inputs["room"].startswith("!")
        and inputs["root"].startswith("$")
        and spec["approval_event"].startswith("$")
        and inputs["root"] != spec["approval_event"]
        and order["ui"] is False
        and not config["hagency"].get("ui_only")
        and order["agents"] == team
        and review_room == config["hagency"].get("review_room")
        and binding in spec["body"]
        and project in config["projects"]
        and project.get("production")
        and inputs["project"] == project["id"]
        and re.fullmatch(r"DEMO-0[1-5]", project["id"])
        and DIGEST.fullmatch(spec["digest"])
        and type(spec["revision"]) is int
        and spec["revision"] >= 1
        and spec["digest"]
        == sha(encode([run["id"], project, spec["revision"], spec["body"]]))
        and run["id"]
        == "gf-" + sha(encode([True, inputs["room"], inputs["root"]]))[7:27]
        and project["production"]["proposal_digest"] in spec["body"]
        and project["production"]["protected_digest"] in spec["body"]
        and increment_gate.digest(project["id"]) in spec["body"]
        and TASK.fullmatch(run["id"])
        and run["stage"] in ACTIVE
        and 0 <= run["round"] <= 2
        and fixture_digest(REPO / "acceptance" / "fixtures" / project["id"])
        == project["tests_digest"],
        "job outside the confirmed workspace",
    )
    if run["stage"] in {"releasing", "deploying", "rolling_back", "restoring"}:
        b, r = run["build"], run["review"]
        independent = linux_policy(project)
        if independent:
            from gitcode_linux import verify_dispatch

            verify_dispatch(project, b, r)
        else:
            proof = r.get("gitcode_check")
            require(
                proof is None or (
                    isinstance(proof, dict) and proof.get("schema") == "gitfab.gitcode-check.v1"
                    and project["backend"] == "gitcode"
                ),
                "unexpected GitCode review proof",
            )
        require(
            b["tests_passed"] is True
            and b["checks"] == r["checks"] == ("none" if independent else "success")
            and b["platform_review"] == r["platform_review"] in {"none", "approved"}
            and b["sha"] == r["sha"]
            and r["spec_digest"] == spec["digest"]
            and r["report_digest"] == b["report_digest"]
            and r["verdict"] == "approve"
            and b["agent"]["room"]["mxid"] == team["implementer"]
            and r["agent"]["room"]["mxid"] == team["reviewer"]
            and b["agent"]["room"]["room"] == inputs["room"]
            and r["agent"]["room"]["room"] == (review_room or inputs["room"]),
            "unreviewed release",
        )


def active(home, run):
    with contextlib.closing(
        sqlite3.connect((home / "workshop.sqlite").as_uri() + "?mode=ro", uri=True)
    ) as db:
        current = db.execute(
            "SELECT snapshot FROM runs WHERE id=?", (run["id"],)
        ).fetchone()
        return bool(current and json.loads(current[0]) == run)


def names(run, response):
    idx = run["round"]
    stage = run["stage"]
    if stage == "executing":
        return {
            f"tests-{idx}.json",
            f"comparison-{idx}.json",
            f"changes-{idx}.diff",
            "delivery-v" + str(int(run["spec"]["revision"])) + ".md",
        }
    if stage == "reviewing":
        return {f"review-{idx}.json"}
    if stage == "releasing":
        return {"release.tar.gz", "release.md", "install.sh", "integration.json"}
    require(stage in ("deploying", "rolling_back", "restoring"), "unknown stage")
    tag = response["tag"]
    require(re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", tag), "invalid tag")
    prefix = {"rolling_back": "rollback-", "restoring": "restore-"}.get(stage, "")
    sbom = prefix + run["project"]["id"] + "-" + tag + ".spdx.json"
    return {prefix + "receipt.json", sbom, sbom + ".sha256", sbom + ".sig"}


def atomic(path, data):
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as tmp:
        tmp.write(data)
        tmp.flush()
        os.fsync(tmp.fileno())
    Path(tmp.name).replace(path)


def ticket(offer):
    return {"schema": VERSION, "nonce": offer["nonce"], "digest": sha(encode(offer))}


def current(offer, expected, now):
    require(
        offer.get("schema") == VERSION
        and offer["expires"] > now
        and isinstance(expected, dict)
        and expected == ticket(offer),
        "expired or replaced job",
    )


def accept(home, offer, answer):
    run = offer["run"]
    current(offer, answer.get("ticket"), int(time.time()))
    require(active(home, run), "task changed")
    if "failure" in answer:
        require(
            answer["failure"]
            in {
                "room_timeout",
                "room_readback",
                "room_member",
                "room_reply",
                "edit_protected",
                "edit_conflict",
                "room_approval",
                "room_private",
                "room_paused",
                "room_size",
                "agent_spec_missing",
                "agent_spec_failed",
                "delivery_interrupted",
            },
            "unrecognized job error",
        )
        raise OrderError(answer["failure"])
    result = answer["result"]
    files = answer["files"]
    allowed = names(run, result)
    require(set(files) == allowed, "unexpected evidence files")
    data = {n: unpack(files[n], 10_000_000) for n in allowed}
    idx = run["round"]
    stage = run["stage"]
    if stage == "executing":
        report = data[f"tests-{idx}.json"]
        require(
            sha(report) == result["report_digest"]
            and strict(report)["sha"] == result["sha"]
            and data[f"delivery-v{run['spec']['revision']}.md"]
            == run["spec"]["body"].encode(),
            "changed test report",
        )
    elif stage == "reviewing":
        require(strict(data[f"review-{idx}.json"]) == result, "different review")
    elif stage == "releasing":
        require(
            all(sha(body) == result["files"][name] for name, body in data.items()),
            "release changed",
        )
    else:
        prefix = {"rolling_back": "rollback-", "restoring": "restore-"}.get(stage, "")
        receipt = strict(data[prefix + "receipt.json"])
        require(
            receipt["release_id"] == result["receipt_id"]
            and receipt["project_id"] == run["project"]["id"]
            and receipt["commit_sha"] == result["sha"],
            "incorrect receipt",
        )
    out = home / "artifacts" / run["id"]
    out.mkdir(parents=True, exist_ok=True)
    for name, body in data.items():
        atomic(out / name, body)
    return result


def offer_file(folder, project):
    return folder / ("current.json" if project is None else "current-" + project_id(project) + ".json")


def submit(home, config, run, *, project=None):
    """The coordinator holds a step reservation and has checked the database."""
    validate(config, run)
    require(project is None or project == run["project"]["id"], "wrong job scope")
    folder = home / "dispatch"
    folder.mkdir(mode=0o700, exist_ok=True)
    offer = {
        "schema": VERSION,
        "nonce": secrets.token_hex(20),
        "run": run,
        "config": sha(encode(node_scope(home, config))),
        "expires": int(time.time()) + config["timeout_secs"] - 5,
    }
    path = offer_file(folder, project)
    answer = folder / (offer["nonce"] + ".answer")
    atomic(path, encode(offer))
    try:
        while int(time.time()) < offer["expires"]:
            if answer.is_file():
                return accept(home, offer, strict(private(answer).read_bytes()))
            time.sleep(0.5)
        raise OrderError("delivery_offline")
    finally:
        path.unlink(missing_ok=True)
        answer.unlink(missing_ok=True)


def coordinator(home, binary, request):
    """The only dispatch endpoint. Expose it over local stdin/stdout, never through the web UI."""
    require(request.get("schema") == VERSION, "bad request")
    if request.get("op") in ("challenge", "report"):
        profile = strict(private(home / "config.json").read_bytes())
        return node_status.office(home, request, sha(encode(node_scope(home, profile))))
    if request.get("op") == "status":
        require(set(request) == {"schema", "op"}, "invalid status request")
        profile = strict(private(home / "config.json").read_bytes())
        return {"schema": VERSION, "scope": sha(encode(node_scope(home, profile)))}
    project = project_id(request["project"]) if "project" in request else None
    path = offer_file(home / "dispatch", project)
    op = request["op"]
    if op == "fetch" and not path.exists():
        return {"idle": True}
    offer = strict(private(path).read_bytes())
    ref = ticket(offer)
    current(offer, ref if op == "fetch" else request.get("ticket"), int(time.time()))
    run = offer["run"]
    require(project is None or project == run["project"]["id"], "cross-project ticket")
    config = strict(private(home / "config.json").read_bytes())
    require(
        active(home, run) and offer["config"] == sha(encode(node_scope(home, config))),
        "stale work",
    )
    validate(config, run)
    answer = path.with_name(offer["nonce"] + ".answer")
    if op == "fetch":
        return {"idle": True} if answer.exists() else {"offer": offer}
    require(not answer.exists(), "already submitted")
    if op == "validate":
        return {"ticket": ref}
    if op == "agent":
        require(run["stage"] in {"executing", "reviewing"}, "wrong agent stage")
        data = request["prompt"]
        require(
            set(data) == {"instructions", "context"}
            and data["context"]["spec"] == run["spec"]
            and len(encode(data)) <= 46_000,
            "agent request drift",
        )
        env = {
            k: os.environ[k]
            for k in ("PATH", "HOME", "LANG", "TMPDIR", "SSL_CERT_FILE")
            if k in os.environ
        }
        env["GITFAB_LIVE_WRITE"] = "authorized"
        reply = subprocess.run(
            [
                binary / "gitfab-platform",
                "--home",
                home,
                "room-agent",
                run["id"],
                str(run["version"]),
            ],
            input=encode(data),
            capture_output=True,
            env=env,
            check=True,
            timeout=max(1, offer["expires"] - int(time.time())),
        )
        return {"ticket": ref, "answer": strict(reply.stdout)}
    require(op == "finish", "unknown dispatch operation")
    # Link only a complete file into the rendezvous directory. An existing response wins.
    with tempfile.NamedTemporaryFile(dir=path.parent) as tmp:
        tmp.write(encode(request))
        tmp.flush()
        os.fsync(tmp.fileno())
        os.link(tmp.name, answer)
    return {"ticket": ref}


def send(message):
    if message["op"] in {"fetch", "validate", "agent", "finish"} and "GITFAB_DISPATCH_PROJECT" in os.environ:
        message = {**message, "project": project_id(os.environ["GITFAB_DISPATCH_PROJECT"])}
    return transport(
        os.environ["GITFAB_OFFICE_TRANSPORT"],
        {"schema": VERSION, **message},
        timeout=7200,
    )


def check_lease():
    ref = strict(os.environ["GITFAB_DISPATCH_TICKET"].encode())
    require(send({"op": "validate", "ticket": ref})["ticket"] == ref, "stale task")


def room_agent(data):
    ref = strict(os.environ["GITFAB_DISPATCH_TICKET"].encode())
    response = send({"op": "agent", "ticket": ref, "prompt": data})
    require(response["ticket"] == ref, "unexpected agent response")
    return response["answer"]


def work(home, binary):
    """Run on the credential owner’s computer with an explicit list of allowed targets."""
    import job
    from order_checks import toolchain

    require(os.environ.get("GITFAB_LIVE_WRITE") == "authorized", "live writes disabled")
    require(
        os.environ.get("GITFAB_RUNNER_TRANSPORT"), "missing separate Linux transport"
    )
    config = strict(private(home / "worker.json").read_bytes())
    fingerprint = accepted_scope(home, config)
    reply = send({"op": "fetch"})
    if reply.get("idle") is True:
        return False
    offer = reply["offer"]
    ref = ticket(offer)
    current(offer, ref, int(time.time()))
    require(offer["config"] == fingerprint, "different worker scope")
    run = offer["run"]
    validate(config, run)
    require(os.environ.get("GITFAB_DISPATCH_PROJECT", run["project"]["id"]) == run["project"]["id"],
            "cross-project assignment")
    os.environ["GITFAB_DISPATCH_TICKET"] = encode(ref).decode()
    job.configure(home, binary, run, config)
    require(DIGEST.fullmatch(job.CI_IMAGE), "unconfigured image")
    check_lease()
    try:
        if run["stage"] == "executing":
            toolchain()
        result = {
            "executing": job.execute,
            "reviewing": job.review,
            "releasing": job.release,
            "deploying": lambda: job.deploy(False),
            "rolling_back": lambda: job.deploy(True),
            "restoring": lambda: job.deploy(True, restore=True),
        }[run["stage"]]()
        files = {
            name: b64(private(job.OUT / name).read_bytes())
            for name in names(run, result)
        }
        answer = {"result": result, "files": files}
    except Exception as error:  # noqa: BLE001 - do not leak transport or provider details
        code = str(error) if isinstance(error, OrderError) else "delivery_interrupted"
        answer = {"failure": code}
        with job.LOG.open("a") as log:
            log.write(f"\n{run['stage']} stopped ({type(error).__name__})\n")
    check_lease()
    response = send({"op": "finish", "ticket": ref, **answer})
    require(response["ticket"] == ref, "result not acknowledged")
    return True


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "action", choices=("endpoint", "export", "probe", "measure", "once", "serve")
    )
    parser.add_argument("--home", required=True, type=Path)
    parser.add_argument("--bin-dir", required=True, type=Path)
    parser.add_argument("--project", help="Only serve this project when the coordinator runs parallel workers")
    args = parser.parse_args()
    os.environ.pop("GITFAB_DISPATCH_PROJECT", None)
    if args.project is not None:
        require(args.action in {"serve", "once"}, "not a worker command")
        os.environ["GITFAB_DISPATCH_PROJECT"] = project_id(args.project)
    home, binary = args.home.resolve(strict=True), args.bin_dir.resolve(strict=True)
    if args.action == "export":
        config = strict(private(home / "config.json").read_bytes())
        sys.stdout.buffer.write(encode(node_scope(home, config)))
        return
    if args.action == "probe":
        config = strict(private(home / "worker.json").read_bytes())
        expected = {"schema": VERSION, "scope": accepted_scope(home, config)}
        require(send({"op": "status"}) == expected, "coordinator profile mismatch")
        print(json.dumps(expected))
        return
    if args.action == "endpoint":
        request = strict(sys.stdin.buffer.read(MAX_PACKET + 1))
        response = encode(coordinator(home, binary, request))
        require(len(response) <= MAX_PACKET, "response exceeds transport limit")
        sys.stdout.buffer.write(response)
        return
    if args.action == "measure":
        config = strict(private(home / "worker.json").read_bytes())
        result = node_status.measure(config, accepted_scope(home, config), VERSION)
        print(encode(result).decode())
        return
    with project_lease(home, "delivery", args.project):
        if args.action == "serve":
            config = strict(private(home / "worker.json").read_bytes())
            node_status.start(config, accepted_scope(home, config), VERSION)
        while True:
            try:
                busy = work(home, binary)
            except (OSError, ValueError, subprocess.SubprocessError) as exc:
                if args.action == "once":
                    raise
                print(
                    f"Delivery node unavailable ({type(exc).__name__}).",
                    file=sys.stderr,
                )
                busy = False
            if args.action == "once":
                return
            if not busy:
                time.sleep(4)


if __name__ == "__main__":
    os.umask(0o077)
    try:
        main()
    except Exception as exc:  # noqa: BLE001 - do not leak transport or provider details
        print(f"Delivery link stopped ({type(exc).__name__}).", file=sys.stderr)
        sys.exit(1)
