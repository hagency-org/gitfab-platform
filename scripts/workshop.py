#!/usr/bin/env python3
"""Manual lifecycle of a private loopback rehearsal. Does not install a login item, daemon or scheduler."""

import argparse
import fcntl
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import signal
import socket
import subprocess
import sys
import time

from setup import REPO, sha
from verify_suite import ENV, HTTP


def require(condition, reason):
    if not condition:
        raise RuntimeError(reason)


POSTGRES = "postgres:18.6-alpine@sha256:77f585114c32fbca283dc835b0596f4e52b51b4c6662d7810b2f4084f60a1873"
REGISTRY = "registry:2@sha256:a3d8aaa63ed8681a604f1dea0aa03f100d5895b6a58ace528858a7b332415373"


def call(*cmd, timeout=60, optional=False):
    proc = subprocess.run(cmd, env=ENV, capture_output=True, timeout=timeout)
    if proc.returncode and optional:
        return ""
    require(proc.returncode == 0, Path(cmd[0]).name + " " + str(cmd[1]) + " failed")
    return proc.stdout.decode().strip()


def store(path, value):
    data = json.dumps(value, indent=2, ensure_ascii=False) + "\n"
    tmp = path.with_name("." + path.name + "." + secrets.token_hex(5))
    with tmp.open("x") as out:
        out.write(data)
    tmp.replace(path)


def available(port):
    with socket.socket() as s:
        try:
            # A recently closed listener can leave connections in TIME_WAIT.
            # Mirror the service's bind policy and test listen, not just bind.
            s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            s.bind(("127.0.0.1", port))
            s.listen(1)
        except OSError:
            return False
    return True


def read(url):
    try:
        with HTTP.open(url, timeout=4) as response:
            return json.load(response)
    except (OSError, ValueError):
        return {}


def wait(fn, step, seconds=120):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if fn():
            return
        time.sleep(1)
    raise RuntimeError("timeout checking " + step)


def new(args):
    home = args.home
    require(
        args.server and args.resources and not home.exists(),
        "init needs --server, --resources and a new --home",
    )
    exe = args.server.resolve(strict=True)
    resources = args.resources.resolve(strict=True)
    require(
        exe.name == "hagency-server" and os.access(exe, os.X_OK),
        "a runnable Hagency server binary is required",
    )
    require(
        all((resources / n).is_dir() for n in ("public", "templates", "cedar")),
        "missing Pasion resources",
    )
    ports = [
        args.database,
        args.registry,
        args.matrix,
        args.port,
        *(args.service_port + i for i in range(1, 6)),
    ]
    require(
        args.matrix != 8098
        and len(set(ports)) == len(ports)
        and all(1024 <= n < 65536 and available(n) for n in ports),
        "use unique idle ports outside the legacy lab",
    )
    require((args.bin_dir / "gitfab-platform").is_file(), "build GitFab first")
    call("docker", "info", "--format", "{{.ServerVersion}}")
    home.mkdir(mode=0o700, parents=True)
    service = home / "hagency"
    service.mkdir()
    (service / "data").mkdir()
    shutil.copytree(resources, service / "pasion", ignore=shutil.ignore_patterns("SOURCE", ".DS_Store"))
    instance = sha(str(home).encode())[7:17]
    password = secrets.token_urlsafe(40)
    (service / "database.env").write_text(
        "POSTGRES_USER=hagency\nPOSTGRES_DB=hagency\nPOSTGRES_PASSWORD=" + password + "\n"
    )
    (service / "admin-password").write_text(secrets.token_urlsafe(32) + "\n")
    # The entrypoint reads the bind mount as the container's postgres UID.
    # Only this static, credential-free SQL crosses the 0700 directory boundary.
    sql = service / "databases.sql"
    sql.write_text("CREATE DATABASE palpo OWNER hagency;\nCREATE DATABASE pasion OWNER hagency;\n")
    sql.chmod(0o644)
    db = f"postgresql://hagency:{password}@127.0.0.1:{args.database}/"
    url = f"http://127.0.0.1:{args.matrix}"
    (service / "hagency.toml").write_text(f"""project_board_enabled = true
listen = "127.0.0.1:{args.matrix}"
public_origin = "{url}"
database_url = "{db}hagency"
data_dir = {json.dumps(str(service / "data"), ensure_ascii=False)}
palpo_config = "palpo.toml"
pasion_config = "pasion.toml"
[queue]
event_ttl_ms = 86400000
""")
    (service / "palpo.toml").write_text(f"""server_name = "localhost:{args.matrix}"
allow_registration = false
invite_state_member_limit = 1000
[db]
url = "{db}palpo"
pool_size = 10
[well_known]
client = "{url}"
server = "localhost:{args.matrix}"
[storage]
backend = "fs"
root = {json.dumps(str(service / "data/media"), ensure_ascii=False)}
[url_preview]
domain_explicit_allowlist = []
max_spider_size = 256000
max_image_size = 10000000
""")
    (service / "pasion.toml").write_text(f"""[database]
uri = "{db}pasion"
[hagency]
resources_dir = {json.dumps(str(service / "pasion"), ensure_ascii=False)}
delegate_matrix_auth = true
""")
    state = dict(
        mode="rehearsal",
        hagency=str(service),
        server=str(exe),
        matrix=args.matrix,
        port=args.port,
        database=args.database,
        registry=args.registry,
        service_port=args.service_port,
        bin_dir=str(args.bin_dir),
        platform=args.platform,
        instance=instance,
        containers={},
        bootstrapped=False,
        managed=True,
    )
    store(home / "runtime.json", state)


class Lab:
    def __init__(self, home):
        self.home = home
        file = home / "runtime.json"
        require(
            file.is_file()
            and not file.is_symlink()
            and file.stat().st_uid == os.getuid()
            and not file.stat().st_mode & 0o077,
            "private rehearsal runtime.json required",
        )
        state = json.loads(file.read_bytes())
        self.s = state
        self.instance = sha(str(home).encode())[7:17]
        require(state["mode"] == "rehearsal" and state["instance"] == self.instance, "wrong instance")
        self.svc = Path(state["hagency"])
        self.bin = Path(state["bin_dir"])
        self.exe = Path(state["server"])
        self.base = f"http://127.0.0.1:{state['port']}"
        self.mx = f"http://127.0.0.1:{state['matrix']}"
        self.env = {
            **ENV,
            "GITFAB_ROOT": str(REPO),
            "GITFAB_LAB_ROOT": str(self.svc),
            "GITFAB_APP_PORT": str(state["port"]),
            "GITFAB_LAB_PORT": str(state["matrix"]),
            "PYTHONDONTWRITEBYTECODE": "1",
        }
        if (home / "config.json").is_file():
            cfg = json.loads((home / "config.json").read_bytes())
            require(
                cfg["mode"] == "rehearsal"
                and cfg["public_url"] == self.base
                and cfg["hagency"]["base"] == self.mx,
                "expected dedicated loopback configuration",
            )

    def save(self):
        store(self.home / "runtime.json", self.s)

    def container(self, role, image, extra):
        if role not in self.s["containers"]:
            require(self.s["managed"], "missing existing container")
            name = f"gitfab-lab-{self.instance}-{role}"
            ident = call(
                "docker",
                "create",
                "--name",
                name,
                "--label",
                "io.gitfab.lab=" + self.instance,
                *extra,
                image,
                timeout=300,
            )
            require(re.fullmatch("[0-9a-f]{64}", ident), "unexpected container ID")
            self.s["containers"][role] = ident
            self.save()
        ident = self.s["containers"][role]
        require(re.fullmatch("[0-9a-f]{64}", ident), "invalid container reference")
        if call("docker", "inspect", "-f", "{{.State.Running}}", ident) != "true":
            call("docker", "start", ident)
        return ident

    def process(self, name, args, cwd):
        with (cwd / ("workshop-" + name + ".log")).open("ab") as stream:
            proc = subprocess.Popen(
                args,
                cwd=cwd,
                stdout=stream,
                stderr=subprocess.STDOUT,
                stdin=subprocess.DEVNULL,
                env=self.env,
                start_new_session=True,
            )
        store(self.home / (name + ".pid.json"), {"pid": proc.pid, "binary": str(args[0])})
        return proc

    def matrix_ready(self):
        return "project-board-v5" in read(self.mx + "/hagency/api/v1/discovery").get("capabilities", [])

    def app_ready(self):
        if not (self.svc / "lab.json").exists():
            return False
        lab = json.loads((self.svc / "lab.json").read_bytes())
        s = read(self.base + "/api/state")
        return (
            s.get("mode") == "rehearsal"
            and s.get("room") == lab["room"]
            and s.get("coordinator") == lab["coordinator"]
        )

    def start(self):
        s = self.s
        db = self.container(
            "db",
            POSTGRES,
            [
                "--env-file",
                self.svc / "database.env",
                "-p",
                f"127.0.0.1:{s['database']}:5432",
                "-v",
                str(self.svc / "databases.sql") + ":/docker-entrypoint-initdb.d/001-databases.sql:ro",
            ],
        )
        self.container("registry", REGISTRY, ["-p", f"127.0.0.1:{s['registry']}:5000"])
        wait(
            lambda: bool(
                call(
                    "docker",
                    "exec",
                    db,
                    "pg_isready",
                    "-h",
                    "127.0.0.1",
                    "-U",
                    "hagency",
                    "-d",
                    "pasion",
                    optional=True,
                )
            ),
            "PostgreSQL",
        )
        if not self.matrix_ready():
            require(available(s["matrix"]), "Hagency port in use")
            cmd = [self.exe, "--config", self.svc / "hagency.toml"]
            if not s["bootstrapped"]:
                cmd.extend(
                    [
                        "--bootstrap-admin",
                        "gitfabadmin",
                        "--bootstrap-password-file",
                        self.svc / "admin-password",
                    ]
                )
            self.process("server", cmd, self.svc)
            wait(self.matrix_ready, "Hagency")
        require((self.svc / "admin-password").is_file(), "no local lab administrator")
        s["bootstrapped"] = True
        self.save()
        if not (self.home / "config.json").exists():
            with (self.home / "bootstrap.log").open("ab") as out:
                for cmd in [
                    [REPO / "scripts/local_hagency.py"],
                    [
                        REPO / "scripts/setup.py",
                        "--home",
                        self.home,
                        "--bin-dir",
                        self.bin,
                        "--hagency",
                        self.svc / "lab.json",
                        "--port",
                        str(s["port"]),
                        "--service-port",
                        str(s["service_port"]),
                        "--platform",
                        s["platform"],
                        "--registry",
                        f"127.0.0.1:{s['registry']}/gitfab-{self.instance}",
                    ],
                ]:
                    result = subprocess.run(
                        [sys.executable, "-B", *cmd],
                        env=self.env,
                        cwd=REPO,
                        stdout=out,
                        stderr=subprocess.STDOUT,
                        timeout=380,
                    )
                    require(
                        result.returncode == 0,
                        "setup failed at " + Path(cmd[0]).name + " (private bootstrap.log)",
                    )
        for container in self.demos():
            if call("docker", "inspect", "-f", "{{.State.Running}}", container) != "true":
                call("docker", "start", container)
        if not self.app_ready():
            require(available(s["port"]), "workshop port in use")
            self.process("app", [self.bin / "gitfab-platform", "--home", self.home, "serve"], self.home)
            wait(self.app_ready, "workshop")
        call(self.bin / "gitfab-platform", "--home", self.home, "preflight")

    def demos(self):
        return call(
            "docker", "ps", "-aq", "--no-trunc", "--filter", "label=io.gitfab.instance=" + self.instance
        ).split()

    def stop(self):
        require(self.s["managed"], "externally managed services are left running")
        if self.app_ready():
            require(
                not any(
                    r["stage"]
                    not in {
                        "complete",
                        "rolled_back",
                        "failed",
                        "manual",
                        "awaiting_spec",
                        "needs_revision",
                    }
                    or r["pending"]
                    for r in read(self.base + "/api/state")["runs"]
                ),
                "wait for active work before stopping",
            )
        for name in ("app", "server"):
            file = self.home / (name + ".pid.json")
            if file.exists():
                data = json.loads(file.read_bytes())
                pid = int(data["pid"])
                require(pid > 1, "invalid PID")
                args = call("ps", "-p", str(pid), "-o", "command=", optional=True)
                if args:
                    require(
                        args.startswith(data["binary"] + " ") and str(self.home) in args,
                        "process identity changed",
                    )
                    os.kill(pid, signal.SIGTERM)
                    wait(
                        lambda: not call("ps", "-p", str(pid), "-o", "command=", optional=True),
                        "stop " + name,
                        45,
                    )
                file.unlink()
        for ident in self.demos() + list(self.s["containers"].values()):
            require(re.fullmatch("[0-9a-f]{64}", ident), "bad container ID")
            require(
                call(
                    "docker",
                    "inspect",
                    "-f",
                    '{{index .Config.Labels "io.gitfab.lab"}} {{index .Config.Labels "io.gitfab.instance"}}',
                    ident,
                ).strip()
                == self.instance,
                "foreign container",
            )
            call("docker", "stop", "-t", "8", ident)


def main():
    os.umask(0o077)
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("action", choices=["init", "start", "status", "stop"])
    p.add_argument("--home", type=Path, required=True)
    p.add_argument("--server", type=Path)
    p.add_argument("--resources", type=Path)
    p.add_argument("--port", type=int, default=17867)
    p.add_argument("--matrix", type=int, default=8099)
    p.add_argument("--database", type=int, default=55439)
    p.add_argument("--registry", type=int, default=15100)
    p.add_argument("--service-port", type=int, default=18200)
    p.add_argument("--bin-dir", type=Path, default=REPO / "target/debug")
    p.add_argument("--platform", choices=["linux/amd64", "linux/arm64"], default="linux/amd64")
    args = p.parse_args()
    args.home = args.home.resolve()
    args.bin_dir = args.bin_dir.resolve()
    if args.action == "init":
        new(args)
    lab = Lab(args.home)
    with (args.home / "lifecycle.lock").open("a") as f:
        if args.action != "status":
            fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
        if args.action in ("init", "start"):
            lab.start()
        if args.action == "stop":
            lab.stop()
        print(
            json.dumps(
                {
                    "mode": "rehearsal",
                    "workshop": lab.app_ready(),
                    "hagency": lab.matrix_ready(),
                    "url": lab.base,
                }
            )
        )


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as e:
        sys.exit(str(e) if isinstance(e, RuntimeError) else type(e).__name__)
