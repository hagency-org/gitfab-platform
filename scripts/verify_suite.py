#!/usr/bin/env python3
"""Collect one 5-project acceptance rehearsal or recheck its archives completely offline."""

import argparse
import datetime as dt
from collections import defaultdict
import json
import shlex
import os
from pathlib import Path
import re
import sqlite3
import subprocess
import sys
import tarfile
import tempfile
from urllib.request import ProxyHandler, build_opener, HTTPRedirectHandler

from setup import REPO, fixture_digest, sha

PROJECTS = [f"DEMO-0{i}" for i in range(1, 6)]
GROUPS = ("project", "module", "spec", "contributor")
ENV = dict(os.environ, NO_PROXY="localhost,127.0.0.1,::1", no_proxy="localhost,127.0.0.1,::1")


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, *args):
        return None


HTTP = build_opener(ProxyHandler({}), NoRedirect())


def require(condition, message):
    if not condition:
        raise ValueError(message)


def cli(*args, code=0):
    p = subprocess.run(args, capture_output=True, timeout=300, env=ENV)
    if p.returncode != code:
        operation = (
            str(args[1]) if len(args) > 1 and re.fullmatch("[a-z-]+", str(args[1])) else "operation"
        )
        raise RuntimeError(f"{Path(args[0]).name} {operation} returned {p.returncode}")
    return p.stdout.decode()


def write(file, obj):
    file.write_text(json.dumps(obj, ensure_ascii=False, sort_keys=True, indent=2) + "\n")


def health(port, report):
    def get(route):
        with HTTP.open(f"http://127.0.0.1:{int(port)}/{route}", timeout=5) as reply:
            require(reply.status == 200, "unexpected HTTP status")
            return json.loads(reply.read(4096))

    ping = get("health")
    version = get("version")
    require(
        ping["status"] == "ok"
        and report["version"] == version["version"]
        and report["sha"] == version["git_sha"],
        f"{report['project']} health or version mismatch",
    )
    return {"health": ping, "version": version, "port": port}


def ledger(rows):
    groups = {key: defaultdict(int) for key in GROUPS}
    total = 0
    seen = set()
    for row in rows:
        require(
            row["event_id"] not in seen and type(row["token_delta"]) is int,
            "duplicate or non-integer event",
        )
        seen.add(row["event_id"])
        total += row["token_delta"]
        for key in GROUPS:
            groups[key][row[key]] += row["token_delta"]
    return {"events": len(rows), "total": total, **{"by_" + k: dict(v) for k, v in groups.items()}}


def challenge(image, rows, keys):
    """Expose only a public verification key and the signed memory subset to the independent binary."""
    with tempfile.TemporaryDirectory() as folder:
        d = Path(folder).resolve()
        d.chmod(0o755)
        public = d / "workshop.pub"
        public.write_bytes((keys / public.name).read_bytes())
        public.chmod(0o644)

        def run(events, code):
            content = "".join(json.dumps(row, ensure_ascii=False) + "\n" for row in events).encode()
            data = d / (sha(content)[7:] + ".jsonl")
            with data.open("xb") as file:
                file.write(content)
                file.flush()
                os.fsync(file.fileno())
            data.chmod(0o644)
            return json.loads(
                cli(
                    "docker",
                    "run",
                    "--rm",
                    "--pull=never",
                    "--network",
                    "none",
                    "--read-only",
                    "--cap-drop",
                    "ALL",
                    "--security-opt",
                    "no-new-privileges",
                    "--entrypoint",
                    "ledger",
                    "-v",
                    str(d) + ":/data:ro",
                    image,
                    "--keys",
                    "/data",
                    "/data/" + data.name,
                    code=code,
                )
            )

        valid = run(rows, 0)
        expected = ledger(rows)
        require(valid == dict(expected, ok=True, duplicates=0), "independent totals disagree")
        duplicate = run([*rows, rows[0]], 0)
        require(
            duplicate == dict(expected, ok=True, events=len(rows) + 1, duplicates=1),
            "duplicate ledger totals or row count differ",
        )
        forged = run([{**rows[0], "token_delta": rows[0]["token_delta"] + 1}, *rows[1:]], 1)
        require(
            not forged["ok"]
            and forged["errors"][0]["code"] == "bad_signature"
            and "total" not in forged,
            "tamper challenge failed",
        )
        return {
            "binary": "DEMO-05/ledger",
            "verified": valid,
            "duplicate": duplicate,
            "tampered": forged,
        }


def pick(runs, requested, rollback):
    selected = {}
    for r in sorted(runs, key=lambda r: r["updated_ms"], reverse=True):
        if r["stage"] == "complete" and (not requested or r["id"] in requested):
            selected.setdefault(r["project"]["id"], r)
    require(sorted(selected) == PROJECTS, "need one completed run for each project")
    chosen = [selected[key] for key in PROJECTS]
    if requested:
        require(sorted(r["id"] for r in chosen) == sorted(requested), "unexpected or repeated run ID")
    restored = set()
    for ident in rollback or []:
        extra = next((r for r in runs if r["id"] == ident and r["stage"] == "rolled_back"), None)
        require(
            extra is not None and extra["project"]["id"] not in restored,
            "expected one rolled-back run per project",
        )
        restored.add(extra["project"]["id"])
        chosen.append(extra)
    return chosen


def verify_refs(home, run):
    path = (
        home / "sources" / run["project"]["id"]
        if run["mode"] == "rehearsal"
        else home / "work" / run["id"]
    )
    for ref in ["refs/heads/gitfab/" + run["id"], "refs/tags/" + run["release"]["tag"]]:
        if run["mode"] == "live":
            domain = {"gitcode": "gitcode.com", "github": "github.com"}[run["project"]["backend"]]
            remote = "https://" + domain + "/" + run["project"]["repo"] + ".git"
            require(
                cli("git", "-C", path, "remote", "get-url", "origin").strip() == remote, "wrong remote"
            )
            head = cli(
                "git",
                "-C",
                path,
                "-c",
                "credential.helper=",
                "-c",
                "credential.helper=!" + shlex.quote(str(REPO / "scripts/gitfab-git-credential")),
                "-c",
                "credential.interactive=false",
                "-c",
                "http.followRedirects=false",
                "ls-remote",
                "--exit-code",
                remote,
                ref,
            ).split()[0]
        else:
            head = cli("git", "-C", path, "rev-parse", "--verify", ref).strip()
        require(head == run["build"]["sha"], "wrong branch/tag SHA")


def inspect_bundle(bin_dir, file, keys):
    index = file.with_name(file.name.removesuffix(".tar.gz") + ".index.json")
    args = ["--index", index] if index.exists() else []
    anchors = file.with_name(file.name.removesuffix(".tar.gz") + ".anchors.json")
    if anchors.exists():
        args.extend(["--anchors", anchors])
    report = json.loads(cli(bin_dir / "gitfab-platform", "check", file, "--keys", keys, *args))
    if index.exists():
        report["index_digest"] = sha(index.read_bytes())
    require(report["ok"], "signature rejected")
    with tarfile.open(file, "r:gz") as archive:

        def read(name):
            return archive.extractfile(name).read()

        task = json.loads(read("task.json"))
        run = task["run"]
        if anchors.exists():
            observed = json.loads(anchors.read_bytes())
            require(
                observed["root"]["event_id"] == run["input"]["root"]
                and observed["approval"]["event_id"] == run["spec"]["approval_event"]
                and observed["root"]["sender"] == run["input"]["sender"]
                and observed["room"] == run["input"]["room"]
                and [
                    (v["revision"], v["action"], v["comment_id"], v["event_id"])
                    for v in observed["events"]
                ]
                == [
                    (e["revision"], e["action"], e["comment"], e["thread"])
                    for e in task["events"]
                    if e["action"] != "readback_verified"
                ],
                "observations differ from signed history",
            )
            report.update(anchors_digest=sha(anchors.read_bytes()), thread_pairs=len(observed["events"]))
        tests = json.loads(read(f"tests-{run['round']}.json"))
        data = read("events.jsonl")
        events = [
            json.loads(line)
            for line in data.splitlines()
            if json.loads(line)["schema_version"] == "gitfab.memory.v1"
        ]
        require(ledger(events)["total"] == report["tokens"], "recalculation failed")
        tests_passed = sum(
            int(n) for n in re.findall(r"ok\. (\d+) passed", "\n".join(tests["summaries"]))
        )
        require(
            tests_passed > 0 and not any("FAILED" in line for line in tests["summaries"]),
            "missing passing tests",
        )
        report.update(
            tests=tests_passed,
            bundle_digest=sha(file.read_bytes()),
            matrix=run["input"]["matrix"],
            backend=run["project"]["backend"],
            branch=run["build"]["branch"],
            tests_digest=run["project"]["tests_digest"],
            prd_digest=run["project"]["prd_digest"],
            spec=run["spec"]["digest"],
            machine=tests.get("machine"),
            runner=tests.get("runner"),
            rustc=tests.get("rustc"),
            docker=tests.get("container_engine"),
            buildx=tests.get("buildx"),
            platform=tests.get("image_platform"),
            sbom=run["deployment"]["sbom_digest"],
            review=run["review"]["verdict"],
            checks=run["build"]["checks"],
            release=run["release"]["url"],
            pr=run["build"]["pr"],
            approver=run["spec"]["approved_by"],
            approval_event=run["spec"]["approval_event"],
            round=run["round"],
            title=run["project"]["title"],
        )
        if "cargo" in tests:
            cargo = tests["cargo"]
            report.update(
                cargo_packages=len(cargo["packages"]),
                cargo_licenses_unknown=cargo["noassertion"],
                dependency_edges=len(cargo["relationships"]),
                cargo_lock=cargo["lock_digest"],
            )
        receipt = b"".join(
            json.dumps(json.loads(read(name))).encode() + b"\n"
            for name in (
                ["receipt.json", "rollback-receipt.json", "restore-receipt.json"] if run.get("restored") else
                ["receipt.json", "rollback-receipt.json"] if run["rollback"] else ["receipt.json"]
            )
        )
        return report, events, data, receipt


def collect(opts):
    home = opts.home.resolve()
    out = opts.output.resolve()
    bins = opts.bin_dir.resolve()
    out.mkdir(parents=True, exist_ok=False)
    keys = out / "public"
    keys.mkdir()
    for name in ("runner.pub", "workshop.pub"):
        (keys / name).write_bytes((home / "keys" / name).read_bytes())
    platform = bins / "gitfab-platform"
    selected = pick(json.loads(cli(platform, "--home", home, "status")), opts.runs, opts.rollback)
    all_rows = []
    results = []
    image = None
    for run in selected:
        project = run["project"]
        name = project["id"]
        ident = run["id"]
        require(re.fullmatch(r"gf-[a-f0-9]{20}", ident), "unexpected run ID")
        print(name, ident, "export + verify", flush=True)
        file = out / (ident + ".tar.gz")
        exported = json.loads(cli(platform, "--home", home, "export", ident, "--out", file))
        if run["input"]["matrix"]:
            with sqlite3.connect((home / "workshop.sqlite").as_uri() + "?mode=rw", uri=True) as db:
                db.execute("PRAGMA query_only=ON")
                row = db.execute(
                    "SELECT value FROM settings WHERE key=?", (f"{ident}-v{run['version']}-index",)
                ).fetchone()
            if row:
                record = json.loads(row[0])
                require(
                    record["attachment"].startswith("att_")
                    and record["index"]["revision"] == run["version"],
                    "invalid readback",
                )
                write(out / (ident + ".index.json"), record["index"])
                if not opts.without_matrix:
                    observed = json.loads(cli(platform, "--home", home, "anchors", ident))
                    write(out / (ident + ".anchors.json"), observed)
            else:
                require(opts.allow_missing_index, "index has not been read back yet")
        report, rows, data, receipt = inspect_bundle(bins, file, keys)
        require(
            report["bundle_digest"] == exported["bundle_digest"] and ident == report["run"],
            "export mismatch",
        )
        events = home / "memory" / ident / "events.jsonl"
        require(data == events.read_bytes(), "memory differs from archive")
        cli(bins / "gitfab", "verify", "--keys", keys, events)
        if not opts.without_matrix:
            require(report["matrix"] and report["board_id"], "missing task readback")
        verify_refs(home, run)
        fixture = REPO / "acceptance/fixtures" / name
        require(
            fixture_digest(fixture) == project["tests_digest"], "current tests differ from frozen inputs"
        )
        image_id = report["image"]
        platform_id = cli(
            "docker", "image", "inspect", "--format", "{{.Os}}/{{.Architecture}}", image_id
        ).strip()
        require(not report["platform"] or report["platform"] == platform_id, "image platform mismatch")
        report["platform"] = platform_id
        if name == "DEMO-05":
            image = image_id
        if report["stage"] == "complete":
            report["probe"] = health(project["port"], report)
            checks = json.loads(
                cli(
                    sys.executable,
                    REPO / "acceptance/lib/container_check.py",
                    fixture / "cases.json",
                    image_id,
                    "--release",
                    report["version"],
                    "--sha",
                    report["sha"],
                )
            )
            require(
                checks["ok"]
                and all(not v["failed"] for v in checks["sections"].values())
                and sum(v["passed"] for v in checks["sections"].values()) == report["blackbox"],
                "black box rerun mismatch",
            )
            report["retest"] = checks
        else:
            prev = next(t for t in results if t["project"] == name)
            d = report["rollback"]
            require(
                d["tag"] == prev["version"]
                and d["sha"] == prev["sha"]
                and d["image"] == prev["image"]
                and d["sbom_digest"] == prev["sbom"],
                "rollback target mismatch",
            )
        with tempfile.TemporaryDirectory() as tmp:
            receipts = Path(tmp) / "receipts.jsonl"
            receipts.write_bytes(receipt)
            text = cli(bins / "gitfab", "report", "--keys", keys, "--project", name, events, receipts)
            (out / (ident + ".md")).write_text(text)
        results.append(report)
        all_rows.extend(rows)
    mode = selected[0]["mode"]
    require(all(r["mode"] == mode for r in results), "mixed modes")
    audit = challenge(image, all_rows, keys)
    write(out / "ledger-challenge.json", audit)
    normal = results[:5]
    result = dict(
        schema="gitfab.suite.v1",
        mode=mode,
        generated=dt.datetime.now(dt.timezone.utc).isoformat(),
        tests=sum(r["tests"] for r in normal),
        blackbox=sum(r["blackbox"] for r in normal),
        tokens=sum(r["tokens"] for r in normal),
        ledger=ledger(all_rows),
        runs=results,
        public_keys={k.name: sha(k.read_bytes()) for k in keys.iterdir()},
    )
    write(out / "summary.json", result)
    cli(bins / "gitfab", "manifest", out, "--workshop-key", home / "keys/workshop.key")
    return offline(out, keys, bins)


def offline(out, keys, bins, legacy=False):
    """Use only trust anchors, the archived material and local binaries. Never run archived code."""
    cli(bins / "gitfab", "check-manifest", out, *([] if legacy else ["--keys", keys]))
    summary = json.loads((out / "summary.json").read_bytes())
    require(
        summary["schema"] == "gitfab.suite.v1" and 5 <= len(summary["runs"]) <= 10, "wrong run count"
    )
    files = sorted(out.glob("*.tar.gz"))
    require(len(files) == len(summary["runs"]), "archive count mismatch")
    reports = []
    rows = []
    for item in summary["runs"]:
        ident = item["run"]
        require(re.fullmatch(r"gf-[a-f0-9]{20}", ident), "invalid run ID")
        file = out / (ident + ".tar.gz")
        report, events, _, _ = inspect_bundle(bins, file, keys)
        require(
            all(item.get(k) == v for k, v in report.items() if v is not None or k != "platform"),
            "summary differs from signed evidence",
        )
        require(
            report["run"] == ident
            and report["mode"] == summary["mode"]
            and report.get("index_digest") == item.get("index_digest")
            and report.get("anchors_digest") == item.get("anchors_digest"),
            "run mismatch",
        )
        reports.append(report)
        rows.extend(events)
    require(
        [r["project"] for r in reports[:5]] == PROJECTS
        and all(r["stage"] == "complete" for r in reports[:5]),
        "wrong suite",
    )
    require(len({r["project"] for r in reports[5:]}) == len(reports) - 5, "duplicate rollback project")
    for r in reports[5:]:
        prev = next(t for t in reports[:5] if t["project"] == r["project"])
        require(
            r["stage"] == "rolled_back"
            and r["rollback"]["sha"] == prev["sha"]
            and r["rollback"]["tag"] == prev["version"]
            and r["rollback"]["image"] == prev["image"]
            and r["rollback"]["sbom_digest"] == prev["sbom"],
            "rollback mismatch",
        )
    require(summary["ledger"] == ledger(rows), "independent totals differ")
    evidence = json.loads((out / "ledger-challenge.json").read_bytes())
    require(
        evidence["verified"] == dict(ledger(rows), ok=True, duplicates=0)
        and evidence["duplicate"] == dict(ledger(rows), ok=True, events=len(rows) + 1, duplicates=1)
        and not evidence["tampered"]["ok"]
        and evidence["tampered"]["errors"][0]["code"] == "bad_signature",
        "wrong challenge report",
    )
    for name in ("runner.pub", "workshop.pub"):
        require(
            (keys / name).read_bytes() == (out / "public" / name).read_bytes()
            and sha((keys / name).read_bytes()) == summary["public_keys"][name],
            "untrusted public key",
        )
    for key in ["tokens", "tests", "blackbox"]:
        require(summary[key] == sum(r[key] for r in reports[:5]), "summary total mismatch")
    return dict(
        ok=True,
        mode=summary["mode"],
        projects=5,
        archives=len(files),
        rollbacks=len(reports) - 5,
        tests=summary["tests"],
        blackbox=summary["blackbox"],
        units=summary["tokens"],
        units_including_rollback=summary["ledger"]["total"],
        thread_pairs=sum(i.get("thread_pairs", 0) for i in reports),
        cargo_packages=sum(i.get("cargo_packages", 0) for i in reports[:5]),
    )


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--output", type=Path, help="new directory, never overwritten")
    group.add_argument("--offline", type=Path, help="previously collected directory")
    parser.add_argument(
        "--legacy-unsigned",
        action="store_true",
        help="earlier local rehearsals with a checksum-only outer manifest",
    )
    parser.add_argument("--keys", type=Path, help="pinned public keys required for offline check")
    parser.add_argument("--home", type=Path, default=Path(os.getenv("GITFAB_HOME", REPO / "var/lab")))
    parser.add_argument("--bin-dir", type=Path, default=REPO / "target/debug")
    parser.add_argument("--runs", nargs=5)
    parser.add_argument("--rollback", action="append", help="repeat once per extra rollback test")
    parser.add_argument("--allow-missing-index", action="store_true", help="legacy rehearsals only")
    parser.add_argument("--without-matrix", action="store_true", help="allow API-only rehearsal runs")
    args = parser.parse_args()
    if args.offline and not args.keys:
        parser.error("--offline requires independent --keys")
    result = (
        offline(args.offline, args.keys, args.bin_dir, args.legacy_unsigned)
        if args.offline
        else collect(args)
    )
    print(json.dumps(result, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, TypeError, RuntimeError, subprocess.TimeoutExpired) as e:
        sys.exit(f"Verification stopped: {e}")
