#!/usr/bin/env python3
"""Materialize the five evidence folders from verified observations. Never unpack an untrusted archive."""

import argparse
import io
import json
import os
import re
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

from setup import REPO, sha
from verify_suite import PROJECTS, cli, offline, require, write


def load(path):
    return json.loads(path.read_bytes())


def uses_lab_identity(run):
    """A live forge and an isolated Hagency room can be used together during integration."""
    return any(
        isinstance(actor, str)
        and actor.partition(":")[0] in {"@gitfab_lab_owner", "@gitfab_lab_outsider"}
        for actor in (run["input"]["sender"], run["spec"]["approved_by"])
    )


def archive(root, summary, dest):
    ident = summary["run"]
    for suffix, target in [
        (".tar.gz", "delivery.tar.gz"),
        (".index.json", "handoff.json"),
        (".anchors.json", "matrix-anchors.json"),
    ]:
        source = root / (ident + suffix)
        require(source.is_file(), "missing signed evidence")
        (dest / target).write_bytes(source.read_bytes())
    task = materialize(dest / "delivery.tar.gz", dest, ident)
    require(load(dest / "release-receipt.json")["sbom_digest"] == summary["sbom"], "wrong release")
    (dest / "work-report.md").write_bytes((root / (ident + ".md")).read_bytes())
    return task


def materialize(bundle, dest, ident):
    """Regenerate display views from a Rust-verified bundle. Only fixed output names are written."""
    with tarfile.open(bundle, "r:gz") as pkg:

        def read(name):
            return pkg.extractfile(name).read()

        task = json.loads(read("task.json"))
        run = task["run"]
        project = run["project"]
        number = run["round"]
        receipt = json.loads(read("receipt.json"))
        sbom = receipt["sbom_ref"].removeprefix("sbom/")
        tests = json.loads(read(f"tests-{number}.json"))
        for src, target in [
            ("task.json", "task.json"),
            ("events.jsonl", "events.jsonl"),
            ("context.jsonl", "context.jsonl"),
            ("ledger.json", "ledger.json"),
            (f"review-{number}.json", "reviewer-verdict.json"),
            (f"changes-{number}.diff", "changes.diff"),
            (f"tests-{number}.json", "test-report.json"),
            ("receipt.json", "release-receipt.json"),
            ("release.tar.gz", "release.tar.gz"),
            ("install.sh", "install.sh"),
            ("release.md", "release.md"),
            (sbom, "sbom.spdx.json"),
            (sbom + ".sig", "sbom.spdx.json.sig"),
            (sbom + ".sha256", "sbom.sha256"),
        ]:
            (dest / target).write_bytes(read(src))
        # The signed attestation refers to the original filename in delivery.tar.gz.
        (dest / "sbom.spdx.json.sha256").write_text(receipt["sbom_digest"][7:] + "  sbom.spdx.json\n")
        with tarfile.open(fileobj=io.BytesIO(read("release.tar.gz")), mode="r:gz") as source:
            prd = source.extractfile("source/PRD.md").read()
        require(sha(prd) == project["prd_digest"], "PRD mismatch")
        (dest / "PRD.md").write_bytes(prd)
        write(dest / "spec.json", run["spec"])
        write(
            dest / "git-evidence.json",
            {
                "mode": run["mode"],
                "project": project["id"],
                "repo": project["repo"],
                "backend": project["backend"],
                "baseline": project["baseline"],
                "task": ident,
                "commit": run["build"]["sha"],
                "branch": run["build"]["branch"],
                "comparison": json.loads(read(f"comparison-{number}.json")),
                "build": run["build"],
                "release": run["release"],
            },
        )
        write(
            dest / "dashboard-record.json",
            {
                "mode": run["mode"],
                "project": project["id"],
                "task": ident,
                "state": run["stage"],
                "source": "signed task snapshot",
                "started_ms": run["started_ms"],
                "updated_ms": run["updated_ms"],
                "board": task["board_id"],
                "events": task["events"],
                "tokens": run["tokens"],
                "deployment": run.get("restored") or run["rollback"] or run["deployment"],
            },
        )
        rows = read("events.jsonl").splitlines()
        for short in ("task", "identity", "memory", "token"):
            # The ledger accepts signed memory events directly. The token file is a view; never sum both.
            kind = "memory" if short == "token" else short
            body = b"".join(
                v + b"\n" for v in rows if json.loads(v)["schema_version"] == "gitfab." + kind + ".v1"
            )
            require(body, "empty event type")
            (dest / (short + "-events.jsonl")).write_bytes(body)
        spdx = json.loads(read(sbom))
        missing = [
            {"name": i.get("name"), "version": i.get("versionInfo"), "id": i["SPDXID"]}
            for i in spdx["packages"]
            if i.get("licenseDeclared") in ("NOASSERTION", None)
        ]
        write(
            dest / "dependencies.json",
            {
                "spdx_version": spdx["spdxVersion"],
                "sha256": receipt["sbom_digest"],
                "base_images": json.loads(read(sbom + ".sig"))["base_images"],
                "cargo_lock": tests["cargo"]["lock_digest"],
                "cargo_packages": len(tests["cargo"]["packages"]),
                "dependency_edges": len(tests["cargo"]["relationships"]),
                "license_not_declared": missing,
            },
        )
        records = [receipt]
        if run.get("rollback"):
            payload = read("rollback-receipt.json")
            (dest / "rollback-receipt.json").write_bytes(payload)
            records.append(json.loads(payload))
        if run.get("restored"):
            payload = read("restore-receipt.json")
            (dest / "restore-receipt.json").write_bytes(payload)
            records.append(json.loads(payload))
        (dest / "deployment.log").write_text(
            "".join(json.dumps(v, ensure_ascii=False, sort_keys=True) + "\n" for v in records)
        )
    return task


def records(root):
    checks = []
    for path in root.glob("ac-*.json"):
        record = load(path)
        require(
            record["schema"] == "gitfab.acceptance.v1"
            and path.stem == record["acceptance_run_id"]
            and re.fullmatch(r"ac-[0-9a-f-]{36}", path.stem),
            "unexpected acceptance report",
        )
        if record["ok"]:
            checks.append(record)
    return sorted(checks, key=lambda v: v["ended_at"], reverse=True)


def batch_records(requested, defaults):
    # Rollback is submitted separately. Other checks must belong to the selected report directory.
    current = records(requested)
    if requested.resolve() == defaults.resolve():
        return current
    ids = {row["acceptance_run_id"]: row for row in current}
    for row in records(defaults):
        if row["command"] == "rollback":
            prior = ids.setdefault(row["acceptance_run_id"], row)
            require(prior == row, "conflicting report id")
    return list(ids.values())


def related(primary, checks, mode):
    for report in checks:
        if report["mode"] != mode:
            continue
        for row in report["projects"]:
            if (
                row["project_id"] == primary["project"]
                and row.get("run") == primary["run"]
                and row.get("archive") == primary["bundle_digest"]
            ):
                yield report
                break


def make_folder(opts, main, back, checks):
    single = list(related(main, checks, main["mode"]))
    active = next(v for v in single if v["command"] == "run-project")
    check_id = active["acceptance_run_id"]
    out = opts.out / check_id
    out.mkdir()
    check_dir = out / "checks"
    check_dir.mkdir()
    for record in single:
        write(check_dir / (record["acceptance_run_id"] + ".json"), record)
    task = archive(opts.suite, main, out)
    project = task["run"]["project"]
    before = next(
        v
        for v in checks
        if v["mode"] == main["mode"]
        and v["command"] == "preflight"
        and v["ended_at"] <= active["started_at"]
        and any(
            row["project_id"] == main["project"]
            and row["baseline_sha"] == project["baseline"]
            and row["prd_sha256"] == main["prd_digest"]
            and row["fixtures_sha256"] == main["tests_digest"]
            for row in v["projects"]
        )
    )
    write(out / "preflight.json", before)
    write(out / "acceptance.json", active)
    target = out / "rollback"
    target.mkdir()
    r = archive(opts.suite, back, target)
    require(
        r["run"]["rollback"]["tag"] == main["version"]
        and r["run"]["rollback"]["image"] == main["image"]
        and r["run"]["rollback"]["sha"] == main["sha"]
        and r["run"]["rollback"]["sbom_digest"] == main["sbom"],
        "inconsistent rollback target",
    )
    rb = next(v for v in related(back, checks, back["mode"]) if v["command"] == "rollback")
    write(out / "rollback-report.json", rb)
    if main["mode"] == "rehearsal":
        trial = load(opts.home / (back["run"] + "-rollback.json"))
        require(
            trial["previous"] == main["run"]
            and trial["run"] == back["run"]
            and trial["ok"]
            and trial["after_digest"] == back["bundle_digest"]
            and trial["rollback_command_id"] == rb["acceptance_run_id"],
            "rollback rehearsal differs",
        )
        write(target / "approval-challenges.json", trial)
        install = load(opts.home / ("install-" + main["run"] + ".json"))
        require(
            install["ok"]
            and install["run"] == main["run"]
            and install["probe"]["version"]["git_sha"] == main["sha"],
            "bad installation proof",
        )
        write(out / "installation.json", install)
    if main["mode"] == "rehearsal":
        mode = "隔离演练，审批使用测试身份，代码和审查使用参考实现及规则。未在外部仓库创建 PR 或 Release。"
    elif any(uses_lab_identity(t["run"]) for t in (task, r)):
        mode = "外部仓库联调，房间使用测试身份。尚未由验收方确认 Spec 或签收。"
    else:
        mode = "外部仓库运行记录，结论由验收双方填写。"
    check_kind = (
        "事后复核" if active["projects"][0].get("activation") == "existing_request" else "执行及复核"
    )
    text = f"""# {main["project"]}　{main["title"]}

{mode}

本次{check_kind}编号为 {check_id}。任务编号为 {main["run"]}，看板卡片为 {main["board_id"]}。执行、预检和复核时间分别以 task.json、preflight.json 和 acceptance.json 的记录为准。

| 核对项 | 结果 |
|---|---|
| 仓库 | {project["repo"]} |
| 基线 | {project["baseline"]} |
| 最终提交 | {main["sha"]} |
| 已部署版本 | {main["version"]} |
| 容器 | {main["image_ref"]} |
| Spec 摘要 | {main["spec"]} |
| 测试 | {main["tests"]} 项单元测试，{main["blackbox"]} 项黑盒检查 |
| Matrix | 读回 {main["thread_pairs"]} 对线程消息及看板评论 |
| 账本 | 按记录复算 {main["tokens"]} 个演示单位 |
| SPDX | {main["cargo_packages"]} 个 Cargo 包，{main["dependency_edges"]} 条依赖关系 |
| 回退试验 | {back["run"]} 从 {back["version"]} 回到 {main["version"]} |

## 阅读顺序

1. 阅读 PRD.md、spec.json、task.json 和 matrix-anchors.json。独立读回记录包含事件 ID、发送者和服务器时间。
2. 核对 git-evidence.json、changes.diff、test-report.json 和 reviewer-verdict.json。work-report.md 按时间列出经验证的活动。
3. 先验证交付包，再按手册使用 install.sh。sbom.spdx.json.sig 签署的是清单摘要，原始文件名在 delivery.tar.gz 中保留。许可证未声明的条目见 dependencies.json。
4. rollback 子目录保存第二次部署和还原记录。独立的签名包及任务索引可分别核验。
5. token-events.jsonl 是 memory-events.jsonl 中带签名的计量事件视图。按 event_id 去重，不能把两个文件分别求和后相加。
"""
    (out / "summary.md").write_text(text)
    cli(opts.bin_dir / "gitfab", "manifest", out, "--workshop-key", opts.home / "keys/workshop.key")
    return {
        "acceptance_run_id": check_id,
        "project": main["project"],
        "run": main["run"],
        "rollback_run": back["run"],
        "commit": main["sha"],
        "version": main["version"],
        "mode": main["mode"],
        "manifest": sha((out / "manifest.json").read_bytes()),
    }


def collect(opts):
    keys = opts.home / "keys"
    offline(opts.suite, keys, opts.bin_dir)
    summary = load(opts.suite / "summary.json")
    require(len(summary["runs"]) == 10, "all five rollback outcomes are required")
    checks = batch_records(opts.reports, opts.home / "acceptance")
    opts.out.mkdir(parents=True, exist_ok=False)
    result = []
    for row in summary["runs"][:5]:
        extra = next(v for v in summary["runs"][5:] if v["project"] == row["project"])
        result.append(make_folder(opts, row, extra, checks))
    write(opts.out / "index.json", result)
    cli(opts.bin_dir / "gitfab", "manifest", opts.out, "--workshop-key", keys / "workshop.key")
    return verify(opts.out, keys, opts.bin_dir)


def verify_views(folder, report):
    with tempfile.TemporaryDirectory(prefix="gitfab-views-") as scratch:
        dest = Path(scratch)
        task = materialize(folder / "delivery.tar.gz", dest, report["run"])
        require(task["run"]["id"] == report["run"], "wrong task in view")
        for regenerated in dest.iterdir():
            require(
                regenerated.read_bytes() == (folder / regenerated.name).read_bytes(),
                "view differs from signed package " + regenerated.name,
            )


def verify_acceptance(base, row, main, back):
    active = load(base / "acceptance.json")
    require(
        active["acceptance_run_id"] == row["acceptance_run_id"]
        and active == load(base / "checks" / (row["acceptance_run_id"] + ".json")),
        "mismatched primary report",
    )
    before = load(base / "preflight.json")
    require(
        before["ok"] and before["mode"] == row["mode"] and before["command"] == "preflight",
        "invalid preflight",
    )
    snapshot = load(base / "task.json")["run"]["project"]
    require(
        any(
            r["project_id"] == row["project"]
            and r["baseline_sha"] == snapshot["baseline"]
            and r["prd_sha256"] == snapshot["prd_digest"]
            and r["fixtures_sha256"] == snapshot["tests_digest"]
            and r["repo"] == snapshot["repo"]
            and r["backend"] == snapshot["backend"]
            for r in before["projects"]
        ),
        "preflight inputs differ",
    )
    for command, report, result, folder in [
        ("run-project", active, main, base),
        ("rollback", load(base / "rollback-report.json"), back, base / "rollback"),
    ]:
        require(
            report["ok"]
            and report["mode"] == row["mode"]
            and report["command"] == command
            and len(report["projects"]) == 1,
            "invalid project report",
        )
        item = report["projects"][0]
        require(
            item["project_id"] == row["project"]
            and item["run"] == result["run"]
            and item["archive"] == sha((folder / "delivery.tar.gz").read_bytes())
            and item["board"] == result["board_id"]
            and item["final_sha"] == result["sha"]
            and item["stage"] == result["stage"]
            and item["active_sha"] == main["sha"]
            and item["prd_sha256"] == snapshot["prd_digest"]
            and item["fixtures_sha256"] == snapshot["tests_digest"],
            "execution record differs from signed package",
        )
    if row["mode"] == "rehearsal":
        trial = load(base / "rollback/approval-challenges.json")
        install = load(base / "installation.json")
        require(
            trial["ok"]
            and trial["previous"] == main["run"]
            and trial["run"] == back["run"]
            and trial["rollback_command_id"] == load(base / "rollback-report.json")["acceptance_run_id"]
            and trial["after_digest"] == sha((base / "rollback/delivery.tar.gz").read_bytes())
            and install["ok"]
            and install["run"] == main["run"]
            and install["probe"]["version"]["git_sha"] == main["sha"],
            "inconsistent rehearsal observations",
        )


def verify(root, keys, bins):
    # Public material in the archive cannot replace the two keys supplied by the operator.
    cli(bins / "gitfab", "check-manifest", root, "--keys", keys)
    index = load(root / "index.json")
    require([r["project"] for r in index] == PROJECTS, "project list differs")
    for row in index:
        ident = row["acceptance_run_id"]
        require(re.fullmatch(r"ac-[0-9a-f-]{36}", ident), "unexpected archive id")
        base = root / ident
        cli(bins / "gitfab", "check-manifest", base, "--keys", keys)
        require(row["manifest"] == sha((base / "manifest.json").read_bytes()), "manifest mismatch")
        reports = []
        for folder, run in [(base, row["run"]), (base / "rollback", row["rollback_run"])]:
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
                and result["mode"] == row["mode"]
                and result["project"] == row["project"]
                and result["run"] == run,
                "wrong run",
            )
            cli(bins / "gitfab", "verify-sbom", "--keys", keys, folder / "sbom.spdx.json")
            cli(bins / "gitfab", "verify", "--keys", keys, folder / "events.jsonl")
            require(
                (folder / "token-events.jsonl").read_bytes()
                == (folder / "memory-events.jsonl").read_bytes(),
                "wrong ledger view",
            )
            require(
                load(folder / "spec.json")["digest"] == load(folder / "handoff.json")["spec"],
                "spec mismatch",
            )
            require(
                load(folder / "release-receipt.json")["sbom_digest"]
                == sha((folder / "sbom.spdx.json").read_bytes()),
                "SBOM mismatch",
            )
            verify_views(folder, result)
            reports.append(result)
        main, back = reports
        verify_acceptance(base, row, main, back)
        require(
            main["sha"] == row["commit"] == back["rollback"]["sha"]
            and main["version"] == row["version"] == back["rollback"]["tag"]
            and main["image"] == back["rollback"]["image"],
            "failed to restore the verified release",
        )
    return dict(ok=True, projects=len(index), signed_tasks=len(index) * 2, manifests=len(index) + 1)


def main():
    os.umask(0o077)
    p = argparse.ArgumentParser(description=__doc__)
    mode = p.add_mutually_exclusive_group(required=True)
    mode.add_argument("--suite", type=Path)
    mode.add_argument("--offline", type=Path)
    p.add_argument("--home", type=Path, default=Path(os.environ.get("GITFAB_HOME", REPO / "var/main")))
    p.add_argument("--out", type=Path)
    p.add_argument("--reports", type=Path)
    p.add_argument("--keys", type=Path)
    p.add_argument("--bin-dir", type=Path, default=REPO / "target/debug")
    args = p.parse_args()
    if args.offline:
        if not args.keys:
            p.error("--offline needs --keys")
        result = verify(args.offline, args.keys, args.bin_dir)
    else:
        if not args.reports or not args.out:
            p.error("--suite needs --reports and --out")
        result = collect(args)
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    try:
        main()
    except (
        OSError,
        ValueError,
        TypeError,
        KeyError,
        RuntimeError,
        IndexError,
        tarfile.TarError,
        StopIteration,
        subprocess.SubprocessError,
    ) as e:
        sys.exit(
            "Evidence verification stopped: "
            + (str(e) if isinstance(e, RuntimeError) else type(e).__name__)
        )
