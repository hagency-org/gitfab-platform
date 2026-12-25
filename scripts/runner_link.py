"""Narrow transport for one Linux operation. No Matrix or forge credentials on the runner."""

import base64
import contextlib
import fcntl
import json
import os
import re
import stat
import subprocess
import tempfile

import resolution
from pathlib import Path

from setup import sha

from production import DIGEST, SHA, fingerprint, git, require, snapshot, verify

SCHEMA = "gitfab.linux.v1"
MAX_PACKET = 20_000_000
MAX_FILE = 2_000_000
MAX_PROJECT = 12_000_000
TASK = re.compile(r"gf-[0-9a-f]{20}")


def project_id(value):
    require(isinstance(value, str) and re.fullmatch(r"DEMO-0[1-5]", value), "invalid dispatch project")
    return value


@contextlib.contextmanager
def project_lease(home, role, project):
    """A legacy process owns the whole service. Scoped processes share that barrier."""
    require(role in {"job", "linux", "delivery"}, "invalid service")
    with (home / (role + ".lock")).open("a") as service:
        if project is None:
            fcntl.flock(service, fcntl.LOCK_EX | fcntl.LOCK_NB)
            yield
            return
        fcntl.flock(service, fcntl.LOCK_SH | fcntl.LOCK_NB)
        with (home / (role + "-" + project_id(project) + ".lock")).open("a") as slot:
            fcntl.flock(slot, fcntl.LOCK_EX | fcntl.LOCK_NB)
            yield


def encode(value):
    return json.dumps(
        value, ensure_ascii=False, sort_keys=True, separators=(",", ":"), allow_nan=False
    ).encode()


def strict(raw):
    def check(pairs):
        obj = dict(pairs)
        require(len(obj) == len(pairs), "duplicate JSON key")
        return obj

    require(0 < len(raw) <= MAX_PACKET, "invalid packet size")
    return json.loads(raw, object_pairs_hook=check)


def private(path, *, executable=False):
    """Only a fixed operator-provided file may select a host or an executable."""
    path = Path(path)
    info = path.lstat()
    require(
        path.is_absolute()
        and stat.S_ISREG(info.st_mode)
        and info.st_uid == os.getuid()
        and not info.st_mode & 0o077
        and (not executable or info.st_mode & 0o100),
        "unsafe operator file",
    )
    return path


def transport(program, request, *, timeout=1500):
    data = encode(request)
    require(len(data) <= MAX_PACKET, "oversized request")
    env = {k: os.environ[k] for k in ("HOME", "USER", "PATH", "LANG", "TMPDIR") if k in os.environ}
    with tempfile.TemporaryFile() as out:
        proc = subprocess.run(
            [private(program, executable=True)],
            env=env,
            input=data,
            stdout=out,
            stderr=subprocess.DEVNULL,
            timeout=timeout,
            check=False,
        )
        require(proc.returncode == 0, "private transport failed")
        out.seek(0)
        return strict(out.read(MAX_PACKET + 1))


def b64(body):
    return base64.b64encode(body).decode("ascii")


def unpack(data, maximum):
    require(isinstance(data, str) and 0 < len(data) <= 4 * ((maximum + 2) // 3), "invalid object size")
    raw = base64.b64decode(data, validate=True)
    require(len(raw) <= maximum, "oversized object")
    return raw


def git_env():
    return {
        "PATH": os.environ["PATH"],
        "GIT_CONFIG_GLOBAL": os.devnull,
        "GIT_CONFIG_NOSYSTEM": "1",
        "GIT_TERMINAL_PROMPT": "0",
        "LC_ALL": "C",
    }


def checked_tree(folder, incoming, commit, project, *, merge_target=None):
    """Reconstruct only submitted objects in a disposable bare Git database.

    Neither a supplied filename nor executable mode ever reaches the worktree.
    Verify object IDs, expected parent, protected inputs and paths before export.
    """
    require(SHA.fullmatch(commit), "bad commit")
    entries = incoming["files"]
    require(isinstance(entries, dict) and 1 <= len(entries) <= 240, "bad tree size")
    folder = Path(folder)

    def object_git(*args, body=b""):
        return subprocess.run(
            ["git", "-c", "core.hooksPath=/dev/null", *args],
            cwd=folder,
            env=git_env(),
            input=body,
            capture_output=True,
            timeout=25,
            check=True,
        ).stdout.strip()

    object_git("init", "-q", "--bare", "--object-format=sha1")
    size = 0
    index = bytearray()
    for name, data in sorted(entries.items()):
        require(
            re.fullmatch(r"[\w.-]+(?:/[\w.-]+)*", name)
            and not set(name.split("/")) & {".", ".."}
            and len(name.encode()) < 240,
            "bad path",
        )
        raw = b"" if data == "" else unpack(data, MAX_FILE)
        size += len(raw)
        require(size <= MAX_PROJECT, "project too large")
        blob = object_git("hash-object", "-w", "--stdin", body=raw)
        index.extend(b"100644 " + blob + b"\t" + name.encode() + b"\0")
    object_git("update-index", "-z", "--index-info", body=index)
    tree = object_git("write-tree").decode()
    header = unpack(incoming["commit"], 32768)
    require(header.startswith(("tree " + tree + "\n").encode()), "wrong Git tree")
    if commit != project["baseline"]:
        parents = [incoming["parent"]]
        if merge_target is not None:
            require(merge_target not in (project["baseline"], commit, parents[0]), "bad second parent")
            parents.append(merge_target)
        require(all(SHA.fullmatch(v) for v in parents), "invalid parent")
        prefix = f"tree {tree}\n" + "".join(f"parent {v}\n" for v in parents)
        require(
            header.startswith(prefix.encode())
            and header.split(b"\n\n", 1)[0].count(b"\nparent ") == len(parents),
            "commit does not match submitted tree or parent",
        )
    require(
        object_git("hash-object", "-w", "--stdin", "-t", "commit", body=header).decode() == commit,
        "commit identity mismatch",
    )
    files = snapshot(folder, commit)
    require(len(files) == len(entries), "incomplete object set")
    verify(files, project)
    return files


def candidate(code, commit, run):
    project = run["project"]
    files = snapshot(code, commit)
    verify(files, project)
    parent = run["build"]["sha"] if run["round"] else project["baseline"]
    parents = [parent]
    review = run.get("review") or {}
    record = review.get("integration")
    if record is not None:
        require(run["round"] > 0 and review["verdict"] == "reject", "no authorized rework")
        target = resolution.binding(record, parent, run["spec"]["digest"], project["baseline"])
        require(resolution.plan(code, project, parent, target, run["spec"]["digest"]) == record,
                "integration decision changed")
        parents.append(target)
    require(git(code, "show", "-s", "--format=%P", commit).decode().split() == parents, "changed parent")
    return {
        **({"integration": record} if record is not None else {}),
        "files": {name: b64(data) for name, data in files.items()},
        "commit": b64(git(code, "cat-file", "commit", commit)),
        "parent": parent,
    }


def binding(run, operation, commit, image):
    project = run["project"]
    return {
        "schema": SCHEMA,
        "op": operation,
        "id": run["id"],
        "project": project["id"],
        "repo": project["repo"],
        "backend": project["backend"],
        "baseline": project["baseline"],
        "spec": run["spec"]["digest"],
        "contract": sha(encode(project["production"])),
        "cases": project["tests_digest"],
        "sha": commit,
        "round": run["round"],
        "image": image,
    }


def check_request(message, config):
    keys = {
        "schema",
        "op",
        "id",
        "project",
        "repo",
        "backend",
        "baseline",
        "spec",
        "contract",
        "cases",
        "sha",
        "round",
        "image",
    }
    op = message["op"]
    required = {
        "test": {"candidate", "control"},
        "deploy": {"tested_image", "report"},
        "rollback": {"receipt_id", "previous"},
        "restore": {"receipt_id", "previous", "target", "tested_image"},
    }
    require(
        op in required and set(message) == keys | required[op], "unknown operation or unexpected fields"
    )
    require(
        message["schema"] == SCHEMA
        and TASK.fullmatch(message["id"])
        and re.fullmatch(r"DEMO-0[1-5]", message["project"])
        and SHA.fullmatch(message["sha"])
        and DIGEST.fullmatch(message["spec"])
        and type(message["round"]) is int
        and 0 <= message["round"] <= 2
        and message["image"] == config["image"]
        and DIGEST.fullmatch(config["image"]),
        "invalid task or toolchain",
    )
    matches = [p for p in config["projects"] if p["id"] == message["project"]]
    require(len(matches) == 1, "unregistered project")
    project = matches[0]
    require(
        project["repo"] == message["repo"]
        and project["backend"] == message["backend"]
        and project["baseline"] == message["baseline"] != message["sha"]
        and sha(encode(project["production"])) == message["contract"]
        and project["tests_digest"] == message["cases"],
        "wrong project binding",
    )
    return project


def exchange(request):
    response = transport(os.environ["GITFAB_RUNNER_TRANSPORT"], request)
    require(
        response.get("request") == sha(encode(request)) and response["schema"] == SCHEMA,
        "runner response belongs to a different job",
    )
    return response["result"]


def test_project(code, commit, run, image):
    import delivery_checks

    req = binding(run, "test", commit, image)
    req["candidate"] = candidate(code, commit, run)
    project = run["project"]
    req["control"] = baseline_objects(code, project)
    result = exchange(req)
    state = delivery_checks.validate(
        result["project_ci"],
        project,
        commit,
        git(code, "rev-parse", commit + "^{tree}").decode().strip(),
        req["spec"],
        image,
    )
    if state == "success":
        prior = fingerprint(snapshot(code, project["baseline"]), protected_only=False)
        require(result["project_ci"]["increment"]["before"]["source"] == prior, "baseline source drift")
    require(
        result.get("integration") == req["candidate"].get("integration")
        and result["sha"] == commit
        and result["spec_digest"] == req["spec"]
        and result["cases_digest"] == req["cases"]
        and result["platform"] == "linux/amd64"
        and result["project_ci"]["source_digest"]
        == fingerprint(snapshot(code, commit), protected_only=False)
        and (
            not result["passed"]
            or state == "success"
            and result["blackbox"]["ok"]
            and result["exit_code"] == 0
            and DIGEST.fullmatch(result["tested_image"])
        ),
        "runner evidence mismatch",
    )
    return result


def restore_evidence(output, request, result):
    """Accept just the four named files. Cryptographic checks run against the pinned runner key."""
    deployment = result["deployment"]
    restore = request["op"] == "restore"
    rollback = request["op"] == "rollback" or restore
    prefix = "restore-" if restore else "rollback-" if rollback else ""
    name = prefix + "receipt.json"
    files = result["artifacts"]
    receipt = strict(unpack(files[name], 131072))
    sbom = receipt["sbom_ref"]
    require(re.fullmatch(r"sbom/[A-Za-z0-9_.-]{1,120}\.spdx\.json", sbom), "bad SBOM path")
    document = prefix + sbom.split("/")[1]
    require(
        set(files) == {name, document, document + ".sig", document + ".sha256"}, "wrong release files"
    )
    require(
        receipt["project_id"] == request["project"]
        and receipt["repo_ref"] == request["repo"]
        and receipt["git_backend"] == request["backend"]
        and receipt["release_id"] == deployment["receipt_id"]
        and receipt["commit_sha"] == deployment["sha"] == receipt["healthcheck"]["git_sha"]
        and receipt["tag"] == deployment["tag"] == receipt["healthcheck"]["version"]
        and receipt["image_digest"] == deployment["image"]
        and receipt["sbom_digest"]
        == deployment["sbom_digest"]
        == sha(unpack(files[document], MAX_FILE))
        and receipt["healthcheck"]["result"] == "passed"
        and receipt["healthcheck"]["exit_code"] == 0,
        "runner receipt changed",
    )
    if rollback:
        require(
            receipt["rollback"]["from_release_id"] == request["receipt_id"]
            and receipt["rollback"]["result"] == "passed"
            and receipt["tag"] == request["previous"],
            "wrong rollback",
        )
        if restore:
            require(
                receipt["rollback"]["target_release_id"] == request["target"]
                and receipt["rollback"]["exit_code"] == 0
                and receipt["task_id"] == request["id"]
                and receipt["commit_sha"] == request["sha"]
                and receipt["image_digest"] == request["tested_image"]
                and receipt["release_id"] not in (request["receipt_id"], request["target"]),
                "wrong restore",
            )
    else:
        require(
            receipt["task_id"] == request["id"]
            and receipt["commit_sha"] == request["sha"]
            and receipt["image_digest"] == request["tested_image"],
            "wrong release",
        )
    for file, data in files.items():
        (output / file).write_bytes(unpack(data, MAX_FILE))
    return deployment


def baseline_objects(code, project):
    commit = project["baseline"]
    files = snapshot(code, commit)
    verify(files, project)
    return {
        "files": {n: b64(v) for n, v in files.items()},
        "commit": b64(git(code, "cat-file", "commit", commit)),
    }


def check_baseline(code, project, image):
    """Offline project checks only. This call never submits or approves a task."""
    import delivery_checks

    commit = project["baseline"]
    files = snapshot(code, commit)
    verify(files, project)
    request = {
        "schema": SCHEMA,
        "op": "baseline",
        "project": project["id"],
        "baseline": commit,
        "candidate": {
            "files": {n: b64(v) for n, v in files.items()},
            "commit": b64(git(code, "cat-file", "commit", commit)),
        },
    }
    report = exchange(request)
    tree = git(code, "rev-parse", commit + "^{tree}").decode().strip()
    require(
        delivery_checks.validate(report, project, commit, tree, None, image) == "success"
        and report["source_digest"] == fingerprint(files, protected_only=False),
        "remote project checks failed",
    )
    return report
