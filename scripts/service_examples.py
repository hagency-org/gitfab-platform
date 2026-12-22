"""Fixed rehearsal examples. Only JSON data goes to HTTP requests, never to a shell."""

import hashlib
import http.client
import json
import re
import sys
import tempfile
import time
from pathlib import Path

# The workshop invokes this file with isolated Python, using only the installed scripts.
sys.path.insert(0, str(Path(__file__).resolve().parent))
from mdcheck_probe import RESTRICTIONS, docker
from setup import REPO, fixture_digest


def need(v, text):
    if not v:
        raise ValueError(text)


def read(path):
    return json.loads(path.read_bytes())


def req(port, path, method="GET", body=None, code=200, mime="application/json"):
    c = http.client.HTTPConnection("127.0.0.1", port, timeout=7)
    try:
        c.request(method, path, body=body, headers={"Content-Type": mime})
        r = c.getresponse()
        b = r.read(1024 * 1024 + 1)
        need(
            r.status == code and len(b) <= 1024 * 1024,
            "请求 " + path + " 返回 " + str(r.status),
        )
        return json.loads(b) if b else None
    finally:
        c.close()


def check02(img, version, title):
    # Scope every write to a new throwaway process created from the current deployment.
    cid = (
        docker("run", "-d", *RESTRICTIONS, "-p", "127.0.0.1::8080", img)
        .stdout.decode()
        .strip()
    )
    need(re.fullmatch("[a-f0-9]{64}", cid), "未取得临时容器编号")
    try:
        binding = docker("port", cid, "8080/tcp").stdout.decode().strip()
        need(re.fullmatch("127[.]0[.]0[.]1:[0-9]+", binding), "临时容器未限制在本机")
        port = int(binding.split(":")[1])
        for _ in range(45):
            try:
                need(
                    req(port, "/version") == version and req(port, "/tasks") == [],
                    "临时实例版本或状态不一致",
                )
                break
            except OSError:
                time.sleep(0.15)
        else:
            raise ValueError("临时容器未就绪")
        need(title and len(title) <= 200, "标题长度不正确")
        a = req(
            port,
            "/tasks",
            "POST",
            json.dumps({"title": title}, ensure_ascii=False).encode(),
            201,
        )
        need(
            a["title"] == title and a["completed"] is False and a["id"] == 1,
            "新建返回不符",
        )
        path = "/tasks/1"
        need(req(port, "/tasks") == [a] and req(port, path) == a, "读取不符")
        b = req(port, path + "/complete", "POST", b"")
        c = req(port, path + "/complete", "POST", b"")
        need(b == c == dict(a, completed=True), "重复完成不一致")
        need(req(port, path, "DELETE", None, 204) is None, "删除响应不符")
        missing = req(port, path, code=404)
        need(req(port, "/tasks") == [], "临时任务未清空")
        return {
            "created": a,
            "completed": b,
            "repeated": c,
            "deleted": 204,
            "after_delete": 404,
            "missing": missing,
        }
    finally:
        docker("rm", "-f", cid, check=False)
        need(
            docker("container", "inspect", cid, check=False).returncode != 0,
            "临时容器未清理",
        )


def check03(port, folder, text):
    if text is not None:
        data = text.encode()
        need(len(data) <= 8192, "Markdown 内容过长")
        return {
            "input": text,
            "response": req(
                port, "/check", "POST", data, 200, "text/markdown; charset=utf-8"
            ),
        }
    result = {}
    for name in ["clean", "combined"]:
        d = folder / "samples"
        src = (d / (name + ".md")).read_bytes()
        actual = req(port, "/check", "POST", src, 200, "text/markdown; charset=utf-8")
        expected = read(d / (name + ".expected.json"))
        rows = [
            {k: x[k] for k in ("line", "rule_id", "severity")}
            for x in actual["findings"]
        ]
        need(
            rows == expected["findings"] and expected["summary"] == actual["summary"],
            "样例诊断不符",
        )
        result[name] = {"input": src.decode(), "response": actual}
    return result


def cli(img, folder, exe, *args, code=0):
    need(
        folder.resolve().parent == (REPO / "acceptance/fixtures").resolve()
        and folder.name in ("DEMO-04", "DEMO-05"),
        "夹具目录不匹配",
    )
    # A rootless image cannot read a checkout extracted with umask 077. Share only
    # the selected input and the sample's public keys, inside a private parent.
    name = Path(args[-1]).name
    need(
        name
        in {
            "input.json",
            "valid.jsonl",
            "duplicate.jsonl",
            "conflict.jsonl",
            "tampered.jsonl",
            "float.jsonl",
        },
        "未知样例",
    )
    with tempfile.TemporaryDirectory(prefix="gitfab-example-") as directory:
        samples = Path(directory) / "samples"
        samples.mkdir()
        samples.chmod(0o755)
        sources = [folder / name]
        if exe == "ledger":
            (samples / "keys").mkdir()
            (samples / "keys").chmod(0o755)
            sources.extend((folder / "keys").glob("*.pub"))
        for source in sources:
            target = samples / source.relative_to(folder)
            target.write_bytes(source.read_bytes())
            target.chmod(0o644)
        p = docker(
            "run",
            *RESTRICTIONS,
            "--network=none",
            "--mount",
            f"type=bind,source={samples.resolve()},target=/samples,readonly",
            "--entrypoint",
            "/usr/local/bin/" + exe,
            img,
            *args,
            check=False,
        )
    need(p.returncode == code, exe + " 退出码 " + str(p.returncode) + " 与预期不符")
    return p.stdout


def check04(img, folder):
    opts = ["--version", "v1.0.0", "--date", "2026-11-12"]
    out = cli(img, folder, "relnotes", *opts, "/samples/input.json")
    dg = cli(img, folder, "relnotes", *opts, "--digest", "/samples/input.json")
    need(
        out == (folder / "expected.md").read_bytes()
        and dg == (folder / "expected.digest").read_bytes()
        and dg.decode().strip() == "sha256:" + hashlib.sha256(out).hexdigest(),
        "输出正文或摘要不一致",
    )
    inp = read(folder / "input.json")
    return {
        "raw": len(inp),
        "unique": len({x["id"] for x in inp}),
        "body": out.decode(),
        "digest": dg.decode().strip(),
    }


def check05(img, folder, selected=None):
    rows = {}
    cases = read(folder / "failures.expected.json")
    for case in ["valid", "duplicate", "conflict", "tampered", "float"]:
        if selected is not None and case != selected:
            continue
        name = case + ".jsonl"
        bad = cases.get(name)
        code = bad["exit_code"] if bad else 0
        r = json.loads(
            cli(
                img,
                folder,
                "ledger",
                "--keys",
                "/samples/keys",
                "/samples/" + name,
                code=code,
            )
        )
        if bad:
            need(
                r["ok"] is False and all(r[k] == v for k, v in bad.items() if k != "exit_code"),
                "异常账本未按预期拒绝",
            )
        else:
            need(r == read(folder / (case + ".expected.json")), "账本与期望汇总不符")
        rows[case] = r
    need(rows, "未知账本样例")
    return rows


def example(task):
    project = task["project"]
    need(project in {"DEMO-01", "DEMO-02", "DEMO-03", "DEMO-04", "DEMO-05"}, "项目未配置")
    folder = REPO / "acceptance" / "fixtures" / project
    need(
        folder.is_dir()
        and not folder.is_symlink()
        and not any(p.is_symlink() for p in folder.rglob("*"))
        and fixture_digest(folder) == task["tests"],
        "样例文件发生变化",
    )
    port = task["port"]
    img = task["image"]
    text = task.get("text")
    need(
        isinstance(port, int)
        and 1024 <= port <= 65535
        and re.fullmatch("sha256:[0-9a-f]{64}", img),
        "实例或端口错误",
    )
    need(
        text is None or (project in ("DEMO-02", "DEMO-03") and isinstance(text, str)),
        "输入与演示类型不符",
    )
    chosen = task.get("sample")
    action = task.get("task")
    if chosen is not None:
        need(text is None and action is None, "样例请求不能混入编辑内容")
        if project == "DEMO-03" and chosen == "inputs":
            return {
                name: (folder / "samples" / (name + ".md")).read_bytes().decode()
                for name in ("clean", "combined")
            }
        if project == "DEMO-04" and chosen == "inputs":
            return {
                "entries": read(folder / "input.json"),
                "expected": (folder / "expected.digest").read_text().strip(),
            }
        need(project == "DEMO-05" and isinstance(chosen, str), "未知样例")
    if action is not None:
        need(project == "DEMO-02", "仅允许清单项目操作临时副本")
        from task_session import run_session

        return run_session(task, docker, req)
    if project == "DEMO-01":
        health = req(port, "/health")
        version = req(port, "/version")
        need(
            health.get("status") == "ok"
            and version == {"git_sha": task["sha"], "version": task["tag"]},
            "版本信息不符",
        )
        missing = req(port, "/not-defined", code=404)
        wrong = req(port, "/version", "POST", b"", code=405)
        need(
            missing["error"] == "not_found" and wrong["error"] == "method_not_allowed",
            "错误路径处理不符",
        )
        return {
            "health": health,
            "version": version,
            "missing": missing,
            "wrong_method": wrong,
        }
    if project == "DEMO-02":
        return check02(
            img,
            {"git_sha": task["sha"], "version": task["tag"]},
            text.strip() if text is not None else "核对发布版本与回退记录",
        )
    if project == "DEMO-03":
        return check03(port, folder, text)
    if project == "DEMO-04":
        return check04(img, folder)
    return check05(img, folder, chosen)


if __name__ == "__main__":
    print(json.dumps(example(json.load(sys.stdin)), ensure_ascii=False))
