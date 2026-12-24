#!/usr/bin/env python3
"""Prepare a NEW live profile from a verified baseline. Does not write to Hagency or any remote repository."""

import argparse
import json
import os
import re
import stat
import subprocess
import sys
import tempfile
from pathlib import Path
from urllib.parse import urlparse

from setup import PROJECTS, REPO, fixture_digest, git, initialize_keys, sha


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


def ui_projects(source):
    """UI proposals are for this checkout. No service repository or registry is used."""
    commit = source or git(REPO, "rev-parse", "--verify", "HEAD")
    require(re.fullmatch("[0-9a-f]{40}", commit), "expected a GitFab commit")
    rows = []
    for index, (title, _) in enumerate(PROJECTS, 1):
        ident = f"DEMO-{index:02d}"
        fixtures = REPO / "acceptance/fixtures" / ident
        rows.append(
            {
                "id": ident,
                "title": title,
                "repo": "hagency-org/gitfab-platform",
                "backend": "github",
                "branch": "main",
                "baseline": commit,
                "prd_digest": sha((fixtures / f"PRD-{ident}-v1.md").read_bytes()),
                "tests_digest": fixture_digest(fixtures),
                "port": 18100 + index,
            }
        )
    return rows


def render(args):
    options = json.loads(args.config.read_bytes())
    fields = {"owner", "hagency", "registry", "public_url", "bind_port", "timeout_secs"}
    require(set(options) == fields, "use the keys in config/live.example.json")
    h = options["hagency"]
    require(
        set(h) - {"agents", "ui_only", "space", "room", "review_room"}
        == {"base", "project", "coordinator", "token_file", "reader_token_file"}
        and ("space" in h) != ("room" in h),
        "choose one Hagency Space or one legacy room",
    )
    if "review_room" in h:
        room = h["review_room"]
        require(
            "space" in h and "agents" in h and isinstance(room, str)
            and re.fullmatch(r"![a-zA-Z0-9._~:+/=\[\]-]{1,254}", room)
            and room != h["space"],
            "a separate review room requires a Space and a distinct Matrix room ID",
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
    ui_only = h.get("ui_only", False)
    require(isinstance(ui_only, bool), "ui_only must be a boolean")
    if ui_only:
        config["platform"] = None
        require(
            "agents" in h and options["registry"] is None and not args.baseline,
            "UI-only profiles require two Hagency agents, null registry and no service baseline",
        )
    else:
        require(
            args.baseline and not getattr(args, "source_commit", None), "service baseline required"
        )
    models = []
    roles = ("implementer", "reviewer")
    if "agents" in h:
        team = h["agents"]
        require(
            isinstance(team, dict) and set(team) == set(roles), "both Hagency roles are required"
        )
        people = [options["owner"], h["coordinator"], *(team[role] for role in roles)]
        require(
            all(isinstance(v, str) and re.fullmatch(r"@[^\s:]+:[^\s]+", v) for v in people)
            and len(set(people)) == 4,
            "use four distinct Matrix user IDs",
        )
        for role in roles:
            config[role] = None
            models.append({"role": role, "mxid": team[role], "managed_by": "hagency"})
    else:
        for role in roles:
            adapter = REPO / "adapters" / role
            out = subprocess.run([adapter, "--check"], capture_output=True, timeout=10, check=False)
            require(out.returncode == 0, f"check {role} configuration and private key file")
            models.append(json.loads(out.stdout))
            config[role] = str(adapter)
    if ui_only:
        config["projects"] = ui_projects(getattr(args, "source_commit", None))
        return config, models
    baseline = json.loads(args.baseline.read_bytes())
    require(
        baseline["verified"] and not baseline["unverified"], "resolve all baseline errors first"
    )
    ids = set()
    for target in baseline["verified"]:
        ident = target["id"]
        require(
            re.fullmatch("DEMO-0[1-5]", ident) and ident not in ids,
            "duplicate or unsupported project",
        )
        ids.add(ident)
        fixtures = REPO / "acceptance/fixtures" / ident
        require(
            target["title"] == PROJECTS[int(ident[-1]) - 1][0]
            and (
                target["prd_digest"] == sha((fixtures / f"PRD-{ident}-v1.md").read_bytes())
                if target.get("production") is None
                else (
                    "agents" in h and "space" in h and config["platform"] == "linux/amd64"
                    and re.fullmatch("sha256:[0-9a-f]{64}", target["prd_digest"])
                    and any(
                        entry.get("id") == ident and entry.get("baseline") == target["baseline"]
                        and entry.get("prd") == "matches" and entry.get("readme_only") is False
                        and entry.get("scaffold") == "compatible" and entry.get("checkout") is False
                        for entry in baseline.get("trees", [])
                    )
                )
            )
            and target["tests_digest"] == fixture_digest(fixtures),
            "PRD or tests changed, check the baseline",
        )
        require(
            target["backend"] in ("github", "gitcode")
            and re.fullmatch("[0-9a-f]{40}", target["baseline"]),
            "bad forge reference",
        )
    if any(p.get("production") is not None for p in baseline["verified"]):
        require(
            all(p.get("production") is not None for p in baseline["verified"]),
            "use separate profiles for production and legacy baselines",
        )
    config["projects"] = baseline["verified"]
    return config, models


def main():
    os.umask(0o077)
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--home", type=Path, required=True)
    p.add_argument("--config", type=Path, required=True)
    discovery = p.add_mutually_exclusive_group()
    discovery.add_argument(
        "--access",
        action="store_true",
        help="return only verified Space access counts from a disposable profile and exit",
    )
    discovery.add_argument(
        "--mcp",
        action="store_true",
        help="serve read-only Space queries over stdio from a disposable profile",
    )
    discovery.add_argument(
        "--list-agents",
        action="store_true",
        help="list visible workspace or legacy room members using a disposable profile and exit",
    )
    p.add_argument("--baseline", type=Path, help="verified service baseline (not used for UI-only)")
    p.add_argument("--source-commit", help="GitFab HEAD for an exported UI-only source tree")
    p.add_argument("--bin-dir", type=Path, default=REPO / "target/debug")
    p.add_argument("--runner-public-key", type=Path, help="pin an independently provisioned Linux Runner .pub")
    args = p.parse_args()
    home = args.home.resolve()
    require(
        not home.exists(), "live mode requires a new directory. Existing profiles remain unchanged."
    )
    config, models = render(args)
    bins = args.bin_dir.resolve()
    home.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=home.parent) as name:
        folder = Path(name)
        if args.runner_public_key:
            require(all(p.get("production") for p in config["projects"]), "separate runner needs production")
        initialize_keys(folder, bins, runner_public_key=args.runner_public_key)
        (folder / "config.json").write_text(json.dumps(config, indent=2, ensure_ascii=False) + "\n")
        if args.mcp:
            base = [bins / "gitfab-platform", "--home", folder]
            subprocess.run(base + ["status"], check=True, stdout=subprocess.DEVNULL, timeout=30)
            for path in (folder / "keys").glob("*.key"):
                path.unlink()
            subprocess.run(base + ["mcp"], check=True)
            return
        if args.list_agents or args.access:
            command = ["access"] if args.access else ["roster", "--all"]
            subprocess.run(
                [bins / "gitfab-platform", "--home", folder, *command],
                check=True,
                timeout=150,
            )
            return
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
        if "--mcp" in sys.argv:
            raise SystemExit("Matrix monitor unavailable") from None
        raise SystemExit(f"setup stopped: {e}")
