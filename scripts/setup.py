#!/usr/bin/env python3
"""Initialize an isolated rehearsal. Reruns preserve keys, history and frozen baselines."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import secrets
import subprocess

REPO = Path(__file__).resolve().parents[1]
PROJECTS = [
    ("健康与版本服务", "gitcode"),
    ("轻量任务清单 API", "github"),
    ("Markdown 规格检查", "gitcode"),
    ("发布说明生成", "github"),
    ("Open Token 账本校验", "github"),
]


def sha(data):
    return "sha256:" + hashlib.sha256(data).hexdigest()


def fixture_digest(path):
    return sha(
        b"".join(
            f.relative_to(path).as_posix().encode() + b"\0" + sha(f.read_bytes()).encode() + b"\n"
            for f in sorted(path.rglob("*"))
            if f.is_file()
        )
    )


def git(folder, *args):
    return subprocess.check_output(
        [
            "git",
            "-c",
            "user.name=GitFab Lab",
            "-c",
            "user.email=lab@localhost",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "commit.gpgSign=false",
            *args,
        ],
        cwd=folder,
        text=True,
    ).strip()


def initialize_keys(home, bin_dir, *, runner_public_key=None):
    for name in ("workshop", "runner"):
        keys = home / "keys"
        keys.mkdir(exist_ok=True)
        if name == "runner" and runner_public_key is not None:
            import base64
            raw = runner_public_key.read_bytes().strip()
            if len(base64.b64decode(raw, validate=True)) != 32 or runner_public_key.suffix != ".pub":
                raise ValueError("expected a trusted runner public key")
            (keys / "runner.pub").write_bytes(raw + b"\n")
            continue
        if not (keys / (name + ".key")).exists():
            subprocess.run(
                [bin_dir / "gitfab", "keygen", "--key-id", name, "--dir", keys],
                check=True,
                stdout=subprocess.DEVNULL,
            )
    operator = home / "operator.token"
    if not operator.exists():
        operator.write_text(secrets.token_urlsafe(32))
    return operator


def configure(args):
    os.umask(0o077)
    home = args.home.resolve()
    home.mkdir(parents=True, exist_ok=True)
    if (home / "config.json").exists():
        raise SystemExit("existing instance retained; choose a new --home to initialize another lab")
    if args.registry:
        import re

        if (
            not re.fullmatch(r"(?:127\.0\.0\.1|localhost):([0-9]+)(?:/[a-z0-9_.-]+)*", args.registry)
            or not 1 <= int(args.registry.split(":")[1].split("/")[0]) <= 65535
        ):
            raise SystemExit("rehearsal registry must use a loopback host and numeric port")
    args.bin_dir = args.bin_dir.resolve()
    operator = initialize_keys(home, args.bin_dir)
    config = dict(
        owner="@lab:localhost",
        mode="rehearsal",
        projects=[],
        timeout_secs=900,
        bind_port=args.port,
        registry=args.registry,
        platform=args.platform,
        public_url=f"http://127.0.0.1:{args.port}",
        implementer=None,
        reviewer=None,
        hagency=None,
    )
    if args.hagency:
        file = args.hagency.resolve()
        lab = json.loads(file.read_text())
        if not lab["base"].startswith("http://127.0.0.1:") or not lab["base"].split(":")[-1].isdecimal():
            raise RuntimeError("rehearsal uses a loopback lab only")
        config.update(
            owner=lab["owner"],
            hagency=dict(
                base=lab["base"],
                room=lab["room"],
                project=lab["project"],
                coordinator=lab["coordinator"],
                token_file=str(file.parent / "gitfab_coordinator.token"),
                reader_token_file=str(file.parent / "gitfab_lab_owner.token"),
            ),
        )
    for i, (title, backend) in enumerate(PROJECTS, 1):
        demo = f"DEMO-{i:02}"
        fixtures = REPO / "acceptance/fixtures" / demo
        prd = (fixtures / f"PRD-{demo}-v1.md").read_bytes()
        source = home / "sources" / demo
        source.mkdir(exist_ok=True, parents=True)
        if not (source / ".git").exists():
            git(source, "init", "-q", "-b", "main")
            (source / "PRD.md").write_bytes(prd)
            git(source, "add", "PRD.md")
            git(source, "commit", "-qm", "Freeze local acceptance input")
        config["projects"].append(
            dict(
                id=demo,
                title=title,
                backend=backend,
                repo=f"lab/gitfab-{demo.lower()}",
                branch="main",
                baseline=git(source, "rev-parse", "main"),
                prd_digest=sha(prd),
                tests_digest=fixture_digest(fixtures),
                port=args.service_port + i,
            )
        )
    (home / "config.json").write_text(json.dumps(config, indent=2, ensure_ascii=False))
    print(f"Created {home} • {config['public_url']} • local rehearsal")
    print(f"Operator login file (private) {operator}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--home", type=Path, default=REPO / "var/lab")
    parser.add_argument("--hagency", type=Path, help="Private lab.json from local_hagency.py")
    parser.add_argument("--bin-dir", type=Path, default=REPO / "target/debug")
    parser.add_argument("--port", type=int, default=17866)
    parser.add_argument("--service-port", type=int, default=18100)
    parser.add_argument(
        "--platform", choices=["linux/amd64", "linux/arm64"], help="Docker target architecture"
    )
    parser.add_argument("--registry", help="Optional local OCI endpoint such as 127.0.0.1:15100/gitfab")
    configure(parser.parse_args())
