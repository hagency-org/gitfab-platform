#!/usr/bin/env python3
"""Stable acceptance command line. A test identity is never used on a live profile."""

import argparse
import contextlib
import datetime as dt
import io
import json
import os
import platform
import re
import sqlite3
import subprocess
import sys
import shutil
import tempfile
import time
import uuid
from pathlib import Path
from urllib.request import Request

from setup import REPO, fixture_digest, sha
from verify_suite import (
    HTTP,
    ENV,
    PROJECTS,
    challenge,
    health,
    inspect_bundle,
    ledger,
    verify_refs,
    write,
)

COMMANDS = (
    "preflight",
    "run-project",
    "verify-events",
    "verify-ledger",
    "verify-release",
    "verify-blackbox",
    "rollback",
)
BINS = ("gitfab", "gitfab-platform", "gitfab-forge", "gitfab-runner")
TERMINAL = ("complete", "rolled_back")


def now():
    return dt.datetime.now(dt.timezone.utc).isoformat(timespec="milliseconds")


class Failure(Exception):
    pass


def require(test, reason):
    if not test:
        raise Failure(reason)


def invoke(*args, timeout=240, fail=False):
    p = subprocess.run(args, capture_output=True, env=ENV, timeout=timeout)
    require(
        (p.returncode > 0 if fail else p.returncode == 0),
        "unexpected exit from " + Path(args[0]).name + " (" + str(p.returncode) + ")",
    )
    return p.stdout


def summary():
    env = {"system": platform.system(), "arch": platform.machine(), "python": platform.python_version()}
    for key, cmd in [
        ("git", ["git", "--version"]),
        ("cargo", ["cargo", "-V"]),
        ("rustc", ["rustc", "-V"]),
        ("engine", ["docker", "info", "--format", "{{.OSType}}/{{.Architecture}}"]),
        ("docker", ["docker", "version", "--format", "{{.Server.Version}}"]),
        ("buildx", ["docker", "buildx", "version"]),
    ]:
        try:
            env[key] = invoke(*cmd, timeout=15).decode().strip().splitlines()[0][:130]
        except (Failure, OSError, subprocess.TimeoutExpired, IndexError):
            env[key] = None
    env.update(
        kernel=platform.release(),
        cpu_logical=os.cpu_count(),
        free_storage_bytes=shutil.disk_usage(REPO).free,
        clock_sync="unverified",
    )
    try:
        env["engine_cpus"], env["engine_memory_bytes"] = map(
            int, invoke("docker", "info", "--format", "{{.NCPU}} {{.MemTotal}}", timeout=12).split()
        )
        if env["system"] == "Linux":
            env["distribution"] = next(
                (
                    line.split("=", 1)[1].strip().strip('"')
                    for line in Path("/etc/os-release").read_text().splitlines()
                    if line.startswith("PRETTY_NAME=")
                ),
                "unverified",
            )
            sync = (
                invoke("timedatectl", "show", "--property=NTPSynchronized", "--value", timeout=8)
                .decode()
                .strip()
            )
            if sync in ("yes", "no"):
                env["clock_sync"] = sync
        elif env["system"] == "Darwin":
            env["distribution"] = "macOS " + platform.mac_ver()[0]
            env["physical_memory_bytes"] = int(invoke("sysctl", "-n", "hw.memsize").strip())
    except (Failure, OSError, ValueError, subprocess.TimeoutExpired):
        pass
    env["native_x86_64_linux"] = (
        env["system"] == "Linux"
        and env["arch"] == "x86_64"
        and env["engine"] in ("linux/amd64", "linux/x86_64")
    )
    return env


def read_private(path):
    info = path.lstat()
    require(
        not path.is_symlink()
        and path.is_file()
        and info.st_uid == os.getuid()
        and info.st_mode & 0o077 == 0,
        "private file permissions",
    )
    return path.read_text().strip()


def current_index(home, run):
    with contextlib.closing(
        sqlite3.connect((home / "workshop.sqlite").as_uri() + "?mode=ro", uri=True, timeout=10)
    ) as db:
        record = db.execute(
            "SELECT value FROM settings WHERE key=?", (f"{run['id']}-v{run['version']}-index",)
        ).fetchone()
        if record:
            record = json.loads(record[0])
            require(
                record["attachment"].startswith("att_")
                and record["index"]["revision"] == run["version"],
                "attachment revision mismatch",
            )
            return record["index"]
    return None


# Docker's classic image store names images by config, and its containerd store may
# instead name them by the manifest or index. Keep the full verified chain.
INDEX_TYPES = (
    "application/vnd.oci.image.index.v1+json",
    "application/vnd.docker.distribution.manifest.list.v2+json",
)
IMAGE_TYPES = (
    "application/vnd.oci.image.manifest.v1+json",
    "application/vnd.docker.distribution.manifest.v2+json",
)
CONFIG_TYPES = (
    "application/vnd.oci.image.config.v1+json",
    "application/vnd.docker.container.image.v1+json",
)
DIGEST = r"sha256:[a-f0-9]{64}"
MAX_MANIFEST = 2_000_000


def resolve_image(fetch, digest, local_image, target):
    """Resolve one concrete runtime image. Follow only hashes in the same repository."""
    require(isinstance(target, str) and target in ("linux/amd64", "linux/arm64"), "unsupported platform")
    require(re.fullmatch(DIGEST, local_image), "invalid tested image")

    def document(key, parent=None):
        require(isinstance(key, str) and re.fullmatch(DIGEST, key), "invalid manifest digest")
        raw = fetch(key)
        require(len(raw) <= MAX_MANIFEST and sha(raw) == key, "registry digest mismatch")
        doc = json.loads(raw)
        require(isinstance(doc, dict) and doc.get("schemaVersion") == 2, "invalid manifest schema")
        if parent is not None:
            require(
                parent.get("size") == len(raw) and parent["mediaType"] == doc.get("mediaType"),
                "platform descriptor mismatch",
            )
        return doc

    doc = document(digest)
    runtime = digest
    if doc.get("mediaType") in INDEX_TYPES:
        entries = doc.get("manifests")
        require(isinstance(entries, list), "missing manifest descriptors")
        candidates = []
        for entry in entries:
            require(isinstance(entry, dict), "invalid index entry")
            platform = entry.get("platform") or {}
            annotations = entry.get("annotations") or {}
            require(isinstance(platform, dict) and isinstance(annotations, dict), "invalid descriptor")
            if (
                entry.get("mediaType") in IMAGE_TYPES
                and not entry.get("artifactType")
                and annotations.get("vnd.docker.reference.type") != "attestation-manifest"
                and (platform.get("os"), platform.get("architecture")) == tuple(target.split("/"))
            ):
                candidates.append(entry)
        require(len(candidates) == 1, "need one matching runtime platform in registry index")
        runtime = candidates[0].get("digest")
        doc = document(runtime, candidates[0])
    require(
        doc.get("mediaType") in IMAGE_TYPES
        and not doc.get("artifactType")
        and isinstance(doc.get("layers"), list),
        "expected a runtime image manifest",
    )
    config = doc.get("config")
    require(
        isinstance(config, dict)
        and config.get("mediaType") in CONFIG_TYPES
        and isinstance(config.get("digest"), str)
        and re.fullmatch(DIGEST, config["digest"]),
        "invalid image config descriptor",
    )
    chain = {"manifest": runtime, "config": config["digest"]}
    if digest != runtime:
        chain["index"] = digest
    require(local_image in chain.values(), "tested image is not part of this platform's digest chain")
    return dict(chain, platform=target, matched=next(key for key in chain if chain[key] == local_image))


def registry_read(ref, local_image, target=None, proof=None):
    match = re.fullmatch(r"([a-z0-9.-]+(?::[0-9]+)?)/([a-z0-9_./-]+)@(" + DIGEST + ")", ref)
    require(match and ".." not in match[2], "invalid image reference")
    host, name, digest = match.groups()
    require(re.fullmatch(DIGEST, local_image), "invalid local image ID")
    inspected = (
        invoke("docker", "image", "inspect", "-f", "{{.Id}} {{.Os}}/{{.Architecture}}", local_image)
        .decode()
        .split()
    )
    require(
        len(inspected) == 2
        and inspected[0] == local_image
        and (target is None or target == inspected[1]),
        "tested image or platform missing locally",
    )

    def fetch(key):
        if host.startswith(("localhost:", "127.0.0.1:")):
            req = Request(
                f"http://{host}/v2/{name}/manifests/{key}",
                headers={"Accept": ", ".join((*IMAGE_TYPES, *INDEX_TYPES))},
            )
            with HTTP.open(req, timeout=8) as res:
                return res.read(MAX_MANIFEST + 1)
        return invoke(
            "docker", "buildx", "imagetools", "inspect", "--raw", f"{host}/{name}@{key}", timeout=45
        )

    chain = resolve_image(fetch, digest, local_image, inspected[1])
    if proof is not None:
        proof.update(chain)
    return digest


def negatives(bins, keys, events):
    """The original journals and key files stay read-only. Only copies in the temporary directory change."""
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        changed = root / "changed.jsonl"
        lines = events.read_bytes().splitlines()
        i = next(i for i, v in enumerate(lines) if json.loads(v)["schema_version"] == "gitfab.memory.v1")
        row = json.loads(lines[i])

        def rejected(obj):
            copy = lines.copy()
            copy[i] = json.dumps(obj, ensure_ascii=False).encode()
            changed.write_bytes(b"\n".join(copy) + b"\n")
            invoke(bins / "gitfab", "verify", "--keys", keys, changed, fail=True)

        rejected({**row, "token_delta": row["token_delta"] + 1})
        rejected({**row, "token_delta": 1.5})
        value = row["signature"]["signature_base64"]
        sig = ("B" if value.startswith("A") else "A") + value[1:]
        rejected({**row, "signature": {**row["signature"], "signature_base64": sig}})
        (root / "workshop.pub").write_bytes((keys / "runner.pub").read_bytes())
        invoke(bins / "gitfab", "verify", "--keys", root, events, fail=True)
        return {
            "changed_payload": "rejected",
            "float": "rejected",
            "changed_signature": "rejected",
            "wrong_key": "rejected",
        }


def parse():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("command", choices=COMMANDS)
    p.add_argument("project", nargs="?", choices=PROJECTS)
    p.add_argument("--home", type=Path, default=Path(os.getenv("GITFAB_HOME", str(REPO / "var/main"))))
    p.add_argument(
        "--bin-dir", type=Path, default=Path(os.getenv("GITFAB_BIN_DIR", str(REPO / "target/debug")))
    )
    p.add_argument("--reports", type=Path, help="new JSON per command, default <home>/acceptance")
    p.add_argument("--backend", choices=["gitcode", "github"])
    p.add_argument("--run", help="existing gf-... task ID, required to request a rollback")
    p.add_argument(
        "--lab",
        action="store_true",
        help="run-project only, sends a synthetic request + approval to the loopback fixture",
    )
    p.add_argument("--require-live", action="store_true", help="refuse rehearsal and non-native runner")
    p.add_argument(
        "--negative", action="store_true", help="verify-events only, challenge altered copies"
    )
    p.add_argument("--timeout", type=int, default=1800, help="maximum seconds waiting for the task")
    return p.parse_intermixed_args()


class Acceptance:
    def __init__(self, args):
        self.opts = args
        self.cmd = args.command
        self.home = args.home.resolve()
        self.bin = args.bin_dir.resolve()
        self.keys = self.home / "keys"
        self.start = time.monotonic()
        self.deadline = self.start + args.timeout
        self.phase = "configuration"
        self.id = "ac-" + str(uuid.uuid4())
        self.report = dict(
            schema="gitfab.acceptance.v1",
            acceptance_run_id=self.id,
            command=self.cmd,
            started_at=now(),
            ok=False,
            environment={},
            project_id=args.project,
            repo=None,
            baseline_sha=None,
            final_sha=None,
            projects=[],
            failure_stage=None,
        )
        self.out = (args.reports or self.home / "acceptance").resolve()

    def app(self, *argv):
        return json.loads(invoke(self.bin / "gitfab-platform", "--home", self.home, *argv))

    def record(self, project):
        result = {
            "project_id": project["id"],
            "repo": project["repo"],
            "backend": project["backend"],
            "baseline_sha": project["baseline"],
            "final_sha": None,
            "prd_sha256": project["prd_digest"],
            "fixtures_sha256": project["tests_digest"],
        }
        self.report["projects"].append(result)
        if self.opts.project:
            self.report.update(result)
        return result

    def preflight(self, selected):
        require(not (self.cfg.get("hagency") or {}).get("ui_only"),
                "UI proposals cannot be used as service acceptance evidence")
        self.phase = "tools"
        env = self.report["environment"]
        require(
            all(env[k] for k in ("git", "rustc", "cargo", "docker", "buildx", "engine")),
            "required tools unavailable",
        )
        require(all(os.access(self.bin / name, os.X_OK) for name in BINS), "missing binary")
        self.phase = "identity"
        require(
            (self.keys / "runner.pub").read_bytes() != (self.keys / "workshop.pub").read_bytes(),
            "keys must be distinct",
        )
        for name in ("runner", "workshop"):
            require(read_private(self.keys / (name + ".key")), "key not available")
        self.phase = "hagency"
        result = self.app("preflight")
        self.report["hagency"] = result["hagency"]
        require(
            result["mode"] == self.mode and result["projects"] == self.cfg["projects"],
            "instance configuration changed",
        )
        require(
            result["hagency"] and result["hagency"]["board"] == "project-board-v5", "Hagency not linked"
        )
        self.phase = "registry"
        registry = self.cfg.get("registry")
        require(registry, "OCI registry is not configured")
        host = registry.split("/")[0]
        if re.fullmatch(r"(localhost|127\.0\.0\.1):\d+", host):
            with HTTP.open("http://" + host + "/v2/", timeout=5) as reply:
                require(reply.status == 200, "local registry unavailable")
            self.report["registry"] = "reachable_read_only"
        else:
            # A 401 from a private registry is a valid v2 authentication challenge.
            from urllib.error import HTTPError

            require(re.fullmatch(r"[a-z0-9.\-]+(?::[0-9]+)?", host), "invalid registry host")
            try:
                with HTTP.open("https://" + host + "/v2/", timeout=10) as res:
                    require(res.status == 200, "unexpected registry response")
                self.report["registry"] = "reachable_read_only"
            except HTTPError as err:
                require(err.code == 401 and err.headers.get("WWW-Authenticate"), "registry unavailable")
                self.report["registry"] = "authentication_required"
        self.phase = "baseline"
        for project in selected:
            row = self.record(project)
            self.inputs(project)
            if self.mode == "live":
                import preflight

                trees = []
                require(preflight.inspect(project, self.bin, trees) == project, "remote project drift")
                row["tree_check"] = trees[0]
            else:
                source = self.home / "sources" / project["id"]
                commit = (
                    invoke(
                        "git", "-C", source, "rev-parse", "--verify", "refs/heads/" + project["branch"]
                    )
                    .decode()
                    .strip()
                )
                require(
                    commit == project["baseline"]
                    and sha(invoke("git", "-C", source, "show", commit + ":PRD.md"))
                    == project["prd_digest"],
                    "fixture baseline mismatch",
                )
            row["baseline_verified"] = True
            row["write_access"] = "not_tested"
        if self.mode == "live":
            self.phase = "agent_configuration"
            self.report["agent_configuration"] = []
            agents = self.cfg["hagency"].get("agents")
            for role in ("implementer", "reviewer"):
                if agents:
                    member = result["hagency"]["agents"][role]
                    require(member["bindingState"] == "active" and member["puppetMxid"] == agents[role]
                            and self.cfg.get(role) is None, "room agent not available")
                else:
                    require(
                        Path(self.cfg[role]).resolve() == (REPO / "adapters" / role).resolve(),
                        "unexpected adapter",
                    )
                    invoke(REPO / "adapters" / role, "--check")
                self.report["agent_configuration"].append(role)
        self.report["output_scope"] = "read_only"

    def inputs(self, p):
        self.phase = "frozen_inputs"
        folder = REPO / "acceptance/fixtures" / p["id"]
        require(
            (
                (self.mode == "live" and p.get("production") is not None)
                or sha((folder / ("PRD-" + p["id"] + "-v1.md")).read_bytes()) == p["prd_digest"]
            )
            and fixture_digest(folder) == p["tests_digest"],
            "PRD or fixtures changed",
        )
        self.phase = "baseline"

    def launch(self, project):
        self.phase = "isolated_lab"
        require(
            self.mode == "rehearsal" and self.cfg.get("hagency"),
            "synthetic request requires a linked rehearsal",
        )
        gateway = self.cfg["hagency"]
        server = re.fullmatch(r"http://127\.0\.0\.1:(\d+)", gateway["base"])
        require(server, "not a loopback server")
        os.environ["GITFAB_LAB_PORT"] = server[1]
        os.environ["GITFAB_APP_PORT"] = str(self.cfg["bind_port"])
        os.environ["GITFAB_LAB_ROOT"] = str(Path(gateway["token_file"]).parent)
        from lab_run import launch, state

        require(state()["room"] == gateway["room"], "different lab")
        with contextlib.redirect_stdout(io.StringIO()):
            return launch(project, "按冻结的 PRD、夹具和验收计划执行，回写测试、发布及版本证据。")

    def waiting(self):
        require(time.monotonic() < self.deadline, "task timeout, inspect the room and workshop")
        time.sleep(min(1, max(0, self.deadline - time.monotonic())))

    def select(self, project, row):
        self.phase = "task_selection"
        ident = self.opts.run
        if self.opts.lab:
            ident = self.launch(project["id"])
        elif self.cmd == "run-project" and not ident:
            require(
                self.mode == "live", "supply --lab for isolated rehearsal or --run for an existing task"
            )
            print(
                "Waiting for a new Hagency request and Human approval for " + project["id"],
                file=sys.stderr,
                flush=True,
            )
            seen = {r["id"] for r in self.app("status")}
            while not ident:
                self.waiting()
                found = [
                    r["id"]
                    for r in self.app("status")
                    if r["project"]["id"] == project["id"] and r["id"] not in seen
                ]
                require(len(found) <= 1, "multiple candidate tasks, specify --run")
                if found:
                    ident = found[0]
        if not ident:
            runs = self.app("status")
            found = [r for r in runs if r["project"]["id"] == project["id"] and r["stage"] == "complete"]
            require(found, "no completed task, specify --run")
            ident = max(found, key=lambda r: r["updated_ms"])["id"]
        row["run"] = ident
        if self.cmd == "run-project":
            row["activation"] = (
                "loopback_fixture"
                if self.opts.lab
                else ("existing_request" if self.opts.run else "new_room_request")
            )
        self.phase = "wait_for_completion"
        submitted = False
        while True:
            s = self.app("status", ident)
            r = s["run"]
            require(
                r["project"] == project and r["mode"] == self.mode and r["id"] == ident,
                "task or baseline mismatch",
            )
            row["stage"] = r["stage"]
            row["execution_started_ms"] = r["started_ms"]
            row["last_transition_ms"] = r["updated_ms"]
            row["final_sha"] = (r.get("build") or {}).get("sha")
            if self.opts.project:
                self.report["final_sha"] = row["final_sha"]
            require(
                r["stage"] not in ("manual", "failed", "needs_revision"),
                "manual action required in Hagency",
            )
            if self.cmd == "rollback" and not submitted:
                self.rollback(r)
                submitted = True
                self.phase = "wait_for_rollback"
                self.waiting()
                continue
            if r["stage"] in TERMINAL and (not submitted or r["stage"] == "rolled_back"):
                if not r["input"]["matrix"] or current_index(self.home, r):
                    break
            if self.cmd not in ("rollback", "run-project") and r["stage"] not in TERMINAL:
                raise Failure("no completed evidence, run-project can wait for completion")
            self.waiting()
        return r

    def rollback(self, r):
        self.phase = "rollback"
        require(
            r["stage"] == "complete" and r["deployment"]["previous"],
            "a completed task and previous healthy version are required",
        )
        require(
            self.mode == "rehearsal" or os.getenv("GITFAB_LIVE_WRITE") == "authorized",
            "live publication disabled",
        )
        require(
            current_index(self.home, r) or not r["input"]["matrix"],
            "retain the signed original index first",
        )
        d = r["deployment"]
        health(r["project"]["port"], dict(version=d["tag"], sha=d["sha"], project=r["project"]["id"]))
        payload = dict(
            run=r["id"], version=r["version"], key=self.id.removeprefix("ac-"), action={"op": "rollback"}
        )
        url = f"http://127.0.0.1:{self.cfg['bind_port']}/api/decision"
        headers = {
            "Content-Type": "application/json",
            "Authorization": "Bearer " + read_private(self.home / "operator.token"),
        }
        with HTTP.open(
            Request(url, data=json.dumps(payload).encode(), headers=headers), timeout=20
        ) as res:
            require(
                res.status == 200 and json.load(res)["stage"] == "rollback_ready",
                "rollback was not accepted",
            )

    def verify(self, run, row):
        ident = run["id"]
        self.phase = "events"
        events = self.home / "memory" / ident / "events.jsonl"
        evidence = self.app("verify", ident)
        invoke(self.bin / "gitfab", "verify", "--keys", self.keys, events)
        row.update(
            history=sha(events.read_bytes()),
            events=evidence["events_by_schema"],
            ledger=evidence["ledger_digest"],
        )
        if self.opts.negative:
            row["negative"] = negatives(self.bin, self.keys, events)
        self.phase = "archive"
        with tempfile.TemporaryDirectory(dir=self.home) as tmp:
            root = Path(tmp)
            file = root / (ident + ".tar.gz")
            exported = self.app("export", ident, "--out", file)
            if run["input"]["matrix"]:
                index = current_index(self.home, run)
                require(index, "task index missing")
                write(root / (ident + ".index.json"), index)
                if self.cmd in ("run-project", "verify-events", "verify-release"):
                    self.phase = "room_readback"
                    anchors = self.app("anchors", ident)
                    write(root / (ident + ".anchors.json"), anchors)
                    self.phase = "archive"
            report, rows, data, _ = inspect_bundle(self.bin, file, self.keys)
            require(
                sha(file.read_bytes()) == exported["bundle_digest"] == report["bundle_digest"]
                and data == events.read_bytes()
                and report["run"] == ident
                and report["sha"] == row["final_sha"],
                "bundle mismatch",
            )
            require(
                not run["input"]["matrix"] or report.get("board_id") and report.get("index_digest"),
                "board readback missing",
            )
            if self.mode == "live":
                require(
                    run["input"]["matrix"]
                    and report["matrix"]
                    and report["runner"] in ("linux/amd64", "linux/x86_64"),
                    "missing native execution or Matrix readback",
                )
            row.update(
                board=report["board_id"],
                anchors=report.get("anchors_digest"),
                thread_pairs=report.get("thread_pairs"),
                archive=report["bundle_digest"],
                index=report.get("index_digest"),
                signatures=report["key_events"],
                tests=report["tests"],
                blackbox=report["blackbox"],
                tokens=report["tokens"],
                release=report["version"],
            )
            if self.cmd == "verify-events":
                return
            if self.cmd == "verify-ledger":
                require(row["project_id"] == "DEMO-05", "use DEMO-05 for independent verification")
                self.phase = "ledger"
                row["recomputed"] = ledger(rows)
                require(
                    evidence["token_total"] == row["recomputed"]["total"]
                    and all(
                        evidence[k] == v for k, v in row["recomputed"].items() if k.startswith("by_")
                    ),
                    "independent ledger mismatch",
                )
                row["challenge"] = challenge(report["image"], rows, self.keys)
                return
            self.phase = "release"
            verify_refs(self.home, run)
            require(report["review"] == "approve" and run["spec"]["approved_by"], "approval missing")
            require(
                report.get("cargo_packages") and report.get("cargo_lock"), "missing locked Cargo graph"
            )
            row.update(
                sbom=report["sbom"],
                cargo_packages=report["cargo_packages"],
                dependency_edges=report["dependency_edges"],
                licenses_unknown=report["cargo_licenses_unknown"],
                cargo_lock=report["cargo_lock"],
                image=report["image"],
            )
            self.phase = "registry"
            require(
                self.cfg.get("registry")
                and report["image_ref"].startswith(self.cfg["registry"].rstrip("/") + "/"),
                "not a registry release",
            )
            row["registry_chain"] = {}
            row["manifest"] = registry_read(
                report["image_ref"], report["image"], report["platform"], row["registry_chain"]
            )
            if self.cmd in ("run-project", "verify-blackbox"):
                self.phase = "blackbox"
                checks = json.loads(
                    invoke(
                        sys.executable,
                        "-B",
                        REPO / "acceptance/lib/container_check.py",
                        REPO / "acceptance/fixtures" / report["project"] / "cases.json",
                        report["image"],
                        "--release",
                        report["version"],
                        "--sha",
                        report["sha"],
                    )
                )
                require(
                    checks["ok"]
                    and sum(section["passed"] for section in checks["sections"].values())
                    == report["blackbox"],
                    "black box results differ",
                )
                row["retest"] = checks
            if self.cmd == "verify-blackbox":
                return
            self.phase = "probe"
            target = run.get("restored") or run["rollback"] or run["deployment"]
            if run.get("restored"):
                require(all(target[k]==run["deployment"][k] for k in
                    ("tag","sha","image","image_ref","sbom_digest")), "restore mismatch")
                row["recovered_receipt"] = target["receipt_id"]
            elif run["rollback"]:
                require(
                    target["tag"] == run["deployment"]["previous"],
                    "rollback does not match recorded predecessor",
                )
                require(
                    target["image_ref"].startswith(self.cfg["registry"].rstrip("/") + "/"),
                    "rollback registry mismatch",
                )
                row["restored_registry_chain"] = {}
                row["restored_manifest"] = registry_read(
                    target["image_ref"],
                    target["image"],
                    report["platform"],
                    row["restored_registry_chain"],
                )
                row["restored_sbom"] = target["sbom_digest"]
            row["probe"] = health(
                run["project"]["port"],
                {"project": report["project"], "version": target["tag"], "sha": target["sha"]},
            )
            row["active_sha"] = target["sha"]

    def run(self):
        args = self.opts
        require(1 <= args.timeout <= 86400, "timeout outside 1..86400")
        require(not args.run or re.fullmatch(r"gf-[a-f0-9]{20}", args.run), "invalid task ID")
        require(
            not args.lab or self.cmd == "run-project" and not args.run,
            "--lab only launches a new project",
        )
        require(
            not args.negative or self.cmd == "verify-events", "--negative only applies to verify-events"
        )
        require(
            self.cmd != "rollback" or args.run,
            "rollback requires --run for the current deployed version",
        )
        require(not args.run or self.cmd != "preflight", "preflight checks a baseline, not a run")
        require(
            args.project or self.cmd in ("preflight", "verify-events"), "specify DEMO-01 through DEMO-05"
        )
        require(not args.backend or args.project, "--backend requires a project")
        require((self.home / "config.json").is_file(), "no configured profile at --home")
        self.cfg = json.loads((self.home / "config.json").read_bytes())
        self.mode = self.cfg["mode"]
        require(self.mode in ("rehearsal", "live"), "unknown mode")
        self.report["mode"] = self.mode
        self.phase = "environment"
        self.report["environment"] = summary()
        self.report["entrypoint_sha256"] = sha((REPO / "acceptance" / (self.cmd + ".sh")).read_bytes())
        self.report["driver_sha256"] = sha(Path(__file__).read_bytes())
        self.report["binary_sha256"] = {
            name: sha((self.bin / name).read_bytes()) for name in BINS if (self.bin / name).is_file()
        }
        configured = (
            self.app("status", args.run)["run"]["project"]["id"]
            if args.run and not args.project
            else args.project
        )
        selected = [p for p in self.cfg["projects"] if not configured or p["id"] == configured]
        require(
            selected
            and all(
                p["id"] in PROJECTS
                and re.fullmatch(r"[a-zA-Z0-9_.-]+/[a-zA-Z0-9_.-]+", p["repo"])
                and re.fullmatch(r"[a-f0-9]{40}", p["baseline"])
                for p in selected
            ),
            "unknown project or invalid baseline",
        )
        if len(selected) == 1:
            p = selected[0]
            self.report.update(project_id=p["id"], repo=p["repo"], baseline_sha=p["baseline"])
        if args.require_live or self.mode == "live":
            require(self.mode == "live", "live evidence requested, rehearsal supplied")
            require(
                self.report["environment"]["native_x86_64_linux"],
                "native x86_64 Linux required for formal execution",
            )
        self.phase = "backend"
        require(
            not args.backend or selected[0]["backend"] == args.backend, "backend does not match baseline"
        )
        if self.cmd == "preflight":
            self.preflight(selected)
            return
        for project in selected:
            row = self.record(project)
            self.inputs(project)
            run = self.select(project, row)
            if len(selected) == 1:
                self.report["final_sha"] = row["final_sha"]
            self.verify(run, row)

    def execute(self):
        try:
            self.run()
            self.report["ok"] = True
        except (Exception, KeyboardInterrupt) as e:
            # Never copy child stderr, credentials, absolute paths or upstream payloads into reports.
            self.report["failure_stage"] = self.phase
            self.report["reason"] = str(e) if isinstance(e, Failure) else type(e).__name__
        self.report["ended_at"] = now()
        self.report["duration_ms"] = round((time.monotonic() - self.start) * 1000)
        try:
            self.out.mkdir(parents=True, exist_ok=True)
            with (self.out / (self.id + ".json")).open("x") as out:
                json.dump(self.report, out, ensure_ascii=False, indent=2)
                out.write("\n")
        except OSError:
            self.report.update(ok=False, failure_stage="save_report", reason="failed to persist report")
        print(json.dumps(self.report, ensure_ascii=False, indent=2))
        return 0 if self.report["ok"] else 1


if __name__ == "__main__":
    os.umask(0o077)
    sys.exit(Acceptance(parse()).execute())
