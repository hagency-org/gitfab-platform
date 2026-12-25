"""Collect a direct DEMO-02 Chromium observation on Linux and verify it before review."""
import argparse
import os
import re
import secrets
import subprocess
import tempfile
from contextlib import ExitStack
from pathlib import Path

from mdcheck_probe import docker, query
from production import SHA, DIGEST, require
from runner_link import TASK, encode, private, strict
from setup import REPO, sha
import task_session


SCHEMA = "gitfab.task-browser.v1"
EXPECTED = {
    "engine": "Chromium",
    "filters": ["open", "done", "all"],
    "counts": [2, 1, 1],
    "draft": "preserved",
    "ime": "chromium-cdp",
    "replicas": 2,
    "after_delete": 404,
    "lengths": [400, 201, 400],
    "regression": "passed",
}


def probe():
    return REPO / "tests" / "task_browser.cjs"


def binding(task, revision, spec, commit, tests):
    """The report and image here come from the original execution, not the browser."""
    require(
        TASK.fullmatch(task)
        and type(revision) is int and 0 <= revision <= 2
        and DIGEST.fullmatch(spec) and SHA.fullmatch(commit)
        and tests["passed"] is True and tests["execution_mode"] == "live"
        and tests["platform"] == "linux/amd64"
        and tests["sha"] == commit and tests["spec_digest"] == spec
        and type(tests["round"]) is int and tests["round"] == revision
        and DIGEST.fullmatch(tests["tested_image"])
        and DIGEST.fullmatch(tests["linux_report_digest"]),
        "browser execution mismatch",
    )
    return {
        "schema": SCHEMA, "project": "DEMO-02", "task": task, "round": revision,
        "spec_digest": spec, "sha": commit, "image": tests["tested_image"],
        "report": tests["linux_report_digest"], "probe": sha(probe().read_bytes()),
    }


def check_result(result):
    version = result.get("version")
    require(
        isinstance(version, str)
        and re.fullmatch(r"[0-9]+(?:[.][0-9]+){3}", version)
        and encode(result) == encode(dict(EXPECTED, version=version)),
        "invalid browser observation",
    )


def verify(binary, folder, keys):
    require(not keys.is_symlink() and not folder.is_symlink(), "invalid browser paths")
    private(keys / "workshop.pub")
    require(
        {p.name for p in folder.iterdir()} == {"manifest.json", "receipt.json", "page.png"},
        "unexpected browser evidence",
    )
    for name, maximum in (("manifest.json", 16384), ("receipt.json", 8192), ("page.png", 4000000)):
        require(0 < private(folder / name).stat().st_size <= maximum, "invalid evidence size")
    check = subprocess.run(
        [binary, "check-manifest", folder, "--keys", keys],
        capture_output=True, timeout=15, check=False,
    )
    require(check.returncode == 0 and strict(check.stdout)["ok"] is True, "invalid browser signature")


def review(home, binary, run, tests):
    """Opt in by pinning the browser public key. A missing or changed record then stops review."""
    if run["project"]["id"] != "DEMO-02":
        return {}
    keys = home / "browser-trust"
    base = home / "browser"
    if not (keys.exists() or base.exists() or keys.is_symlink() or base.is_symlink()):
        return {}
    expected = binding(run["id"], run["round"], run["spec"]["digest"], run["build"]["sha"], tests)
    folder = base / (run["id"] + "-" + str(run["round"]))
    require(not base.is_symlink(), "invalid browser evidence path")
    verify(binary, folder, keys)
    raw = private(folder / "receipt.json").read_bytes()
    receipt = strict(raw)
    check_result(receipt["result"])
    require(
        encode(receipt) == encode(dict(expected, result=receipt["result"])),
        "wrong browser receipt",
    )
    return {"browser": {
        "receipt": sha(raw), "sha": expected["sha"], "image": expected["image"],
        "report": expected["report"], "result": receipt["result"],
    }}


def get_json(port, path):
    status, obj = query(port, path)
    require(status == 200, "wrong candidate HTTP status")
    return obj


def observe(record, screenshot):
    version = {
        "version": f"v1.{int(record['task'][3:11], 16)}.{record['round']}",
        "git_sha": record["sha"],
    }
    with ExitStack() as stack:
        ports = []
        for _ in range(2):
            label = task_session.LABEL + "=" + secrets.token_hex(32)
            cid = task_session.start(docker, record["image"], label)
            stack.callback(task_session.close, docker, cid)
            ports.append(str(task_session.connect(docker, get_json, cid, version, True)))
        env = {k: os.environ[k] for k in ("HOME", "PATH", "LANG", "TMPDIR") if k in os.environ}
        p = subprocess.run(
            ["node", probe(), *ports, screenshot], timeout=90, env=env,
            check=True, stdout=subprocess.PIPE, stdin=subprocess.DEVNULL,
        )
        result = strict(p.stdout)
        check_result(result)
        return result


def measure(home, task, commit, binary):
    require(TASK.fullmatch(task) and SHA.fullmatch(commit), "invalid candidate")
    candidate = home / "candidates" / task
    state = strict(private(candidate / "state.json").read_bytes())
    raw = private(candidate / (commit + ".json")).read_bytes()
    tests = strict(raw)
    require(
        state["project"] == "DEMO-02" and state["id"] == task and state["passed"] is True
        and state["sha"] == commit and state["report"] == sha(raw)
        and state["tested_image"] == tests["tested_image"],
        "wrong tested candidate",
    )
    tests["linux_report_digest"] = sha(raw)
    record = binding(task, state["round"], state["spec"], commit, tests)
    keys = home / "checks" / "browser-keys"
    signing = private(keys / "workshop.key")
    out = home / "checks" / "browser"
    out.mkdir(mode=0o700, exist_ok=True)
    dest = out / (task + "-" + str(state["round"]))
    require(not dest.exists(), "browser observation already sealed")
    with tempfile.TemporaryDirectory(dir=out) as path:
        folder = Path(path)
        result = observe(record, folder / "page.png")
        (folder / "receipt.json").write_bytes(encode(dict(record, result=result)))
        subprocess.run(
            [binary, "manifest", folder, "--workshop-key", signing],
            timeout=15, stdout=subprocess.DEVNULL, check=True,
        )
        verify(binary, folder, keys)
        folder.rename(dest)
    print(dest.name, sha((dest / "receipt.json").read_bytes()))


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--home", type=Path, required=True)
    parser.add_argument("--task", required=True)
    parser.add_argument("--sha", required=True)
    parser.add_argument("--bin-dir", type=Path, required=True)
    args = parser.parse_args()
    measure(args.home.resolve(), args.task, args.sha, args.bin_dir.resolve() / "gitfab")
