#!/usr/bin/env python3
"""Export one completed, approved task for Beta review. Does not start a task or publish a release."""

import argparse
import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

from accept import current_index
from evidence import load, materialize, records, uses_lab_identity, verify_views
from setup import REPO, sha
from verify_suite import cli, inspect_bundle, write


def require(value, message):
    if not value:
        raise RuntimeError(message)


AC = r"ac-[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}"
GF = r"gf-[a-f0-9]{20}"
ORIGINS = {
    "existing_request": "已有任务的事后复核",
    "loopback_fixture": "隔离房间中的测试身份",
    "new_room_request": "命令启动后的新房间请求",
}


def same_baseline(before, active, row):
    return (
        before["mode"] == active["mode"]
        and before["command"] == "preflight"
        and before["ok"]
        and before["ended_at"] <= active["started_at"]
        and before.get("output_scope") == "read_only"
        and any(
            all(
                r[key] == row[key]
                for key in (
                    "project_id",
                    "repo",
                    "backend",
                    "prd_sha256",
                    "fixtures_sha256",
                    "baseline_sha",
                )
            )
            for r in before["projects"]
        )
    )


def check_identity(run, require_live):
    if require_live:
        require(not uses_lab_identity(run), "lab identity cannot attest a live Beta approval")


def request(active, require_live):
    require(
        active["schema"] == "gitfab.acceptance.v1"
        and re.fullmatch(AC, active["acceptance_run_id"])
        and active["ok"]
        and active["command"] == "run-project"
        and len(active["projects"]) == 1,
        "one successful run-project report is required",
    )
    item = active["projects"][0]
    require(
        re.fullmatch(GF, item["run"])
        and item["stage"] == "complete"
        and item["project_id"] == active["project_id"]
        and item["final_sha"] == item["active_sha"]
        and item["activation"] in ORIGINS
        and active["mode"] in {"live", "rehearsal"}
        and (
            item["activation"] == "existing_request"
            or (item["activation"] == "new_room_request") == (active["mode"] == "live")
        ),
        "inconsistent task or origin",
    )
    if require_live:
        require(
            active["mode"] == "live"
            and item["activation"] == "new_room_request"
            and active["environment"]["native_x86_64_linux"],
            "new live request on native Linux required",
        )
    return item


def verify(folder, keys, bins, require_live):
    cli(bins / "gitfab", "check-manifest", folder, "--keys", keys)
    active = load(folder / "acceptance.json")
    r = request(active, require_live)
    require(active["acceptance_run_id"] == folder.name, "keep the original ac- folder name")
    require(same_baseline(load(folder / "preflight.json"), active, r), "preflight mismatch")
    file = folder / "delivery.tar.gz"
    result = json.loads(
        cli(
            bins / "gitfab-platform",
            "check",
            file,
            "--keys",
            keys,
            "--index",
            folder / "handoff.json",
            "--anchors",
            folder / "matrix-anchors.json",
        )
    )
    require(
        result["ok"]
        and result["stage"] == r["stage"]
        and active["mode"] == result["mode"]
        and sha(file.read_bytes()) == r["archive"]
        and sha((folder / "handoff.json").read_bytes()) == r["index"]
        and result["run"] == r["run"]
        and result["project"] == r["project_id"]
        and result["sha"] == r["final_sha"]
        and result["board_id"] == r["board"]
        and result["version"] == r["release"]
        and result["image"] == r["image"]
        and result["tokens"] == r["tokens"]
        and result["blackbox"] == r["blackbox"],
        "report differs from the signed task",
    )
    verify_views(folder, result)
    run = load(folder / "task.json")["run"]
    check_identity(run, require_live)
    project = run["project"]
    require(
        project["baseline"] == r["baseline_sha"]
        and project["prd_digest"] == r["prd_sha256"]
        and project["tests_digest"] == r["fixtures_sha256"]
        and project["repo"] == r["repo"]
        and project["backend"] == r["backend"],
        "project inputs differ",
    )
    cli(bins / "gitfab", "verify", "--keys", keys, folder / "events.jsonl")
    cli(bins / "gitfab", "verify-sbom", "--keys", keys, folder / "sbom.spdx.json")
    info = load(folder / "beta.json")
    require(
        info["schema"] == "gitfab.project_review.v1"
        and info["acceptance_run_id"] == active["acceptance_run_id"]
        and info["run"] == result["run"]
        and info["activation"] == r["activation"]
        and info["readback"] == sha((folder / "matrix-anchors.json").read_bytes())
        and info["issued_observation"] == r["anchors"]
        and info["mode"] == active["mode"]
        and info["beta_acceptance"] == "pending"
        and info["rollback"] == "outside_this_export",
        "scope or readback mismatch",
    )
    return dict(ok=True, **info)


def collect(a):
    require(
        a.reports and a.out and re.fullmatch(AC, a.id),
        "specify report directory, ac- id and output directory",
    )
    active = load(a.reports / (a.id + ".json"))
    r = request(active, a.require_live)
    require(active["acceptance_run_id"] == a.id, "report name does not match its id")
    before = next((report for report in records(a.reports) if same_baseline(report, active, r)), None)
    require(before, "no matching earlier preflight in this report directory")
    root = a.out.resolve()
    root.mkdir(parents=True, exist_ok=True)
    output = root / a.id
    require(not output.exists(), "export already exists")
    bins = a.bin_dir.resolve()
    home = a.home.resolve()
    keys = home / "keys"
    task = r["run"]

    def app(*cmd):
        return json.loads(cli(bins / "gitfab-platform", "--home", home, *cmd))

    snapshot = app("status", task)
    run = snapshot["run"]
    require(
        run["stage"] == "complete"
        and run["id"] == task
        and run["input"]["matrix"]
        and run["mode"] == active["mode"]
        and not snapshot["pending"],
        "wait for completed task and readback",
    )
    check_identity(run, a.require_live)
    index = current_index(home, run)
    require(index, "no task attachment")
    with tempfile.TemporaryDirectory(dir=root) as temp:
        work = Path(temp)
        staging = work / a.id
        staging.mkdir()
        file = work / (task + ".tar.gz")
        raw = app("export", task, "--out", file)
        require(raw["bundle_digest"] == r["archive"], "changed task archive")
        attachment = work / (task + ".index.json")
        write(attachment, index)
        observation = work / (task + ".anchors.json")
        write(observation, app("anchors", task))
        report, _, events, _ = inspect_bundle(bins, file, keys)
        require(
            report["run"] == task
            and report["matrix"]
            and report["sha"] == r["final_sha"]
            and report["tests"] == r["tests"]
            and report["index_digest"] == r["index"]
            and report["thread_pairs"] == r["thread_pairs"]
            and events == (home / "memory" / task / "events.jsonl").read_bytes(),
            "export does not match the approved input",
        )
        materialize(file, staging, task)
        write(staging / "acceptance.json", active)
        write(staging / "preflight.json", before)
        file.rename(staging / "delivery.tar.gz")
        attachment.rename(staging / "handoff.json")
        observation.rename(staging / "matrix-anchors.json")
        write(
            staging / "beta.json",
            dict(
                schema="gitfab.project_review.v1",
                acceptance_run_id=a.id,
                run=task,
                mode=active["mode"],
                activation=r["activation"],
                beta_acceptance="pending",
                issued_observation=r["anchors"],
                readback=report["anchors_digest"],
                rollback="outside_this_export",
            ),
        )
        kind = (
            "隔离演练，使用测试身份、参考实现和本地 Git"
            if active["mode"] == "rehearsal"
            else ("外部仓库联调，房间使用测试身份" if uses_lab_identity(run) else "真实配置的执行记录")
        )
        text = f"""# {r["project_id"]} 单项目阶段复核

{kind}。本次来源为{ORIGINS[r["activation"]]}。等待双方确认，未代填 Beta 结论。此包只核验单个已完成版本，不包含回退测试或五项目总验收。

| 项目 | 记录 |
| --- | --- |
| 验收编号 | {a.id} |
| 任务 | {task} |
| 原看板 | {r["board"]} |
| 版本 | {r["release"]} |
| 提交 | {r["final_sha"]} |
| 测试 | {r["tests"]} 项单元测试，{r["blackbox"]} 项黑盒检查 |
| 回写 | {r["thread_pairs"]} 对消息与评论 |

请先在新目录验签，再核对 preflight.json、acceptance.json、PRD.md、spec.json、git-evidence.json、test-report.json、reviewer-verdict.json、release-receipt.json 与 sbom.spdx.json。原始签名包在 delivery.tar.gz。导出时会重新读回原任务，beta.json 分别保存验收命令和本次读回时的观察记录摘要。另行记录问题清单、送达及确认时间。
"""
        (staging / "summary.md").write_text(text, encoding="utf8")
        cli(bins / "gitfab", "manifest", staging, "--workshop-key", keys / "workshop.key")
        checked = verify(staging, keys, bins, a.require_live)
        staging.rename(output)
        return checked


def main():
    p = argparse.ArgumentParser(description=__doc__)
    group = p.add_mutually_exclusive_group(required=True)
    group.add_argument("--id", help="acceptance id ac-… from run-project")
    group.add_argument("--offline", type=Path, help="standalone ac- directory")
    p.add_argument("--reports", type=Path)
    p.add_argument("--out", type=Path)
    p.add_argument("--keys", type=Path)
    p.add_argument("--require-live", action="store_true")
    p.add_argument(
        "--bin-dir", type=Path, default=Path(os.getenv("GITFAB_BIN_DIR", REPO / "target/debug"))
    )
    p.add_argument("--home", type=Path, default=Path(os.getenv("GITFAB_HOME", REPO / "var/main")))
    a = p.parse_args()
    if a.offline:
        require(a.keys, "supply independent public keys")
        return verify(a.offline.resolve(), a.keys.resolve(), a.bin_dir.resolve(), a.require_live)
    return collect(a)


if __name__ == "__main__":
    os.umask(0o077)
    try:
        print(json.dumps(main(), ensure_ascii=False))
    except (
        RuntimeError,
        ValueError,
        TypeError,
        KeyError,
        OSError,
        IndexError,
        subprocess.SubprocessError,
    ) as e:
        sys.exit(
            "Project export stopped. " + (str(e) if isinstance(e, RuntimeError) else type(e).__name__)
        )
