"""Run the real frontend against generated layout data, isolated from live receipts."""

import argparse
import json
import os
import platform
import subprocess
import tempfile
import threading
from pathlib import Path

import browser_matrix as b

SCOPE = "synthetic-host-layout"
SAMPLE_TIME = "2026-06-01T00:00:00Z"
STAMP = 1780272000
FIELDS = ["stars", "forks", "issues", "prs", "contributors", "commits"]


def delivery():
    projects, statuses = [], []
    for i, key in enumerate(b.PROJECTS, 1):
        repo = f"example/project-{i}"
        base = {
            "tag": f"v0.0.{i}",
            "sha": str(i) * 40,
            "image": b.digest(key.encode()),
            "cases": 1,
            "deployed": SAMPLE_TIME,
            "release": f"fixture-{i}",
            "run": f"sample-run-{i}",
            "sbom": b.digest(b"sample sbom"),
            "attestation": b.digest(b"sample statement"),
            "receipt": b.digest(b"sample receipt"),
        }
        candidate = {
            "pr": i,
            "state": "open",
            "native": "missing",
            "read": SAMPLE_TIME,
            "title": f"第 {i} 项测试需求 · 核对表单与项目状态",
            "agentSpec": "2.0.0",
            "url": f"https://example.invalid/{repo}/pull/{i}",
            "sha": "a" * 40,
            "tests": [{"text": "示例检查", "test": "sample_check"}],
            "proposal": "# 测试数据\n## 使用场景\n从需求切换到交付记录。\n## 验收\n检查各个项目。",
        }
        projects.append(
            {
                "id": key,
                "title": "示例项目 " + str(i),
                "repo": repo,
                "base": base,
                "backend": "gitcode" if i in (1, 3) else "github",
                "candidate": candidate,
            }
        )
        statuses.append(
            {
                "id": key,
                "state": "matched",
                "checked": STAMP * 1000,
                **{k: base[k] for k in ("sha", "tag", "image")},
            }
        )
    return {
        "board": {
            "ok": True,
            "board": {
                "projects": projects,
                "signature": b.digest(b.encode(projects)),
                "space": "布局样例",
                "room": "测试频道",
                "requestBytes": 4096,
                "owner": "@owner:example.invalid",
                "office": "@office:example.invalid",
            },
        },
        "status": {"ok": True, "checked": STAMP * 1000, "items": statuses},
    }


def insights():
    sources, rows = [], []
    for i, host in enumerate(("github", "gitcode", "gitcode", "gitee")):
        source = {
            "id": f"fixture-{i}",
            "host": host,
            "name": f"项目 {i // 2 + 1}",
            "repo": f"example/project-{i}",
        }
        sources.append(source)
        history, snapshots = [], []
        for day in range(2, 32):
            date = f"2026-05-{day:02d}"
            history.append({"day": date, "authors": day, "commits": i + day, "new": 1})
            snapshots.append({"day": date, **{k: i + day for k in FIELDS[:4]}})
        metrics = {
            "branch": "main",
            "sha": "b" * 40,
            "success": STAMP,
            "latest": STAMP,
            "history": history,
            "snapshots": snapshots,
            "increment": 1,
            "issue_field": (i + 31) * (2 if host == "github" else 1),
            "cursor": "incremental",
            "contributors": 31,
            "commits": 31 + i,
            **snapshots[-1],
        }
        rows.append(
            {
                "source": source,
                "state": "active",
                "metrics": metrics,
                "attempt": STAMP,
                "idle": 0,
            }
        )
    plan = {
        "fields": FIELDS,
        "window": 30,
        "threshold": 7,
        "dark": False,
        "sources": sources,
        "text": "测试四个数据源与六组趋势曲线。",
    }
    return {
        "ok": True,
        "saved": False,
        "catalogue": sources,
        "history": {"active": None},
        "draft": {
            "revision": 1,
            "plan": plan,
            "engine": "fixture",
            "digest": b.digest(b.encode(plan)),
        },
        "data": {
            "digest": b.digest(b.encode(rows)),
            "items": rows,
            "interval": 1500,
            "captured": STAMP,
        },
    }


def sample():
    values = {**delivery(), "open": insights()}

    def read(path, name):
        if name is None:
            return b.expected_asset(b.ASSETS[path])
        return b.encode(values[name])

    snapshot = b.Data(17912, read)
    snapshot.meta.update(schema="gitfab.browser-fixture.v1", scope=SCOPE)
    return snapshot


def summary(snapshot, report, browser, host):
    b.demand(report and report.get("ok") is True, "browser probe did not pass")
    client = report["client"]
    b.demand(
        report.get("scope") == SCOPE
        and snapshot.meta["scope"] == SCOPE
        and client.get("name") == browser
        and client.get("platform") == host
        and client.get("version")
        and report.get("physicalTouch") is False,
        "unexpected environment",
    )
    obs = report["observations"]
    b.demand(b.passed(snapshot, obs), "incomplete browser sample")
    return {
        "scope": SCOPE,
        "client": client,
        "physicalTouch": False,
        "sizes": len(obs["sizes"]),
        "projects": len(obs["projects"]),
        "curves": len(obs["curves"]),
        "errors": obs["errors"],
        "assets": b.digest(b.encode(snapshot.meta["fingerprints"])),
    }


def launch(browser, exe, profile, url):
    if browser == "Firefox":
        return [exe, "-headless", "-no-remote", "-profile", profile, url]
    return [
        exe,
        "--headless",
        "--disable-gpu",
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-background-networking",
        "--disable-sync",
        "--disable-component-update",
        "--no-proxy-server",
        "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1",
        "--user-data-dir=" + profile,
        url,
    ]


def hosted_safari(host, env):
    # Safari uses its normal GUI profile. Keep that on a disposable guest.
    return (
        host == "Macintosh"
        and env.get("GITHUB_ACTIONS") == "true"
        and env.get("RUNNER_ENVIRONMENT") == "github-hosted"
    )


def run(browser, exe):
    host = {"Darwin": "Macintosh", "Linux": "Linux", "Windows": "Windows"}[
        platform.system()
    ]
    data = sample()
    with (
        tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as profile,
        b.Local(data) as server,
    ):
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        url = server.origin + server.prefix + "/check"
        try:
            if browser == "Safari":
                b.demand(
                    hosted_safari(host, os.environ), "requires a hosted macOS guest"
                )
                subprocess.run(
                    ["/usr/bin/open", "-a", "Safari", url], check=True, timeout=20
                )
                server.finished.wait(150)
                return summary(data, server.report, browser, host)
            with subprocess.Popen(
                launch(browser, exe, profile, url),
                stdin=subprocess.DEVNULL,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            ) as proc:
                try:
                    for _ in range(180):
                        if server.finished.wait(0.5) or proc.poll() is not None:
                            break
                    report = server.report
                    if report and not report["ok"]:
                        print("Stopped at", report["observations"]["phase"], flush=True)
                    return summary(data, report, browser, host)
                finally:
                    if proc.poll() is None:
                        proc.terminate()
                        try:
                            proc.wait(timeout=8)
                        except subprocess.TimeoutExpired:
                            proc.kill()
        finally:
            server.shutdown()
            thread.join()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("browser", choices=["Chrome", "Firefox", "Edge", "Safari"])
    parser.add_argument("exe", type=Path, nargs="?")
    args = parser.parse_args()
    if (args.browser == "Safari") != (args.exe is None):
        parser.error("provide a browser executable except on the hosted Safari guest")
    print(
        json.dumps(
            run(args.browser, args.exe.resolve(strict=True) if args.exe else None)
        )
    )
