"""Hagency-only work. No provider selection, external tools, or credentials from a project."""

import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

import increment
from order_checks import OrderError, verify
from setup import REPO, sha

sys.path.insert(0, str(REPO / "adapters"))
import model  # Shared result validators only.


def review_report(report):
    """Carry condition results and bindings without a second copy of long prose or a build log."""

    def summary(group):
        return {
            key: group[key]
            for key in ("id", "passed", "state", "reviewed")
            if key in group
        } | {
            "items": [
                {k: item[k] for k in ("key", "test", "verdict", "source") if k in item}
                for item in group["items"]
            ]
        }

    data = {k: v for k, v in report.items() if k not in {"cargo", "diagnostics"}}
    if "project_ci" in data:
        ci = dict(data["project_ci"])
        ci["reports"] = {key: summary(group) for key, group in ci["reports"].items()}
        data["project_ci"] = ci
        if "agent_spec" in data:
            gate = dict(data["agent_spec"])
            gate["report"] = summary(gate["report"])
            data["agent_spec"] = gate
    return data


def compact(context):
    """Omit dependency inventories, not the evidence the reviewer needs to bind the result."""
    payload = dict(context)
    for name in ("tests", "previous_tests"):
        if payload.get(name):
            payload[name] = review_report(payload[name])
    return payload


def rpc(home, binary, run, cfg, instructions, context):
    payload = json.dumps(
        {"instructions": instructions, "context": compact(context)},
        ensure_ascii=False,
        sort_keys=True,
        separators=(",", ":"),
    )
    if len(payload.encode()) > 46_000:
        raise OrderError("room_size")
    model.plain(payload, 46_000)
    if run["project"].get("production") and os.environ.get("GITFAB_OFFICE_TRANSPORT"):
        import courier

        answer = courier.room_agent(json.loads(payload))
        return answer["result"], answer["agent"]
    # The Rust bridge holds the same application lock on OAuth rotation as the listener.
    # Never forward model/forge credentials, even to an inherited project subprocess.
    env = {
        k: v
        for k, v in os.environ.items()
        if k in {"PATH", "HOME", "LANG", "TMPDIR", "GITFAB_LIVE_WRITE", "SSL_CERT_FILE"}
    }
    proc = subprocess.run(
        [
            binary / "gitfab-platform",
            "--home",
            home,
            "room-agent",
            run["id"],
            str(run["version"]),
        ],
        input=payload.encode(),
        check=False,
        capture_output=True,
        cwd=REPO,
        env=env,
        timeout=cfg["timeout_secs"],
    )
    if proc.returncode:
        error = proc.stderr.decode(errors="replace")
        for phrase, code in (
            ("审批回读", "room_approval"),
            ("超时", "room_timeout"),
            ("上限", "room_size"),
            ("暂停", "room_paused"),
            ("仅邀请", "room_private"),
            ("回复", "room_reply"),
            ("派工回读", "room_readback"),
            ("Agent", "room_member"),
        ):
            if phrase in error:
                raise OrderError(code)
        raise OrderError("room_unavailable")
    response = json.loads(proc.stdout)
    return response["result"], response["agent"]


def responder(home, binary, run, cfg):
    def ask(role, data):
        if role == "reviewer":
            instruction = model.REVIEW
            if run["project"].get("production"):
                instruction += increment.REVIEW
                if "browser" in data:
                    instruction += (
                        "\nbrowser 为独立 Chromium 在两份隔离实例上直连该镜像的复测结果。"
                        "核对 SHA、镜像与 Linux 报告摘要，结合 diff 判断草稿、筛选、计数与隔离。"
                        "不代表真人操作、共用实例的多租户隔离或已发布。"
                    )
            if run["order"]["ui"]:
                instruction += (
                    "\n本次是 GitFab 界面代码提案的独立审查。按 Spec、diff 和自动检查判断是否可交人工复核。"
                    "不得将语法检查当成已经运行的端到端测试，不替人勾选浏览器验收项。"
                )
        elif run["order"]["ui"]:
            instruction = ui_instructions(run["project"]["id"])
        elif run["project"].get("production"):
            instruction = increment.IMPLEMENT
        else:
            instruction = model.IMPLEMENT
            if run["project"]["id"] == "DEMO-03":
                instruction += "\n" + model.MARKDOWN_TESTS
        scoped_files = None
        if hold := run.get("browser_hold"):
            # A signed post-review observation is distinct from the recorded reviewer verdict.
            if run["project"]["id"] != "DEMO-05" or not 1 <= run["round"] <= 2:
                raise OrderError("room_reply")
            data = {**data, "browser_regression": {
                key: hold[key] for key in ("sha", "image", "probe", "samples")
            }}
            if role == "implementer" and not data.get("integration"):
                # The full ledger engine plus the existing UI exceeds the Matrix envelope.
                # Narrow only this repair. The reviewer still gets the complete PR diff.
                scoped_files = {"src/index.html", "src/app.js", "src/app.css", "src/increment.rs"}
                data["current"] = {k: v for k, v in data["current"].items() if k in scoped_files}
                instruction += "\n本轮仅可编辑 current 内的页面和增量测试文件。账本核心 src/main.rs 保持只读。"
            instruction += (
                "\nbrowser_regression 是发布前在旧候选镜像发现的真实回归，保留原审查历史。"
                "按原 Spec 核对「再次导入」。核验成功后点击时两个文件选择都必须清空，"
                "旧结果、下载和错误都要清除，脚本不得报错。检查表单元素 id 或 name 是否遮蔽了原生方法。"
                "只修复此缺陷并补充针对性回归检查，保留现有功能、页面行为和原有测试。"
                "工坊将在新一轮独立审查通过后重跑同一浏览器用例。"
            )
        try:
            result, agent = rpc(home, binary, run, cfg, instruction, data)
            if scoped_files is not None and any(
                not isinstance(edit, dict) or edit.get("path") not in scoped_files for edit in result["edits"]
            ):
                raise OrderError("edit_protected")
            if (
                agent["role"] != role
                or agent["room"]["mxid"] != run["order"]["agents"][role]
                or agent["room"]["room"] != (
                    run["order"].get("review_room", run["input"]["room"])
                    if role == "reviewer" else run["input"]["room"]
                )
            ):
                raise OrderError("room_reply")
            return result, agent
        except OrderError:
            raise
        except (ValueError, KeyError, TypeError) as error:
            raise OrderError("room_reply") from error

    return ask


def service_adapter(home, binary, run, cfg, role, context):
    ask = responder(home, binary, run, cfg)
    try:
        if role == "implementer":
            if run["project"].get("production"):
                return increment.implement(context, ask)
            return model.implement(context, responder=ask)
        if role == "reviewer":
            return model.review(context, responder=ask)
        raise OrderError("room_reply")
    except OrderError:
        raise
    except (ValueError, TypeError, KeyError) as error:
        raise OrderError("room_reply") from error


def ui_paths(project):
    slug = project.lower().replace("-", "_")
    return (
        f"ui/apps/{slug}.js",
        f"tests/{slug}.cjs",
        f"src/apps/{slug}.rs",
        f"docs/{slug}.md",
    )


def ui_instructions(project):
    js, test, rust, doc = ui_paths(project)
    return (
        'Return JSON {"files":{"path":"complete UTF-8 source", ...}}. '
        f"Supply {js} as an ES module exporting async function mount(root, runtime) for the existing "
        "Rust + Topcoat workbench. Use DOM textContent for untrusted content. runtime provides "
        "run (string), inspect() and sample(kind, text), all restricted to this deployment. "
        f"Supply {test} as CommonJS Playwright browser checks exporting async function check(page). "
        f"Optional additions: {rust} (Rust integration module) and {doc} (integration notes). "
        "Do not modify existing files or add dependencies. Propose new files only. "
        "If an API or host change is needed, include the independent integration code and state the dependency. "
        "Do not claim that you executed anything. No publishing. Never read credentials or use tools."
    )


def validate_files(project, files):
    required_js, tests, rust, notes = ui_paths(project)
    if (
        not isinstance(files, dict)
        or not {required_js, tests} <= files.keys()
        or not files.keys() <= {required_js, tests, rust, notes}
    ):
        raise OrderError("ui_scope")
    for text in files.values():
        model.plain(text, 36_000)
    if (
        sum(len(text.encode()) for text in files.values()) > 40_000
        or "export async function mount" not in files[required_js]
        or "page." not in files[tests]
        or "module.exports" not in files[tests]
    ):
        raise OrderError("ui_scope")


def syntax(files, folder):
    env = {"PATH": os.environ["PATH"], "HOME": os.environ["HOME"]}
    results = {}
    for name, text in files.items():
        if name.endswith(".md"):
            continue
        if name.endswith(".rs"):
            command = [
                "rustfmt",
                "--emit",
                "stdout",
                "--edition",
                "2024",
                "--config",
                "skip_children=true",
            ]
        else:
            kind = "module" if name.endswith(".js") else "commonjs"
            command = ["node", "--check", f"--input-type={kind}"]
        if not shutil.which(command[0]):
            raise OrderError("ui_tools")
        # Syntax only. Do not load modules, evaluate JS or install a proposed build script.
        result = subprocess.run(
            command,
            input=text.encode(),
            cwd=folder,
            env=env,
            capture_output=True,
            check=False,
            timeout=15,
        )
        results[name] = {"digest": sha(text.encode()), "exit": result.returncode}
    return results


def patch(files, run):
    # Create a real, reproducible snapshot in a throwaway, empty repository. No remotes,
    # checkout of user code or external diff drivers. The resulting diff is an artifact.
    with tempfile.TemporaryDirectory(prefix="gitfab-proposal-") as tmp:
        folder = Path(tmp)
        env = {
            "PATH": os.environ["PATH"],
            "HOME": tmp,
            "GIT_CONFIG_NOSYSTEM": "1",
            "GIT_CONFIG_GLOBAL": os.devnull,
            "GIT_TERMINAL_PROMPT": "0",
            "GIT_AUTHOR_DATE": f"@{run['started_ms'] // 1000} +0000",
            "GIT_COMMITTER_DATE": f"@{run['started_ms'] // 1000} +0000",
        }

        def git(*args):
            return subprocess.run(
                [
                    "git",
                    "-c",
                    "core.hooksPath=/dev/null",
                    "-c",
                    "user.name=GitFab",
                    "-c",
                    "user.email=proposal@localhost",
                    *args,
                ],
                capture_output=True,
                env=env,
                cwd=folder,
                check=True,
                timeout=15,
            ).stdout

        inspected = syntax(files, folder)
        git("init", "--quiet", "--object-format=sha1", "--template=", "-b", "proposal")
        for name, text in sorted(files.items()):
            path = folder / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(text.encode())
        git("add", "--", *sorted(files))
        git(
            "commit",
            "--quiet",
            "-m",
            f"UI proposal {run['id']} {run['spec']['digest']} round {run['round']}",
        )
        commit = git("rev-parse", "HEAD").decode().strip()
        diff = git(
            "show",
            "--format=",
            "--no-ext-diff",
            "--no-renames",
            "--no-textconv",
            "HEAD",
        )
        return commit, diff, inspected


def ui_job(home, binary, run, cfg, out, write, link):
    project = run["project"]
    spec = run["spec"]
    index = run["round"]
    ask = responder(home, binary, run, cfg)
    diff_name = f"changes-{index}.diff"
    report_name = f"tests-{index}.json"
    files_name = f"proposal-{index}.json"
    if run["stage"] == "executing":
        context = {
            "spec": spec,
            "project": project,
            "round": index,
            "review": run["review"],
        }
        if run["build"]:
            prior = (out / f"changes-{index - 1}.diff").read_bytes()
            old = (out / f"tests-{index - 1}.json").read_bytes()
            if (
                sha(old) != run["build"]["report_digest"]
                or sha(prior) != json.loads(old)["diff_digest"]
            ):
                raise OrderError("ui_drift")
            context["previous_diff"] = prior.decode()
        answer, agent = ask("implementer", context)
        if set(answer) != {"files"}:
            raise OrderError("ui_scope")
        files = answer["files"]
        validate_files(project["id"], files)
        commit, diff, inspected = patch(files, run)
        report = {
            "kind": "ui_proposal",
            "sha": commit,
            "spec_digest": spec["digest"],
            "cases_digest": project["tests_digest"],
            "round": index,
            "agent": agent,
            "files": {key: sha(value.encode()) for key, value in files.items()},
            "syntax": inspected,
            "browser": "pending",
            "diff_digest": write(out / diff_name, diff),
            "proposal_digest": write(out / files_name, files),
        }
        report["agent_spec"] = verify(run, report, commit, out)
        report["passed"] = report["agent_spec"]["automatic_passed"]
        return {
            "sha": commit,
            "agent": agent,
            "tests_passed": report["passed"],
            "report_digest": write(out / report_name, report),
            "report": link(report_name),
            "branch": f"proposal/{run['id']}",
            "pr": link(files_name),
            "commit_url": link(diff_name),
            "checks": "none",
            "platform_review": "none",
        }
    if run["stage"] != "reviewing":
        raise OrderError("ui_scope")
    build = run["build"]
    raw = (out / report_name).read_bytes()
    diff = (out / diff_name).read_bytes()
    report = json.loads(raw)
    if (
        sha(raw) != build["report_digest"]
        or report["sha"] != build["sha"]
        or report["spec_digest"] != spec["digest"]
        or sha(diff) != report["diff_digest"]
        or sha((out / files_name).read_bytes()) != report["proposal_digest"]
        or report["agent"] != build["agent"]
    ):
        raise OrderError("ui_drift")
    binding = {
        "sha": build["sha"],
        "spec_digest": spec["digest"],
        "report_digest": build["report_digest"],
        "checks": "none",
        "platform_review": "none",
    }
    if report["passed"] and report["agent_spec"]["automatic_passed"]:
        verdict = service_adapter(
            home,
            binary,
            run,
            cfg,
            "reviewer",
            {"spec": spec, "diff": diff.decode(), "tests": report, "binding": binding},
        )
    else:
        verdict = dict(
            binding, verdict="reject", reason="文件或语法检查未通过，请按报告修复。"
        )
    write(out / f"review-{index}.json", verdict)
    return verdict
