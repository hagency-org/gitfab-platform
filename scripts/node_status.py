"""Restricted probes over the existing SSH transports. They cannot enqueue or approve work."""

import contextlib
import fcntl
import os
import re
import secrets
import subprocess
import tempfile
import threading
import time

from runner_link import SCHEMA, encode, private, strict, transport
from setup import sha

from production import DIGEST, require

STATUS = "gitfab.probe.v1"
INTERVAL = 15


def session():
    """Only identify our own pane, never return names, commands, titles or screen contents."""
    pane = os.environ.get("TMUX_PANE", "")
    if not os.environ.get("TMUX") or not re.fullmatch(r"%\d{1,8}", pane):
        return None
    try:
        result = subprocess.run(
            ["tmux", "display-message", "-p", "-t", pane, "#{session_id} #{pane_id}"],
            timeout=1,
            capture_output=True,
            check=True,
        )
        match = re.fullmatch(rb"\$([0-9]{1,8}) %([0-9]{1,8})\n?", result.stdout)
        if match and int(match[2]) == int(pane[1:]):
            return {"session": int(match[1]), "pane": int(match[2])}
    except (OSError, subprocess.SubprocessError):
        pass
    return None


def valid_pane(pane):
    return pane is None or (
        isinstance(pane, dict)
        and set(pane) == {"session", "pane"}
        and all(type(v) is int and 0 <= v < 100_000_000 for v in pane.values())
    )


def runner_scope(config, image):
    return sha(
        encode(
            {
                "platform": config["platform"],
                "projects": config["projects"],
                "image": image,
            }
        )
    )


def ping(config, nonce):
    return {
        "schema": SCHEMA,
        "op": "probe",
        "scope": runner_scope(config, config["nodes"]["image"]),
        "nonce": nonce,
    }


def reply(message, config):
    image = config["image"]
    require(
        set(message) == {"schema", "op", "scope", "nonce"}
        and message["schema"] == SCHEMA
        and message["op"] == "probe"
        and re.fullmatch(r"[0-9a-f]{32}", message["nonce"])
        and DIGEST.fullmatch(image)
        and message["scope"] == runner_scope(config, image),
        "invalid Linux observation scope",
    )
    result = subprocess.run(
        ["docker", "image", "inspect", "--format", "{{.Id}}", image],
        capture_output=True,
        timeout=4,
        check=True,
    )
    require(result.stdout.strip() == image.encode(), "unavailable project image")
    return {"schema": SCHEMA, "request": sha(encode(message)), "tmux": session()}


def store(path, data):
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as tmp:
        tmp.write(encode(data))
        tmp.flush()
        os.fsync(tmp.fileno())
    os.replace(tmp.name, path)


def now():
    return int(time.time() * 1000)


def office(home, req, scope):
    """The coordinator timestamps each challenge and accepts a response at most once."""
    require(req["scope"] == scope and DIGEST.fullmatch(scope), "different coordinator")
    file = home / "probe-challenge.json"
    with (home / "probe.lock").open("a") as fd:
        fcntl.flock(fd, fcntl.LOCK_EX)
        stamp = now()
        basic = {"schema", "op", "scope"}
        if req["op"] == "challenge":
            require(set(req) == basic, "invalid challenge")
            issued = {"nonce": secrets.token_hex(16), "scope": scope, "at": stamp}
            store(file, issued)
            return issued
        require(
            set(req) == basic | {"nonce", "worker", "linux"}
            and req["op"] == "report"
            and valid_pane(req["worker"]),
            "invalid response",
        )
        previous = strict(private(file).read_bytes())
        require(
            previous["scope"] == scope
            and previous["nonce"] == req["nonce"]
            and 0 <= stamp - previous["at"] <= 20000,
            "obsolete or unrelated probe",
        )
        runner = req["linux"]
        if runner is not None:
            require(
                set(runner) == {"tmux", "elapsed"}
                and valid_pane(runner["tmux"])
                and type(runner["elapsed"]) is int
                and 0 <= runner["elapsed"] <= 15000,
                "invalid Linux response",
            )
        result = {
            "schema": STATUS,
            "scope": scope,
            "at": stamp,
            "worker": req["worker"],
            "linux": runner,
            "roundtrip": stamp - previous["at"],
        }
        file.unlink()
        store(home / "probe.json", result)
        return result


def measure(config, scope, dispatch):
    def ask(op, **extra):
        return transport(
            os.environ["GITFAB_OFFICE_TRANSPORT"],
            {"schema": dispatch, "op": op, "scope": scope, **extra},
            timeout=10,
        )

    task = ask("challenge")
    require(
        task["scope"] == scope and re.fullmatch(r"[0-9a-f]{32}", task["nonce"]),
        "incorrect challenge",
    )
    msg = ping(config, task["nonce"])
    start = time.monotonic()
    linux = None
    try:
        result = transport(os.environ["GITFAB_RUNNER_TRANSPORT"], msg, timeout=12)
        require(
            set(result) == {"schema", "request", "tmux"}
            and result["schema"] == SCHEMA
            and result["request"] == sha(encode(msg))
            and valid_pane(result["tmux"]),
            "incorrect runner response",
        )
        linux = {
            "tmux": result["tmux"],
            "elapsed": round((time.monotonic() - start) * 1000),
        }
    except (ValueError, OSError, KeyError, TypeError, subprocess.SubprocessError):
        # A working coordinator link and an unavailable runner are different observations.
        pass
    pane = session()
    out = ask("report", nonce=task["nonce"], linux=linux, worker=pane)
    require(
        out["scope"] == scope
        and out["schema"] == STATUS
        and out["linux"] == linux
        and out["worker"] == pane,
        "wrong coordinator readback",
    )
    return out


def start(config, scope, dispatch):
    def run():
        while True:
            with contextlib.suppress(
                OSError, TypeError, ValueError, KeyError, subprocess.SubprocessError
            ):
                measure(config, scope, dispatch)
            time.sleep(INTERVAL)

    threading.Thread(target=run, name="node-probe", daemon=True).start()
