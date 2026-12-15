"""Build the portable material and actual command register. Standard library only."""

import hashlib
import json
import re

BINS = ("gitfab", "gitfab-platform", "gitfab-forge", "gitfab-runner")
OS = ("macos-arm64", "linux-amd64")
TOOLS = {
    "preflight",
    "run-project",
    "rollback",
    "verify-release",
    "verify-events",
    "verify-ledger",
    "verify-blackbox",
}


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def read(path):
    return json.loads(path.read_bytes())


def sha(data):
    return "sha256:" + hashlib.sha256(data).hexdigest()


def digest(file):
    require(file.is_file() and not file.is_symlink(), "missing material")
    return sha(file.read_bytes())


def group(root, paths):
    items = {
        p.relative_to(root).as_posix(): digest(p)
        for p in sorted(set(paths))
        if p.is_file() and p.name != ".DS_Store"
    }
    require(items, "empty material group")
    return {
        "sha256": sha(b"".join(k.encode() + b"\0" + v.encode() + b"\n" for k, v in items.items())),
        "files": items,
    }


def command_register(root, folder, binaries):
    src = root / "source"
    driver = digest(src / "scripts/accept.py")
    register = {}
    reports = folder / "evidence"
    for case in read(reports / "index.json"):
        path = reports / case["acceptance_run_id"]
        for item in [
            path / "preflight.json",
            path / "acceptance.json",
            path / "rollback-report.json",
            *sorted((path / "checks").glob("ac-*.json")),
        ]:
            data = read(item)
            ident = data["acceptance_run_id"]
            name = data["command"]
            require(
                data["mode"] == "rehearsal"
                and data["ok"]
                and name in TOOLS
                and re.fullmatch(r"ac-[0-9a-f-]{36}", ident)
                and not data["failure_stage"],
                "unexpected command report",
            )
            entry = digest(src / "acceptance" / (name + ".sh"))
            matched = next(
                (target for target, tools in binaries.items() if tools == data["binary_sha256"]), None
            )
            matches = (
                bool(matched) and data["driver_sha256"] == driver and data["entrypoint_sha256"] == entry
            )
            require(
                matches or (folder == root and name == "rollback"), "driver or tool drift in the replay"
            )
            if ident in register:
                require(
                    digest(item) == register[ident]["report_sha256"],
                    "conflicting evidence for a command",
                )
                continue
            register[ident] = {
                "command": name,
                "project": data["project_id"],
                "activation": data["projects"][0].get("activation") if name == "run-project" else None,
                "started_at": data["started_at"],
                "ended_at": data["ended_at"],
                "report": item.relative_to(root).as_posix(),
                "report_sha256": digest(item),
                "entrypoint_sha256": data["entrypoint_sha256"],
                "driver_sha256": data["driver_sha256"],
                "binary_sha256": data["binary_sha256"],
                "matching_target": matched,
                "matches_this_distribution": matches,
            }
    require({v["command"] for v in register.values()} == TOOLS, "missing acceptance command")
    return dict(sorted(register.items(), key=lambda x: (x[1]["started_at"], x[0])))


def batch(root, folder, binaries, inputs):
    e = folder / "evidence"
    cases = read(e / "index.json")
    summary = read(folder / "suite/summary.json")
    require(
        len(cases) == 5 and len(summary["runs"]) == 10 and summary["mode"] == "rehearsal", "wrong suite"
    )
    observed = read(folder / "observations/board.json")
    require(len(observed) == 10, "incomplete board observation")
    mapping = {row["run"]: row for row in observed}
    for row in summary["runs"]:
        obs = mapping[row["run"]]
        require(
            obs["matched_download"]
            and obs["result_links"]
            and obs["create_replay"]
            and obs["comment_replay"]
            and all(obs[v].startswith("409 ") for v in ("create_conflict", "comment_conflict"))
            and all(obs[v].startswith("401 ") for v in ("nonmember_read", "nonmember_write"))
            and obs["board_id"] == row["board_id"]
            and obs["verified_thread_and_comment_pairs"] == row["thread_pairs"],
            "board details differ",
        )
        frozen = inputs[row["project"]]
        require(
            row["prd_digest"] == frozen["prd_sha256"]
            and row["tests_digest"] == frozen["fixtures_sha256"],
            "input materials differ",
        )
    ids = []
    for i, case in enumerate(cases):
        path = e / case["acceptance_run_id"]
        activation = read(path / "acceptance.json")["projects"][0]["activation"]
        require(
            activation == ("existing_request" if folder == root else "loopback_fixture"),
            "unexpected activation source",
        )
        for ix, directory in [(i, path), (i + 5, path / "rollback")]:
            row = summary["runs"][ix]
            run = row["run"]
            ids.append(run)
            require(
                run == case["run" if ix < 5 else "rollback_run"] and case["project"] == row["project"],
                "tasks do not align",
            )
            for source, target in [
                (".tar.gz", "delivery.tar.gz"),
                (".index.json", "handoff.json"),
                (".anchors.json", "matrix-anchors.json"),
                (".md", "work-report.md"),
            ]:
                require(
                    digest(folder / "suite" / (run + source)) == digest(directory / target),
                    "mismatched task files",
                )
    return {
        "runs": ids,
        "keys": summary["public_keys"],
        "thread_pairs": sum(row["thread_pairs"] for row in summary["runs"]),
        "tests": summary["tests"],
        "blackbox": summary["blackbox"],
        "commands": command_register(root, folder, binaries),
    }


def build(root):
    src = root / "source"
    accept = src / "acceptance"
    fixtures = accept / "fixtures"
    inputs = {}
    prds = []
    all_cases = []
    for n in range(1, 6):
        demo = f"DEMO-{n:02}"
        paths = fixtures / demo
        prd = paths / ("PRD-" + demo + "-v1.md")
        prds.append(prd)
        all_cases.extend(paths.rglob("*"))
        inputs[demo] = {
            "prd": prd.relative_to(root).as_posix(),
            "prd_sha256": digest(prd),
            "fixtures_sha256": group(paths, paths.rglob("*"))["sha256"],
        }
    binaries = {target: {name: digest(root / "bin" / target / name) for name in BINS} for target in OS}
    batches = {"display": batch(root, root, binaries, inputs)}
    dirs = [root]
    if (root / "repeat").exists():
        dirs.append(root / "repeat")
        a = batches["display"]
        b = batch(root, root / "repeat", binaries, inputs)
        require(
            not set(a["runs"]).intersection(b["runs"])
            and not set(a["commands"]).intersection(b["commands"])
            and not set(a["keys"].values()).intersection(b["keys"].values()),
            "the two batches must be independent",
        )
        require((a["tests"], a["blackbox"]) == (b["tests"], b["blackbox"]), "different test scope")
        batches["repeat"] = b
    groups = {
        "PRD": group(root, prds),
        "scripts": group(
            root,
            [
                *accept.glob("*.sh"),
                *(accept / "lib").rglob("*.py"),
                *(src / "scripts").rglob("*"),
                *(src / "adapters").rglob("*"),
            ],
        ),
        "fixtures": group(root, all_cases),
        "schemas": group(
            root,
            [
                src / "crates/gitfab-events/src/schema.rs",
                src / "crates/gitfab-events/src/canonical.rs",
                fixtures / "DEMO-05/valid.jsonl",
                *(root / "evidence").glob("*/events.jsonl"),
            ],
        ),
        "keys": group(
            root,
            [
                *(root / "trusted-keys").glob("*.pub"),
                *(fixtures / "DEMO-05/keys").glob("*.pub"),
                *(f for directory in dirs for f in (directory / "suite/public").glob("*.pub")),
            ],
        ),
        "inventory": group(
            root,
            [
                *(root / "inventory").glob("*.spdx.json"),
                *(f for directory in dirs for f in (directory / "evidence").rglob("sbom.spdx.json")),
            ],
        ),
    }
    return {
        "schema": "gitfab.materials.v1",
        "scope": "internal_rehearsal",
        "revision": read(root / "release.json")["revision"],
        "interventions": read(root / "release.json").get("interventions", []),
        "method": "SHA-256 over concatenated relative UTF-8 path, NUL, sha256:<lowercase hex>, LF in sorted path-component order",
        "groups": groups,
        "inputs": inputs,
        "binaries": binaries,
        "batches": batches,
    }


def markdown(data):
    labels = {
        "PRD": "五份 PRD",
        "scripts": "验收入口、脚本和适配器",
        "fixtures": "测试夹具和对应 PRD",
        "schemas": "事件规则及样例",
        "keys": "公开验签材料",
        "inventory": "软件依赖清单",
    }
    lines = [
        "# 验收运行记录摘要",
        "",
        "内部演练。按六类材料组织。每个原始文件及各次执行的完整摘要见 [materials.json](materials.json)。",
        "",
        "交付源码版本为 "
        + data["revision"]
        + "。对每组相对路径按路径分量排序，依次拼接 UTF-8 文件路径、NUL 字节、带 sha256 前缀和冒号的小写摘要、LF 字节，再取 SHA-256。测试夹具逐项目按该项目目录计算，其他组以交付根目录计算。重复副本保留各自路径。",
        "",
        "| 对象 | 文件数 | 组合摘要 |",
        "|---|---:|---|",
    ]
    for key, group_data in data["groups"].items():
        lines.append(f"| {labels[key]} | {len(group_data['files'])} | {group_data['sha256']} |")
    lines.extend(["", "## 冻结输入", "", "| 项目 | PRD 文件 | 对应项目夹具 |", "|---|---|---|"])
    for code, value in data["inputs"].items():
        lines.append(
            f"| [{code}]({value['prd']}) | {value['prd_sha256']} | {value['fixtures_sha256']} |"
        )
    lines.extend(
        [
            "",
            "## 版本核对",
            "",
            "版本栏只核对本次调用的 .sh 入口、scripts/accept.py 和四个二进制文件的摘要。其他辅助脚本以交付时的清单为准。展示批次使用指定任务事后复查。回退命令保留执行当时的版本，记录中的差异可通过对应 JSON 查阅。",
        ]
    )
    if "repeat" in data["batches"]:
        lines.extend(
            [
                "",
                "独立重演在另一套本机房间、执行目录和密钥下由脚本重新建单，测试身份确认。两批共用输入，验收编号、任务和账本各自独立。",
            ]
        )
    if data["interventions"]:
        lines.extend(
            [
                "",
                "### 原始失败与人工处理",
                "",
                "独立重演保存了未发布的旧任务，见[原始失败索引](repeat/observations/rejected.json)。以下失败不计入成功命令。",
            ]
        )
        for item in data["interventions"]:
            lines.extend(
                [
                    "",
                    f"- {item['project']} 的任务 {item['run']} 首次执行和两次返工均被拒，随后转人工。有 {item['events']} 条事件，其中 {item['signed']} 条带签名。",
                ]
            )
            if item["missing_ledger_sample"]:
                lines.append(
                    "- 测试阶段缺少账本样例 valid.jsonl，导致编译失败。修复 scripts/job.py 和 scripts/scaffold.py 后，测试阶段先核对再复制已提交的六个冻结文件。使用新的房间任务重新执行，原任务没有被重置。"
                )
    for label, info in data["batches"].items():
        commands = info["commands"]
        count = sum(row["matches_this_distribution"] for row in commands.values())
        name = "展示批次" if label == "display" else "独立重演"
        lines.extend(
            [
                "",
                f"### {name}",
                "",
                "共 "
                + str(len(commands))
                + " 次不同命令记录，其中 "
                + str(count)
                + " 次使用随附版本。下表显示脚本摘要前 12 位。时间均取 UTC。",
                "",
                "| 开始时间 | 命令 | 项目 | 脚本 SHA | 版本 |",
                "|---|---|---|---|",
            ]
        )
        for row in commands.values():
            match = "一致" if row["matches_this_distribution"] else "历史版本"
            lines.append(
                f"| {row['started_at'][:19]} | [{row['command']}]({row['report']}) | {row['project'] or '整批'} | {row['driver_sha256'][7:19]} | {match} |"
            )
    return "\n".join(lines) + "\n"


def write_register(root):
    data = build(root)
    (root / "materials.json").write_text(
        json.dumps(data, ensure_ascii=False, indent=2, sort_keys=True) + "\n", encoding="utf8"
    )
    (root / "materials.md").write_text(markdown(data), encoding="utf8")
    return data


def verify_register(root):
    data = build(root)
    require(
        data == read(root / "materials.json")
        and markdown(data).encode() == (root / "materials.md").read_bytes(),
        "material register mismatch",
    )
    return data
