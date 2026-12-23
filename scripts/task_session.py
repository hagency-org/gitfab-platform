"""Bounded DEMO-02 sessions. Browser input can never choose a host, image or container."""

import hashlib
import json
import re
import secrets
import time

from mdcheck_probe import RESTRICTIONS

LABEL = "io.gitfab.demo02.session"
LIFETIME = 15 * 60
MAX_SESSIONS = 8
MAX_TASKS = 100


def require(flag):
    if not flag:
        raise ValueError("清单请求无效、副本已过期或运行版本发生变化")


def validate(action, text):
    require(
        isinstance(action, dict) and not set(action) - {"op", "session", "id", "filter"}
    )
    op = action.get("op")
    session = action.get("session")
    item = action.get("id")
    require(
        op in ("start", "list", "add", "get", "complete", "delete", "close", "view")
    )
    if op == "view":
        require(action.get("filter") in ("all", "open", "done"))
    else:
        require("filter" not in action)
    if op == "start":
        require(session is None)
    else:
        require(isinstance(session, str) and re.fullmatch("[0-9a-f]{32}", session))
    if op in ("get", "complete", "delete"):
        require(type(item) is int and 0 < item < 2**53)
    else:
        require(item is None)
    if op == "add":
        require(isinstance(text, str) and 0 < len(text.strip()) <= 200)
    else:
        require(text is None)


def containers(docker, label):
    raw = docker("ps", "--no-trunc", "-q", "--filter", "label=" + label).stdout
    ids = raw.decode().splitlines()
    require(all(re.fullmatch("[0-9a-f]{64}", item) for item in ids))
    return ids


def start(docker, image, label):
    require(len(containers(docker, LABEL)) < MAX_SESSIONS)
    # A fixed in-container deadline survives a closed tab or a workshop crash.
    # The parent shell waits for timeout rather than running the server as PID 1.
    cid = (
        docker(
            "run",
            "-d",
            *RESTRICTIONS,
            "--label",
            label,
            "-p",
            "127.0.0.1::8080",
            "--entrypoint",
            "/bin/sh",
            image,
            "-c",
            f"timeout -s KILL {LIFETIME} /usr/local/bin/demo02 serve; exit $?",
        )
        .stdout.decode()
        .strip()
    )
    require(re.fullmatch("[0-9a-f]{64}", cid))
    return cid


def close(docker, cid):
    # The ID was just resolved by the session label or returned by our own create.
    docker("container", "stop", "-t", "1", cid, check=False)
    # With --rm the daemon can finish removing the container after stop returns.
    for _ in range(25):
        if docker("container", "inspect", cid, check=False).returncode != 0:
            return
        time.sleep(0.08)
    raise ValueError("临时副本尚未关闭")


def connect(docker, req, cid, version, new):
    binding = docker("port", cid, "8080/tcp").stdout.decode().strip()
    require(re.fullmatch(r"127[.]0[.]0[.]1:[0-9]+", binding))
    port = int(binding.split(":")[1])
    require(1024 <= port <= 65535)
    for _ in range(45 if new else 1):
        try:
            require(req(port, "/version") == version)
            return port
        except OSError:
            time.sleep(0.1)
    raise ValueError("临时清单未就绪")


def apply(req, port, action, title):
    op = action["op"]
    before = req(port, "/tasks")
    require(isinstance(before, list) and len(before) <= MAX_TASKS)
    if op == "view":
        scope = action["filter"]
        require(scope in ("all", "open", "done"))
        require(all(type(t["completed"]) is bool for t in before))
        done = sum(t["completed"] for t in before)
        counts = {"all": len(before), "open": len(before) - done, "done": done}
        expected = [
            t for t in before if scope == "all" or t["completed"] == (scope == "done")
        ]
        view = req(port, "/tasks/view/" + scope)
        require(
            view == {"items": expected, "counts": counts}
            and all(type(n) is int for n in view["counts"].values())
            and req(port, "/tasks") == before
        )
        return dict(view, filter=scope)
    if op in ("list", "start"):
        require(op != "start" or not before)
        return {"items": before}
    if op == "add":
        require(len(before) < MAX_TASKS)
        raw = json.dumps({"title": title.strip()}, ensure_ascii=False).encode()
        new = req(port, "/tasks", "POST", raw, 201)
        require(new["title"] == title.strip() and new["completed"] is False)
        require(req(port, "/tasks/" + str(new["id"])) == new)
        result = {"item": new, "code": 201}
    else:
        path = "/tasks/" + str(action["id"])
        old = req(port, path)
        require(old["id"] == action["id"] and old in before)
        if op == "get":
            return {"items": before, "item": old, "code": 200}
        if op == "complete":
            updated = req(port, path + "/complete", "POST", b"")
            require(updated == dict(old, completed=True) and req(port, path) == updated)
            result = {"item": updated, "code": 200}
        else:
            require(op == "delete")
            require(req(port, path, "DELETE", None, 204) is None)
            require(req(port, path, code=404)["error"] == "not_found")
            result = {"code": 204, "after_delete": 404}
    result["items"] = req(port, "/tasks")
    if op == "delete":
        require(result["items"] == [t for t in before if t["id"] != action["id"]])
    else:
        require(result["items"].count(result["item"]) == 1)
    return result


def run_session(task, docker, req):
    action, text = task["task"], task.get("text")
    validate(action, text)
    new = action["op"] == "start"
    session = secrets.token_hex(16) if new else action["session"]
    context = [task[k] for k in ("run", "revision", "image", "sha", "tag")]
    label = (
        LABEL
        + "="
        + hashlib.sha256(json.dumps([*context, session]).encode()).hexdigest()
    )
    if new:
        cid = start(docker, task["image"], label)
    else:
        matches = containers(docker, label)
        if action["op"] == "close" and not matches:
            return {"closed": True}
        require(len(matches) == 1)
        cid = matches[0]
    ready = False
    try:
        require(
            docker("inspect", "--type=container", "--format", "{{.Image}}", cid)
            .stdout.decode()
            .strip()
            == task["image"]
        )
        if action["op"] == "close":
            close(docker, cid)
            return {"closed": True}
        port = connect(
            docker, req, cid, {"git_sha": task["sha"], "version": task["tag"]}, new
        )
        result = apply(req, port, action, text)
        if new:
            result.update(session=session, lifetime_secs=LIFETIME)
        ready = True
        return result
    finally:
        if new and not ready:
            close(docker, cid)
