#!/usr/bin/env python3
"""Create a private, portable rehearsal snapshot from a clean source commit and verified observations."""

import argparse
import datetime as dt
import json
import hashlib
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import zipfile

from setup import REPO, sha
from verify_suite import cli, offline, write
from evidence import verify
from inventory import workspace
from history import capture
from materials import write_register
from rejections import capture_rejections, verify_rejections

BINARIES = ("gitfab", "gitfab-platform", "gitfab-runner", "gitfab-forge")
SCREENS = ("studio", "studio-mobile", "monitor", "monitor-1366", "audit", "acceptance")
OBSERVATIONS = ("board", "baselines", "browser", "worksheet", "checks", "lifecycle", "fresh")
PLATFORMS = ("macos-arm64", "linux-amd64")


def require(value, message):
    if not value:
        raise RuntimeError(message)


def read(path):
    return json.loads(path.read_bytes())


def plain(path):
    require(path.is_file() and not path.is_symlink(), "regular file expected")
    return path.read_bytes()


def sha_file(path):
    return sha(plain(path))[7:]


def git(*args):
    return subprocess.check_output(["git", "-C", REPO, *args])


def copy_source(out):
    require(
        not git("status", "--porcelain", "--untracked-files=normal").strip(),
        "commit the reviewed sources before packaging",
    )
    revision = git("rev-parse", "HEAD").decode().strip()
    require(re.fullmatch("[a-f0-9]{40}", revision), "expected a full commit")
    # Only reviewed, tracked blobs. Never stage the working directory or local Git metadata.
    for item in git("ls-tree", "-r", "-z", revision).split(b"\0"):
        if not item:
            continue
        meta, raw = item.split(b"\t", 1)
        mode, kind, obj = meta.split()
        file = Path(raw.decode("utf-8"))
        require(
            mode in {b"100644", b"100755"}
            and kind == b"blob"
            and not file.is_absolute()
            and ".." not in file.parts
            and not any(part in file.parts for part in ("target", "dist", "var", ".git", "__pycache__"))
            and file.suffix not in {".key", ".pem", ".db", ".token", ".sqlite", ".p12"}
            and "\n" not in str(file)
            and "\r" not in str(file)
            and "\\" not in str(file),
            "unsupported source tree entry",
        )
        src = REPO / file
        blob = plain(src)
        git_header = f"blob {len(blob)}\0".encode()
        require(hashlib.sha1(git_header + blob).hexdigest().encode() == obj, "tracked source drift")
        dest = out / file
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_bytes(blob)
        dest.chmod(0o755 if mode == b"100755" else 0o644)
    return revision


def inspect_baseline(rows):
    require(
        rows.get("write_access") == "not_checked" and not rows["unverified"],
        "only read-only baseline checks belong here",
    )
    out = []
    for record in rows["verified"]:
        require(
            record["id"] in {"DEMO-01", "DEMO-02"}
            and record["backend"] in ("gitcode", "github")
            and re.fullmatch("[a-f0-9]{40}", record["baseline"]),
            "invalid forge summary",
        )
        out.append(
            dict(
                id=record["id"],
                backend={"gitcode": "GitCode", "github": "GitHub"}[record["backend"]],
                baseline=record["baseline"],
            )
        )
    require(len(out) == 2 and len({r["id"] for r in out}) == 2, "expected both verified origins")
    return out


def build_cover(out, revision, url, batches=None, interventions=None):
    summary = read(out / "suite/summary.json")
    cases = read(out / "evidence/index.json")
    obs = out / "observations"
    heads = inspect_baseline(read(obs / "baselines.json"))
    board = read(obs / "board.json")
    sheet = read(obs / "worksheet.json")
    browser = read(obs / "browser.json")
    require(
        summary["mode"] == sheet["mode"] == "rehearsal"
        and len(cases) == 5
        and len(summary["runs"]) == len(board) == 10,
        "invalid batch",
    )
    require(
        len(sheet["info"]) == 10
        and len(sheet["items"]) == 60
        and all(row["result"] == "待核验" for row in sheet["items"]),
        "expected a blank internal worksheet",
    )
    require(
        browser["ok"]
        and browser["manualConfirmed"] == 0
        and browser["projects"] == browser["rollbackPairs"] == 5,
        "browser observations incomplete",
    )
    require(
        all(
            o["matched_download"] and o["result_links"] and o["create_replay"] and o["comment_replay"]
            for o in board
        ),
        "missing readback checks",
    )
    require(
        {r["run"]: r["verified_thread_and_comment_pairs"] for r in board}
        == {r["run"]: r["thread_pairs"] for r in summary["runs"]},
        "board observations differ",
    )
    fields = (
        "run",
        "project",
        "title",
        "version",
        "tests",
        "blackbox",
        "sha",
        "board_id",
        "image_ref",
        "tokens",
    )
    rows = []
    for i, c in enumerate(cases):
        r = summary["runs"][i]
        other = summary["runs"][i + 5]
        require(
            c["project"] == r["project"] == other["project"] == f"DEMO-{i + 1:02}"
            and c["run"] == r["run"]
            and c["rollback_run"] == other["run"]
            and other["rollback"]["tag"] == r["version"]
            and other["rollback"]["sha"] == r["sha"]
            and other["rollback"]["image"] == r["image"]
            and r["version"] != other["version"]
            and r["backend"] in ("gitcode", "github")
            and all(re.fullmatch(r"v[0-9.]+", item["version"]) for item in (r, other)),
            "project versions do not reconcile",
        )
        rows.append(
            {
                **{k: r[k] for k in fields},
                "acceptance_run_id": c["acceptance_run_id"],
                "thread_pairs": r["thread_pairs"] + other["thread_pairs"],
                "backend": "GitCode" if r["backend"] == "gitcode" else "GitHub",
                "second": other["version"],
                "restored": other["rollback"]["tag"],
            }
        )
    day = dt.datetime.fromisoformat(summary["generated"]).astimezone(dt.timezone(dt.timedelta(hours=8)))
    data = dict(
        projects=rows,
        public_keys=summary["public_keys"],
        confirmed=0,
        items=len(sheet["items"]),
        revision=revision,
        heads=heads,
        date=day.strftime("%Y.%m.%d"),
        workshop=url,
        interventions=interventions or [],
        batches=[
            {
                "name": key,
                "commands": len(rec["commands"]),
                "matches": sum(v["matches_this_distribution"] for v in rec["commands"].values()),
                "pairs": rec["thread_pairs"],
                "tests": rec["tests"],
                "blackbox": rec["blackbox"],
            }
            for key, rec in (batches or {}).items()
        ],
    )
    folder = REPO / "delivery"
    page = (folder / "index.html").read_text()
    for marker, value in [
        ("/*REPORT_STYLE*/", (folder / "report.css").read_text()),
        ("/*REPORT_SCRIPT*/", (folder / "report.js").read_text()),
        (
            "REPORT_DATA",
            json.dumps(data, ensure_ascii=False, separators=(",", ":")).replace("<", r"\u003c"),
        ),
    ]:
        require(page.count(marker) == 1, "cover template marker mismatch")
        page = page.replace(marker, value)
    (out / "index.html").write_text(page, encoding="utf8")


def copy_observations(source, out):
    out.mkdir()
    for name in [*(n + ".png" for n in SCREENS), *(n + ".json" for n in OBSERVATIONS)]:
        blob = plain(source / name)
        if name.endswith(".json"):
            json.loads(blob)
        else:
            require(blob.startswith(b"\x89PNG\r\n\x1a\n"), "invalid screenshot format")
        (out / name).write_bytes(blob)


def sign(home, bin_dir, target):
    cli(bin_dir / "gitfab", "manifest", target, "--workshop-key", home / "keys/workshop.key")
    cli(bin_dir / "gitfab", "check-manifest", target, "--keys", home / "keys")


def copy_repeat(source, home, out, bins):
    """Copy only verified public artifacts from a distinct, completed lab rehearsal."""
    state = read(source / "checkpoint.json")
    cfg = read(home / "config.json")
    require(
        cfg["mode"] == "rehearsal"
        and state["schema"] == "gitfab.rehearsal.v1"
        and state["completed_epoch"] >= state["started_epoch"]
        and state["config_digest"] == sha(plain(home / "config.json")),
        "repeat lab is not complete",
    )
    suite = source / "suite"
    evidence = source / "evidence"
    keys = home / "keys"
    result = offline(suite, keys, bins)
    verify(evidence, keys, bins)
    require(
        result["mode"] == "rehearsal" and result["rollbacks"] == 5, "repeat needs five rollback cases"
    )
    idx = read(evidence / "index.json")
    require(
        {r["project"]: r["run"] for r in idx} == state["primary"]
        and {r["project"]: r["rollback_run"] for r in idx} == state["rollback"],
        "repeat task mismatch",
    )
    for item in (suite, evidence):
        require(
            not item.is_symlink() and all(not f.is_symlink() for f in item.rglob("*")), "unexpected link"
        )
        shutil.copytree(item, out / item.name)
    obs = out / "observations"
    obs.mkdir()
    (obs / "board.json").write_bytes(plain(source / "board.json"))
    write(obs / "journal.json", capture(home / "memory", out / "evidence"))
    capture_rejections(source, home, obs, state.get("rejected", []))
    previous = verify_rejections(
        obs,
        set(state["primary"].values()) | set(state["rollback"].values()),
        lambda file: json.loads(cli(bins / "gitfab", "verify", "--keys", keys, file)),
    )
    sign(home, bins, obs)
    return result, previous


def pack(a):
    out = a.out.resolve()
    home = a.home.resolve()
    bins = a.bin_dir.resolve()
    cfg = read(home / "config.json")
    require(
        not out.exists()
        and cfg["mode"] == "rehearsal"
        and cfg["public_url"] == f"http://127.0.0.1:{cfg['bind_port']}",
        "private loopback rehearsals only, choose a new output",
    )
    checks = offline(a.suite, home / "keys", bins)
    require(checks["mode"] == "rehearsal" and checks["rollbacks"] == 5, "expected all rollback cases")
    verify(a.evidence, home / "keys", bins)
    out.mkdir(parents=True)
    revision = copy_source(out / "source")
    (out / "trusted-keys").mkdir()
    for key in ("runner.pub", "workshop.pub"):
        (out / "trusted-keys" / key).write_bytes(plain(home / "keys" / key))
    for source, name in ((a.suite, "suite"), (a.evidence, "evidence")):
        require(all(not f.is_symlink() for f in source.rglob("*")), "unexpected link in evidence")
        shutil.copytree(source, out / name)
    copy_observations(a.observations, out / "observations")
    write(out / "observations/journal.json", capture(home / "memory", out / "evidence"))
    sign(home, bins, out / "observations")
    for target in ["x86_64-unknown-linux-gnu", "aarch64-apple-darwin"]:
        workspace(out / "inventory", target)
    for platform, source in zip(PLATFORMS, [a.mac_bin, a.linux_bin]):
        lib = out / "bin" / platform
        lib.mkdir(parents=True)
        for name in BINARIES:
            binary = plain(source / name)
            if platform == "macos-arm64":
                ok = binary[:4] == b"\xcf\xfa\xed\xfe" and binary[4:8] == b"\x0c\0\0\x01"
            else:
                ok = binary[:6] == b"\x7fELF\x02\x01" and binary[18:20] == b"\x3e\x00"
            require(ok, "binary architecture mismatch")
            (lib / name).write_bytes(binary)
            (lib / name).chmod(0o755)
    require(bool(a.repeat) == bool(a.repeat_home), "supply both repeat options")
    repeat, interventions = (
        copy_repeat(a.repeat.resolve(), a.repeat_home.resolve(), out / "repeat", bins)
        if a.repeat
        else (None, [])
    )
    shutil.copyfile(REPO / "delivery/verify.sh", out / "verify.sh")
    (out / "verify.sh").chmod(0o755)
    write(
        out / "release.json",
        dict(
            scope="internal_rehearsal",
            revision=revision,
            evidence=checks,
            repeat=repeat,
            interventions=interventions,
            keys=read(out / "suite/summary.json")["public_keys"],
        ),
    )
    materials = write_register(out)
    build_cover(out, revision, cfg["public_url"], materials["batches"], interventions)
    hashes = []
    for file in sorted(out.rglob("*")):
        if file.is_file():
            rel = file.relative_to(out).as_posix()
            hashes.append(sha_file(file) + "  " + rel + "\n")
    (out / "seal").mkdir()
    (out / "seal/SHA256SUMS").write_text("".join(hashes))
    sign(home, bins, out / "seal")
    subprocess.run([out / "verify.sh"], cwd=out, check=True)


def compress(out):
    dest = out.parent / (out.name + ".zip")
    checksum = out.parent / (out.name + ".zip.sha256")
    require(not dest.exists() and not checksum.exists(), "export target already exists")
    with zipfile.ZipFile(dest, "x", compression=zipfile.ZIP_DEFLATED, compresslevel=6) as archive:
        for path in sorted(out.rglob("*")):
            if path.is_dir():
                continue
            require(stat.S_ISREG(path.lstat().st_mode) and not path.is_symlink(), "unexpected file")
            archive.write(path, path.relative_to(out.parent))
    with zipfile.ZipFile(dest) as archive:
        require(archive.testzip() is None, "ZIP corrupt")
    checksum.write_text(sha_file(dest) + "  " + dest.name + "\n")
    print(checksum.read_text().strip())


if __name__ == "__main__":
    os.umask(0o077)
    p = argparse.ArgumentParser(description=__doc__)
    for name in ("home", "suite", "evidence", "observations", "out"):
        p.add_argument("--" + name, type=Path, required=True)
    p.add_argument("--bin-dir", type=Path, default=REPO / "target/release")
    p.add_argument("--mac-bin", type=Path, default=REPO / "target/release")
    p.add_argument("--linux-bin", type=Path, default=REPO / "dist/linux-amd64/bin")
    p.add_argument("--repeat", type=Path, help="completed independent scripts/rehearse.py batch")
    p.add_argument("--repeat-home", type=Path, help="private home of the independent lab")
    p.add_argument("--zip", action="store_true")
    args = p.parse_args()
    pack(args)
    if args.zip:
        compress(args.out.resolve())
