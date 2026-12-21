"""Run a bounded group of the frozen GitFab cases against a Cargo-built binary."""

import json
import os
from pathlib import Path
import subprocess
import sys
import time

# Called with python3 -I. Only import the adjacent, pinned test library.
sys.path.insert(0, str(Path(__file__).resolve().parent))
import blackbox

FIXTURES = Path("fixtures").resolve()


def http(binary, service, cases, names):
    port = blackbox.free_port()
    base = f"http://127.0.0.1:{port}"
    env = dict(blackbox.substitute(service["env"], names), PORT=str(port))
    process = subprocess.Popen([binary], env=env, stdin=subprocess.DEVNULL)
    try:
        deadline = time.monotonic() + 10
        while process.poll() is None:
            try:
                if blackbox.request(base, {"path": service["ready"]})[0] == 200:
                    return blackbox.run_http(cases, base, names)
            except OSError:
                pass
            if time.monotonic() >= deadline:
                raise RuntimeError("service readiness timed out")
            time.sleep(0.05)
        raise RuntimeError(f"service exited during startup ({process.returncode})")
    finally:
        if process.poll() is None:
            process.terminate()
            try:
                process.wait(timeout=3)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()


def check(binary, section, start, count):
    suite = json.loads((FIXTURES / "cases.json").read_bytes())
    names = json.loads(Path("version.json").read_bytes())
    cases = suite[section][start : start + count]
    if count < 1 or len(cases) != count:
        raise ValueError("missing frozen cases")
    if section == "startup":
        result = blackbox.run_startup(cases, None, names, suite["service"]["env"], binary=binary)
    elif section == "http":
        result = http(binary, suite["service"], cases, names)
    elif section == "cli":
        result = blackbox.run_cli(cases, None, FIXTURES, names, binary=binary)
    else:
        raise ValueError("only startup, HTTP and CLI cases can run natively")
    print(json.dumps(result, ensure_ascii=False))
    if result != {"passed": count, "failed": []}:
        raise SystemExit(1)


if __name__ == "__main__":
    # Never proxy requests to the loopback test listener.
    os.environ["no_proxy"] = os.environ["NO_PROXY"] = "*"
    check(sys.argv[1], sys.argv[2], int(sys.argv[3]), int(sys.argv[4]))
