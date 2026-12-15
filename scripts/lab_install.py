#!/usr/bin/env python3
"""Exercise install.sh from this lab's own verified local rehearsal, using an ephemeral loopback port."""

import argparse
import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import tarfile
import tempfile
import time
from setup import REPO
from verify_suite import cli, health, require


def main():
    os.umask(0o077)
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("run")
    p.add_argument("--home", type=Path, default=Path("var/main"))
    p.add_argument("--bin-dir", type=Path, default=REPO / "target/debug")
    args = p.parse_args()
    home = args.home.resolve()
    cfg = json.loads((home / "config.json").read_bytes())
    require(cfg["mode"] == "rehearsal", "local rehearsals only")
    with tempfile.TemporaryDirectory(dir=home) as folder:
        work = Path(folder)
        file = work / "verified.tar.gz"
        report = json.loads(
            cli(args.bin_dir / "gitfab-platform", "--home", home, "export", args.run, "--out", file)
        )
        require(report["mode"] == "rehearsal" and report["run"] == args.run, "wrong archive")
        label = f"gf-local/{report['project'].lower()}:{report['version']}"
        with tarfile.open(file, "r:gz") as bundle:
            for name in ["release.tar.gz", "install.sh"]:
                (work / name).write_bytes(bundle.extractfile(name).read())
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        env = {**os.environ, "PORT": str(port)}
        if cfg.get("platform"):
            env["DOCKER_DEFAULT_PLATFORM"] = cfg["platform"]
        log = home / "logs" / (report["run"] + "-install.log")

        def containers():
            return cli(
                "docker",
                "ps",
                "-q",
                "--no-trunc",
                "--filter",
                "ancestor=" + label,
                "--filter",
                "publish=" + str(port),
            ).splitlines()

        with log.open("wb") as out:
            proc = subprocess.Popen(
                ["sh", "./install.sh"],
                cwd=work,
                env=env,
                start_new_session=True,
                stdout=out,
                stderr=subprocess.STDOUT,
            )
            try:
                end = time.monotonic() + 650
                while time.monotonic() < end:
                    require(proc.poll() is None, "installer exited unexpectedly")
                    if containers():
                        try:
                            probe = health(port, report)
                        except (OSError, ValueError):
                            time.sleep(0.5)
                            continue
                        print(
                            json.dumps(
                                {
                                    "ok": True,
                                    "project": report["project"],
                                    "mode": report["mode"],
                                    "run": args.run,
                                    "rebuild_platform": cli(
                                        "docker",
                                        "image",
                                        "inspect",
                                        "--format",
                                        "{{.Os}}/{{.Architecture}}",
                                        label,
                                    ).strip(),
                                    "probe": probe,
                                },
                                indent=2,
                            )
                        )
                        break
                    time.sleep(1)
                else:
                    raise TimeoutError("installer timeout")
            finally:
                for ident in containers():
                    cli("docker", "stop", "-t", "2", ident)
                if proc.poll() is None:
                    os.killpg(proc.pid, signal.SIGTERM)
                try:
                    proc.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    os.killpg(proc.pid, signal.SIGKILL)
                    proc.wait()


if __name__ == "__main__":
    main()
