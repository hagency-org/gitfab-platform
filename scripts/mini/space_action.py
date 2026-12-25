"""Office admin actions. Only public status, identity, Space and Agent summaries leave this process."""

import fcntl
import hashlib
import json
import os
import re
import sqlite3
import subprocess
import sys
import tempfile
import time
import urllib.request
from contextlib import closing
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from office_oauth import (
    API,
    BASE,
    N,
    Problem,
    S,
    Upstream,
    answer,
    begin,
    grant,
    http,
    init,
    read,
    require,
    save,
    session,
)

WORKSHOP = N / "workshop"
BINS = WORKSHOP / "bin"
ROOT = WORKSHOP / "source"
ACTIVE = S / "active.json"
PORT = 17870
PUBLIC = f"http://127.0.0.1:{PORT}"
LABEL = "org.hagency.gitfab-native-space"
DOMAIN = f"gui/{os.getuid()}"
ROLES = ("owner", "coordinator")


def pending(role):
    grant(role)
    return S / f"pending-{role}.json"


def current():
    return read(ACTIVE) if ACTIVE.is_file() else None


def worker_state(active):
    try:
        op = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect())
        with op.open(PUBLIC + "/api/state", timeout=2) as response:
            status = json.loads(response.read(2 * 1024 * 1024))
        if (
            status["mode"] == "live"
            and status.get("ui_only") is True
            and status.get("space") == active["space"]
            and status.get("hagency_project") == active["project"]
            and status.get("owner") == active["owner"]
            and status.get("coordinator") == active["coordinator"]
            and status.get("agents") == {k: active[k] for k in ("implementer", "reviewer")}
            and status.get("review_room") == active.get("review_room")
        ):
            return status
    except (ValueError, OSError, KeyError, TypeError):
        pass
    return {}


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args):
        return None


def state():
    d = {"origin": BASE}
    for role in ROLES:
        g, p = grant(role), pending(role)
        out = {}
        if g.is_file():
            out["mxid"] = read(g)["mxid"]
        elif p.is_file():
            data = read(p)
            if int(time.time()) >= data["expires"]:
                p.unlink()
            else:
                out["pending"] = {k: data[k] for k in ("href", "code", "expires")}
        d[role] = out
    active = current()
    if active:
        view = worker_state(active)
        d["active"] = {
            k: active[k] for k in ("space", "name", "project", "implementer", "reviewer", "folder")
        }
        if "review_room" in active:
            d["active"]["review_room"] = active["review_room"]
        d["active"]["ready"] = view.get("matrix") == "ready" and view.get("worker") == "ready"
    return d


def authorize(action, role):
    require(not current(), "请先停用当前工作空间。")
    p, g = pending(role), grant(role)
    if action == "start":
        require(not g.exists(), "该身份已完成授权。")
        require(not any(pending(r).exists() for r in ROLES if r != role), "请先完成或取消另一项授权。")
        save(p, begin())
    elif action == "poll" and p.is_file():
        data = read(p)
        try:
            if answer(role, data):
                p.unlink()
            else:
                save(p, data)
        except Upstream:
            save(p, data)
            raise
        except Problem:
            p.unlink(missing_ok=True)
            raise
    elif action in ("cancel", "forget"):
        p.unlink(missing_ok=True)
        if action == "forget":
            g.unlink(missing_ok=True)
    return state()


def catalog(role):
    proof, who = session(role)
    items = http(API + "/projects", token=proof)["projects"]
    choices = {}
    names = {}
    for p in items:
        project, space = p.get("id", ""), p.get("spaceId", "")
        if (
            not re.fullmatch(r"prj_[a-zA-Z0-9_]+", project)
            or not re.fullmatch(r"![^\s/?#]{1,254}", space)
            or p.get("active") is not True
            or p.get("archived")
        ):
            continue
        require(
            space not in choices and project not in choices.values(), "Hagency 项目登记重复，请先核对。"
        )
        choices[space] = project
        names[space] = str(p.get("name") or space)[:160]
    return who, choices, names


def shared():
    owner, first, names = catalog("owner")
    writer, second, _ = catalog("coordinator")
    require(owner != writer, "请使用独立的协调账号。")
    pairs = [(s, p) for s, p in first.items() if second.get(s) == p]
    return owner, writer, sorted(pairs), names


def options(data):
    space, project = data["space"], data["project"]
    owner, writer, pairs, names = shared()
    require((space, project) in pairs, "项目不属于双方共同可见的 Space，请刷新。")
    team = {
        "implementer": data.get("implementer", "@gitfab_pick_first:example.invalid"),
        "reviewer": data.get("reviewer", "@gitfab_pick_second:example.invalid"),
    }
    destination = {}
    if "review_room" in data:
        room = data["review_room"]
        require(
            isinstance(room, str) and room.startswith("!") and room != space and 2 <= len(room) <= 255,
            "请从当前 Space 选择有效的审查会话。",
        )
        destination["review_room"] = room
    return names[space], {
        "owner": owner,
        "hagency": {
            "base": BASE,
            "space": space,
            "project": project,
            "coordinator": writer,
            "token_file": str(grant("coordinator")),
            "reader_token_file": str(grant("owner")),
            "ui_only": True,
            "agents": team,
            **destination,
        },
        "registry": None,
        "public_url": PUBLIC,
        "bind_port": PORT,
        "timeout_secs": 1400,
    }


def environment():
    return {
        "GITFAB_ROOT": str(ROOT),
        "GITFAB_BIN_DIR": str(BINS),
        "PATH": f"{BINS}:{N}/bin:{Path.home()}/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin",
        "RUSTUP_TOOLCHAIN": "1.100.0",
        "AGENT_SPEC_BIN": str(BINS / "agent-spec"),
        "PYTHONDONTWRITEBYTECODE": "1",
        "CARGO_NET_OFFLINE": "true",
        "LANG": "en_US.UTF-8",
    }


def tool(cmd):
    p = subprocess.run(
        list(map(str, cmd)),
        cwd=ROOT,
        capture_output=True,
        timeout=125,
        check=False,
        env={"HOME": str(Path.home()), **environment()},
    )
    if p.returncode:
        reason = p.stderr.decode("utf-8", "replace")
        if "401" in reason or "403" in reason:
            raise Problem("当前身份没有项目访问权限，请核对授权、看板与 Agent 的可见范围。")
        if "Agent" in reason or "room" in reason:
            raise Problem("请核对两位 Agent 是否在同一有效的项目会话，以及双方能否访问该会话。")
        raise Problem("工坊预检未通过，请核对工作空间、成员和看板权限。")
    return json.loads(p.stdout)


def prepare(cfg, home, listing=False):
    commit = (WORKSHOP / "commit").read_text().strip()
    require(re.fullmatch("[a-f0-9]{40}", commit), "请核对工坊版本。")
    with tempfile.TemporaryDirectory(dir=S) as tmp:
        config = Path(tmp) / "options.json"
        save(config, cfg)
        cmd = [
            "/usr/bin/python3",
            "-B",
            ROOT / "scripts/live_setup.py",
            "--config",
            config,
            "--bin-dir",
            BINS,
            "--source-commit",
            commit,
            "--home",
            home or Path(tmp) / "profile",
        ]
        if listing:
            cmd.append("--list-agents")
        return tool(cmd)


def role_hint(mxid, display):
    """Follow Desktop's role badge convention. Names are never authorization."""

    def recognize(name):
        text = name.strip().lower()
        for role in ("final_reviewer", "coordinator", "implementer", "reviewer"):
            if text == role or text.endswith("_" + role):
                return role
        return None

    local = mxid.removeprefix("@").split(":", 1)[0]
    roles = {recognize(local), recognize(display or "")} - {None}
    if len(roles) == 1:
        role = roles.pop()
        if role in ("implementer", "reviewer"):
            return role
    return None


def roster(data):
    _, cfg = options(data)
    r = prepare(cfg, None, True)
    require(r.get("space") == data["space"] and r.get("project") == data["project"], "Space 发生变化。")
    return {
        "folder": r.get("projectFolder"),
        "channels": r.get("channels", []),
        "people": [
            {
                "name": str(m["displayName"] or m["puppetMxid"])[:160],
                "id": m["puppetMxid"],
                "suggested_role": role_hint(m["puppetMxid"], m["displayName"]),
            }
            for m in r["available"]
            if m.get("bindingState") == "active"
            and m.get("agentId")
            and m["puppetMxid"] not in (cfg["owner"], cfg["hagency"]["coordinator"])
        ],
    }


def service_loaded():
    cmd = ["/bin/launchctl", "print", DOMAIN + "/" + LABEL]
    return (
        subprocess.run(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False).returncode
        == 0
    )


def agent_path():
    return Path.home() / "Library/LaunchAgents" / (LABEL + ".plist")


def launch(home):
    import plistlib

    dest = agent_path()
    require(
        not dest.exists() and not dest.is_symlink() and not service_loaded(),
        "已有工坊进程，请先核对运行状态。",
    )
    plist = {
        "Label": LABEL,
        "ProgramArguments": [str(BINS / "gitfab-platform"), "--home", str(home), "serve"],
        "WorkingDirectory": str(ROOT),
        "RunAtLoad": True,
        "KeepAlive": {"SuccessfulExit": False},
        "ThrottleInterval": 10,
        "EnvironmentVariables": {
            **environment(),
            "GITFAB_LIVE_WRITE": "authorized",
            "HOME": str(Path.home()),
        },
        "StandardErrorPath": str(S / "worker.err"),
        "StandardOutPath": str(S / "worker.out"),
    }
    dest.parent.mkdir(parents=True, exist_ok=True)
    with dest.open("xb") as f:
        f.write(plistlib.dumps(plist))
    try:
        subprocess.run(
            ["/bin/launchctl", "bootstrap", DOMAIN, str(dest)], check=True, capture_output=True, timeout=15
        )
    except Exception:
        if not service_loaded():
            dest.unlink(missing_ok=True)
        raise


def enable(data):
    import socket

    require(not current() and not service_loaded(), "已有启用中的工作空间，请先停用。")
    with socket.socket() as probe:
        try:
            probe.bind(("127.0.0.1", PORT))
        except OSError:
            raise Problem("工坊监听端口已被其他程序占用，请检查 mini。") from None
    name, cfg = options(data)
    h = cfg["hagency"]
    require(
        len({cfg["owner"], h["coordinator"], *h["agents"].values()}) == 4,
        "确认人、协调账号、实现和审查 Agent 必须分别指定。",
    )
    # Reuse signed history only for the same Space, project, identities and team.
    ident = hashlib.sha256(json.dumps(cfg, sort_keys=True).encode()).hexdigest()
    home = S / "profiles" / ident
    if not home.exists():
        prepare(cfg, home)
    require(not home.is_symlink() and home.is_dir(), "请核对配置目录。")
    saved = read(home / "config.json")
    require(
        all(saved.get(k) == v for k, v in cfg.items())
        and saved["mode"] == "live"
        and saved.get("implementer") is None
        and saved.get("reviewer") is None,
        "已保存的项目与当前配置不符，暂未启用。",
    )
    result = tool([BINS / "gitfab-platform", "--home", home, "preflight"])["hagency"]
    t = result["agents"]
    require(
        result["space"] == h["space"]
        and result["project"] == h["project"]
        and t.get("readyRooms", 0) > 0
        and all(t[r]["puppetMxid"] == v for r, v in h["agents"].items()),
        "请核对各自会话的成员、角色和访问权限。",
    )
    # A manual disable/enable must not consume requests made while the listener was off.
    # A launchd restart, on the other hand, must keep the cursor for recovery.
    with closing(sqlite3.connect(home / "workshop.sqlite")) as db, db:
        db.execute("DELETE FROM settings WHERE key IN ('matrix_space_checkpoint','matrix','worker')")
    active = dict(
        name=name,
        space=h["space"],
        project=h["project"],
        owner=cfg["owner"],
        coordinator=h["coordinator"],
        folder=t.get("projectFolder"),
        profile=ident,
        **h["agents"],
    )
    if "review_room" in h:
        active["review_room"] = h["review_room"]
    save(ACTIVE, active)
    try:
        launch(home)
    except Exception:
        if not service_loaded():
            ACTIVE.unlink(missing_ok=True)
        raise
    return state()


def stop(space):
    import plistlib

    active = current()
    require(active and space == active["space"], "当前工作空间发生变化，请刷新。")
    view = worker_state(active)
    require(
        not any(r["stage"] in ("executing", "reviewing") for r in view.get("runs", [])),
        "仍有 Agent 正在运行，请在本轮结束后停用。",
    )
    dest = agent_path()
    if dest.exists():
        require(not dest.is_symlink(), "无法确认服务配置。")
        spec = plistlib.loads(dest.read_bytes())
        require(
            spec.get("Label") == LABEL
            and spec["ProgramArguments"]
            == [str(BINS / "gitfab-platform"), "--home", str(S / "profiles" / active["profile"]), "serve"],
            "已注册进程与本次工坊不符。",
        )
    if service_loaded():
        require(dest.is_file(), "缺少服务配置。")
        subprocess.run(
            ["/bin/launchctl", "bootout", DOMAIN + "/" + LABEL], capture_output=True, check=True, timeout=15
        )
    require(not service_loaded(), "仍在停止，请稍后刷新。")
    dest.unlink(missing_ok=True)
    ACTIVE.unlink()
    return state()


def dispatch(data):
    action = data["action"]
    if action == "state":
        return state()
    if action == "stop":
        return stop(data["space"])
    require(not current(), "已有启用中的工作空间，请先停用。")
    if action in ("start", "cancel", "poll", "forget"):
        return authorize(action, data["role"])
    if action == "spaces":
        if not grant("coordinator").exists():
            _, mine, _ = catalog("owner")
            return {"spaces": [], "waiting": True, "personal": len(mine)}
        _, _, pairs, names = shared()
        return {"spaces": [{"space": s, "project": p, "name": names[s]} for s, p in pairs]}
    if action == "team":
        return roster(data)
    if action == "enable":
        return enable(data)
    raise Problem("不支持此操作。")


def main():
    try:
        init()
        with (S / "controller.lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            data = json.loads(sys.stdin.buffer.read(8193))
            result = {"ok": True, **dispatch(data)}
    except Problem as e:
        result = {"ok": False, "error": str(e)}
    except (TimeoutError, subprocess.TimeoutExpired):
        result = {"ok": False, "error": "等待服务响应超时，请刷新。"}
    except Exception:  # noqa: BLE001 -- never return private upstream values to the browser
        result = {"ok": False, "error": "工作空间配置未完成。请检查本机服务状态。"}
    print(json.dumps(result, ensure_ascii=False))


if __name__ == "__main__":
    main()
