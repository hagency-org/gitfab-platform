#!/usr/bin/env python3
"""Prepare a NEW live profile from a verified baseline. Does not write to Hagency or any remote repository."""

import argparse
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import tempfile
from urllib.parse import urlparse
from setup import REPO, PROJECTS, initialize_keys, fixture_digest, sha


def require(value, error):
    if not value:
        raise ValueError(error)


def credential(path):
    f = Path(path).expanduser()
    require(f.is_absolute(), "use absolute token paths")
    info = f.lstat()
    require(
        stat.S_ISREG(info.st_mode)
        and not info.st_mode & 0o077
        and info.st_uid == os.getuid()
        and info.st_size > 0,
        "missing private credential (0600)",
    )
    return str(f)


def render(args):
    options = json.loads(args.config.read_bytes())
    fields = {"owner", "hagency", "registry", "public_url", "bind_port", "timeout_secs"}
    require(set(options) == fields, "use the keys in config/live.example.json")
    h = options["hagency"]
    require(
        set(h) == {"base", "project", "room", "coordinator", "token_file", "reader_token_file"},
        "unexpected Hagency key",
    )
    for name in ("token_file", "reader_token_file"):
        h[name] = credential(h[name])
    require(
        not os.path.samefile(h["token_file"], h["reader_token_file"]),
        "two distinct member grants are required",
    )
    for url in (h["base"], options["public_url"]):
        p = urlparse(url)
        require(
            p.hostname
            and p.path in ("", "/")
            and not (p.params or p.fragment or p.query or p.netloc.find("@") >= 0)
            and (
                p.scheme == "https"
                or p.scheme == "http"
                and p.hostname in ("127.0.0.1", "localhost", "::1")
            ),
            "invalid origin",
        )
    config = {**options, "mode": "live", "platform": "linux/amd64"}
    models = []
    for role in ("implementer", "reviewer"):
        adapter = REPO / "adapters" / role
        out = subprocess.run([adapter, "--check"], capture_output=True, timeout=10)
        require(out.returncode == 0, f"check {role} configuration and private key file")
        models.append(json.loads(out.stdout))
        config[role] = str(adapter)
    baseline = json.loads(args.baseline.read_bytes())
    require(baseline["verified"] and not baseline["unverified"], "resolve all baseline errors first")
    ids = set()
    for target in baseline["verified"]:
        ident = target["id"]
        require(
            re.fullmatch("DEMO-0[1-5]", ident) and ident not in ids, "duplicate or unsupported project"
        )
        ids.add(ident)
        fixtures = REPO / "acceptance/fixtures" / ident
        require(
            target["title"] == PROJECTS[int(ident[-1]) - 1][0]
            and target["prd_digest"] == sha((fixtures / f"PRD-{ident}-v1.md").read_bytes())
            and target["tests_digest"] == fixture_digest(fixtures),
            "PRD or tests changed, check the baseline",
        )
        require(
            target["backend"] in ("github", "gitcode")
            and re.fullmatch("[0-9a-f]{40}", target["baseline"]),
            "bad forge reference",
        )
    config["projects"] = baseline["verified"]
    return config, models


def main():
    os.umask(0o077)
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--home", type=Path, required=True)
    p.add_argument("--config", type=Path, required=True)
    p.add_argument("--baseline", type=Path, required=True)
    p.add_argument("--bin-dir", type=Path, default=REPO / "target/debug")
    args = p.parse_args()
    home = args.home.resolve()
    require(not home.exists(), "live mode requires a new directory. Existing profiles remain unchanged.")
    config, models = render(args)
    bins = args.bin_dir.resolve()
    home.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=home.parent) as name:
        folder = Path(name)
        initialize_keys(folder, bins)
        (folder / "config.json").write_text(json.dumps(config, indent=2, ensure_ascii=False) + "\n")
        # Validate with the production config parser without starting Matrix sync or the worker.
        subprocess.run(
            [bins / "gitfab-platform", "--home", folder, "status"],
            stdout=subprocess.DEVNULL,
            check=True,
            timeout=30,
        )
        require(not home.exists(), "target appeared during setup")
        folder.rename(home)
    print(
        json.dumps(
            {
                "mode": "live",
                "remote_writes": False,
                "profile": str(home),
                "models": models,
                "selected": [row["id"] for row in config["projects"]],
            },
            indent=2,
        )
    )


if __name__ == "__main__":
    try:
        main()
    except (KeyError, ValueError, TypeError, OSError, subprocess.SubprocessError) as e:
        raise SystemExit(f"setup stopped: {e}")
