"""Exercise the actual DEMO-03 service and CLI, independently of the frozen samples."""

import argparse
import json
import re
import subprocess
import time
from http.client import HTTPConnection

LIMIT = 1024 * 1024
CLEAN = b"# Title\n"
EXACT = CLEAN.ljust(LIMIT, b"a")
BAD = "# 规格\n[空]( )\n".encode()
WARNING = b"# Title\n# Title\n"
MULTIPLE = "# 测试\n[甲]() [乙]( ) `[行内]()`\n".encode()
RESTRICTIONS = (
    "--rm",
    "--pull=never",
    "--read-only",
    "--pids-limit",
    "32",
    "--memory",
    "192m",
    "--cap-drop=ALL",
    "--security-opt=no-new-privileges",
)


def docker(*args, data=None, check=True):
    return subprocess.run(
        ["docker", *args], input=data, capture_output=True, timeout=35, check=check
    )


def query(port, path, data=None):
    connection = HTTPConnection("127.0.0.1", port, timeout=8)
    try:
        connection.request(
            "POST" if data is not None else "GET",
            path,
            body=data,
            headers={"Content-Type": "text/markdown; charset=utf-8"},
        )
        response = connection.getresponse()
        raw = response.read(65537)
        try:
            obj = json.loads(raw)
        except (ValueError, UnicodeError):
            obj = None
        return response.status, obj
    finally:
        connection.close()


def inspect_image(image, release, sha):
    if not re.fullmatch(r"sha256:[0-9a-f]{64}", image):
        raise ValueError("use a local image digest")
    observations = []
    failed = []

    def record(operation, expected, actual, valid=True):
        observations.append(
            {"case": operation, "expected": expected, "actual": actual, "content_matches": valid}
        )
        if actual != expected or not valid:
            failed.append(operation)

    cid = docker("run", "-d", *RESTRICTIONS, "-p", "127.0.0.1::8080", image).stdout.decode().strip()
    if not re.fullmatch(r"[a-f0-9]{64}", cid):
        raise ValueError("unexpected container ID")
    try:
        host, _, value = docker("port", cid, "8080/tcp").stdout.decode().strip().rpartition(":")
        if host != "127.0.0.1":
            raise RuntimeError("local probe port required")
        port = int(value)
        deadline = time.monotonic() + 25
        while True:
            try:
                status, obj = query(port, "/health")
                break
            except OSError:
                if time.monotonic() > deadline:
                    raise
                time.sleep(0.2)
        record("GET /health", 200, status, isinstance(obj, dict) and obj.get("status") == "ok")
        status, obj = query(port, "/version")
        record(
            "GET /version",
            200,
            status,
            isinstance(obj, dict) and obj.get("git_sha") == sha and obj.get("version") == release,
        )
        answers = {}
        for label, data, expected, rule in (
            ("valid", CLEAN, 200, None),
            ("empty link", BAD, 200, "MD002"),
            ("indented heading", b" # Title\n", 200, "MD001"),
            ("bare hash", b"#\n", 200, "MD001"),
            ("warning", WARNING, 200, "MD003"),
            ("1048576 bytes", EXACT, 200, None),
            ("1048577 bytes", EXACT + b"a", 413, None),
            ("invalid UTF-8", b"\xff", 400, None),
        ):
            status, obj = query(port, "/check", data)
            matches = True
            if expected == 200:
                answers[label] = obj
                records = obj.get("findings") if isinstance(obj, dict) else None
                matches = isinstance(records, list) and [
                    x.get("rule_id") if isinstance(x, dict) else None for x in records
                ] == ([rule] if rule else [])
            record("POST /check " + label, expected, status, matches)
        status, obj = query(port, "/check", MULTIPLE)
        findings = obj.get("findings") if isinstance(obj, dict) else None
        record(
            "POST /check multiple empty links on one line",
            200,
            status,
            isinstance(findings, list)
            and len(findings) == 2
            and all(
                isinstance(item, dict)
                and item.get("line") == 2
                and item.get("rule_id") == "MD002"
                and item.get("severity") == "error"
                for item in findings
            )
            and obj.get("summary") == {"error": 2, "warning": 0},
        )
    finally:
        docker("rm", "-f", cid, check=False)
    for label, data, expected in (
        ("valid", CLEAN, 0),
        ("empty link", BAD, 1),
        ("warning", WARNING, 0),
        ("1048576 bytes", EXACT, 0),
        ("1048577 bytes", EXACT + b"a", 2),
        ("invalid UTF-8", b"\xff", 2),
    ):
        proc = docker(
            "run",
            "-i",
            *RESTRICTIONS,
            "--network=none",
            "--entrypoint",
            "mdcheck",
            image,
            data=data,
            check=False,
        )
        matches = True
        if expected != 2:
            try:
                matches = answers[label] is not None and json.loads(proc.stdout) == answers[label]
            except (ValueError, UnicodeError):
                matches = False
        record("mdcheck stdin " + label, expected, proc.returncode, matches)
    return {
        "image": image,
        "sha": sha,
        "release": release,
        "ok": not failed,
        "observations": observations,
        "failed": failed,
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("image", "release", "sha"):
        parser.add_argument(key)
    args = parser.parse_args()
    report = inspect_image(args.image, args.release, args.sha)
    print(json.dumps(report))
    raise SystemExit(0 if report["ok"] else 1)
