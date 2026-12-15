#!/usr/bin/env python3
"""Offline verifier for an extracted distribution. Does not contact Matrix, Git or Docker."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import subprocess
import sys

HERE = Path(__file__).resolve().parents[2]


def require(ok, what):
    if not ok:
        raise RuntimeError(what)


def digest(path):
    h = hashlib.sha256()
    with path.open("rb") as handle:
        for data in iter(lambda: handle.read(1024 * 256), b""):
            h.update(data)
    return h.hexdigest()


def check_files(root):
    listed = set()
    for line in (root / "seal" / "SHA256SUMS").read_text(encoding="utf8").splitlines():
        known, path = line.split("  ", 1)
        entry = root / path
        require(
            re.fullmatch("[a-f0-9]{64}", known)
            and path
            and "\\" not in path
            and not Path(path).is_absolute()
            and ".." not in Path(path).parts
            and entry.is_file()
            and entry.resolve().is_relative_to(root)
            and path not in listed,
            "校验清单路径无效或缺少文件",
        )
        require(known == digest(entry), "文件摘要不符 " + path)
        listed.add(path)
    observed = set()
    for file in root.rglob("*"):
        path = file.relative_to(root).as_posix()
        require(not file.is_symlink(), "交付包中包含符号链接")
        if (
            file.is_dir()
            or file.name == ".DS_Store"
            or path in {"seal/manifest.json", "seal/SHA256SUMS"}
        ):
            continue
        require(file.is_file(), "交付包中包含非常规文件")
        observed.add(path)
    require(
        observed == listed and len(listed) > 100,
        "存在未列入清单的文件或缺少必要文件，请在干净的解压目录中复验",
    )
    return len(listed)


def run(*command):
    p = subprocess.run(
        command,
        env=dict(os.environ, PYTHONDONTWRITEBYTECODE="1"),
        cwd=HERE,
        capture_output=True,
        timeout=900,
    )
    require(p.returncode == 0, "校验未通过 " + Path(command[0]).name + " / " + Path(command[1]).name)
    return json.loads(p.stdout)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--keys", type=Path, help="independently received workshop.pub and runner.pub")
    parser.add_argument(
        "--bin-dir", type=Path, help="path to independently built GitFab verification tools"
    )
    parser.add_argument("--repeat-keys", type=Path, help="independent public keys for the repeat run")
    a = parser.parse_args()
    require(sys.version_info >= (3, 9), "需要 Python 3.9 或更新版本")
    count = check_files(HERE)
    print(f"01  已核对 {count} 份文件的 SHA-256", flush=True)
    arch = {("Darwin", "arm64"): "macos-arm64", ("Linux", "x86_64"): "linux-amd64"}.get(
        (platform.system(), platform.machine())
    )
    require(arch or a.bin_dir, "本平台请先独立构建验证工具并用 --bin-dir 指定")
    bins = a.bin_dir.resolve() if a.bin_dir else HERE / "bin" / arch
    keys = (a.keys or HERE / "trusted-keys").resolve()
    for key in ("workshop.pub", "runner.pub"):
        require(digest(keys / key) == digest(HERE / "trusted-keys" / key), "外部受信公钥与此批次不同")
    for name in ("seal", "observations"):
        result = run(bins / "gitfab", "check-manifest", HERE / name, "--keys", keys)
        require(result.get("ok"), "未能核对签名清单")
    print("02  签名清单和观察记录一致", flush=True)
    args = ["--keys", keys, "--bin-dir", bins]
    checks = []
    for program, name in [("verify_suite", "suite"), ("evidence", "evidence")]:
        result = run(
            sys.executable,
            "-B",
            HERE / "source" / "scripts" / (program + ".py"),
            "--offline",
            HERE / name,
            *args,
        )
        require(result["ok"], "验签失败 " + name)
        checks.append(result)
        print(
            "03  已复算事件、账本和回退"
            if name == "suite"
            else "04  已验证五个项目的签名包、看板索引、独立读回与 SBOM",
            flush=True,
        )
    sys.path.insert(0, str(HERE / "source" / "scripts"))
    from history import verify_history
    from materials import verify_register
    from rejections import verify_rejections

    revisions = verify_history(
        json.loads((HERE / "observations" / "journal.json").read_bytes()), HERE / "evidence"
    )
    print(f"05  事件与上下文已匹配 {revisions} 次 Git 记录，逐次追加验证通过", flush=True)
    suite, evidence = checks
    require(
        suite["mode"] == "rehearsal"
        and suite["projects"] == evidence["projects"] == 5
        and suite["archives"] == evidence["signed_tasks"] == 10
        and suite["rollbacks"] == 5,
        "批次结构异常",
    )
    detailed = json.loads((HERE / "suite" / "summary.json").read_bytes())
    index = json.loads((HERE / "evidence" / "index.json").read_bytes())
    for i, row in enumerate(index):
        require(
            row["run"] == detailed["runs"][i]["run"]
            and row["rollback_run"] == detailed["runs"][i + 5]["run"]
            and row["commit"] == detailed["runs"][i]["sha"]
            and row["mode"] == suite["mode"],
            "两个证据目录的任务不一致",
        )
    record = json.loads((HERE / "release.json").read_bytes())
    require(
        record["evidence"] == suite and bool(record.get("repeat")) == (HERE / "repeat").exists(),
        "运行摘要与文件不匹配",
    )
    secondary = None
    if record.get("repeat"):
        folder = HERE / "repeat"
        repeat_keys = (a.repeat_keys or folder / "suite/public").resolve()
        secondary = {}
        for program, name in (("verify_suite", "suite"), ("evidence", "evidence")):
            result = run(
                sys.executable,
                "-B",
                HERE / "source/scripts" / (program + ".py"),
                "--offline",
                folder / name,
                "--keys",
                repeat_keys,
                "--bin-dir",
                bins,
            )
            require(result["ok"], "独立重演未通过复验")
            secondary[name] = result
        require(
            secondary["suite"] == record["repeat"] and secondary["evidence"]["signed_tasks"] == 10,
            "独立重演统计不符",
        )
        require(
            run(bins / "gitfab", "check-manifest", folder / "observations", "--keys", repeat_keys)["ok"],
            "重演观察记录的签名错误",
        )
        secondary["journal_revisions"] = verify_history(
            json.loads((folder / "observations/journal.json").read_bytes()), folder / "evidence"
        )
        repeat_index = json.loads((folder / "evidence/index.json").read_bytes())
        successful = {row[key] for row in index + repeat_index for key in ("run", "rollback_run")}
        stopped = verify_rejections(
            folder / "observations",
            successful,
            lambda file: run(bins / "gitfab", "verify", "--keys", repeat_keys, file),
        )
        require(stopped == record["interventions"], "异常任务的摘要不一致")
        secondary["interventions"] = stopped
        print("06  独立重演已核验五项交付、五次回退、两套公钥与 Git 追加记录", flush=True)
        if stopped:
            print(f"    另验 {len(stopped)} 次人工介入。两次返工后停止，未进入发布或部署", flush=True)
    else:
        require(a.repeat_keys is None and not record["interventions"], "本批不含独立重演")
    data = verify_register(HERE)
    counts = {name: len(entry["commands"]) for name, entry in data["batches"].items()}
    print(("07" if secondary else "06") + "  已复算六组材料摘要，逐次核对实际脚本和程序版本", flush=True)
    print(
        json.dumps(
            dict(
                ok=True,
                commands=counts,
                repeat=secondary,
                files=count,
                journal_revisions=revisions,
                platform=arch or "custom",
                suite=suite,
                evidence=evidence,
            ),
            ensure_ascii=False,
        )
    )
    print("本次验证仅覆盖隔离演练记录。外部发布、真实审批与双方签收仍需现场核对。")


if __name__ == "__main__":
    try:
        main()
    except (
        ValueError,
        KeyError,
        OSError,
        RuntimeError,
        TypeError,
        IndexError,
        subprocess.SubprocessError,
    ) as e:
        sys.exit("校验中止。" + (str(e) if isinstance(e, RuntimeError) else type(e).__name__))
