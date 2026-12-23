#!/usr/bin/env python3
"""Stage read-only inputs without altering the AEL-pinned black box verifier."""

import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path


def cli_mount(root, tmp):
    """Bind only a disposable copy. Non-root containers cannot read owner-only exports."""
    origin = Path(root)
    mount = Path(tmp) / "fixtures"
    mount.mkdir(mode=0o700)
    for item in origin.rglob("*"):
        target = mount / item.relative_to(origin)
        if item.is_symlink() or not (item.is_file() or item.is_dir()):
            raise ValueError("invalid CLI fixture")
        if item.is_dir():
            target.mkdir(exist_ok=True)
        else:
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(item.read_bytes())
            target.chmod(0o444)
    # The parent is private. Only the child is mounted in the container, read-only.
    for directory in (mount, *mount.rglob("*")):
        if directory.is_dir():
            directory.chmod(0o755)
    return mount


def constrained(args):
    if not args or args[0] != "run":
        return args
    flags = [
        "--pull=never",
        "--read-only",
        "--cap-drop=ALL",
        "--security-opt=no-new-privileges",
        "--pids-limit=64",
        "--memory=384m",
    ]
    if "-p" not in args:
        flags.append("--network=none")
    return ["run", *flags, *args[1:]]


def main():
    directory = Path(__file__).resolve().parent
    cases = Path(sys.argv[1])
    engine = shutil.which("docker")
    if (
        not engine
        or not os.path.isabs(engine)
        or cases.name != "cases.json"
        or not cases.is_file()
        or cases.is_symlink()
        or cases.parent.is_symlink()
    ):
        raise ValueError("expected fixed fixtures and installed engine")
    # Restrict Docker invocations only for this verifier. The temporary command
    # is created privately and forwards every argument verbatim via execv.
    with tempfile.TemporaryDirectory(prefix="gitfab-blackbox-") as tmp:
        folder = Path(tmp)
        fixture = cli_mount(cases.parent, folder)
        shim = folder / "docker"
        shutil.copyfile(__file__, shim)
        shim.chmod(0o700)
        env = dict(os.environ, GITFAB_LOCAL_ENGINE=engine, PATH=tmp + os.pathsep + os.environ["PATH"])
        result = subprocess.run(
            [
                sys.executable,
                "-I",
                "-B",
                directory / "blackbox.py",
                fixture / cases.name,
                *sys.argv[2:],
            ],
            env=env,
            check=False,
        )
        return result.returncode


if __name__ == "__main__":
    if Path(sys.argv[0]).name == "docker":
        engine_path = os.environ.pop("GITFAB_LOCAL_ENGINE")
        os.execv(engine_path, [engine_path, *constrained(sys.argv[1:])])
    sys.exit(main())
