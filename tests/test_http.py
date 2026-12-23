"""Loopback integration checks. A test-only job holds or rejects work. No Docker or live accounts."""

from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time
import unittest
import urllib.error
import urllib.request
import uuid

ROOT = Path(__file__).resolve().parents[1]
BIN = Path(os.environ.get("GITFAB_BIN", ROOT / "target/debug/gitfab-platform")).resolve()
HTTP = urllib.request.build_opener(urllib.request.ProxyHandler({}))
JOB = r"""
import sys, json, hashlib, time
from pathlib import Path
home=Path(sys.argv[1])
task=json.load(sys.stdin)
case=task["input"]["request"]
if "hang" in case:
    time.sleep(30)
if "restart" in case:
    # No real external process. Use the crash window after the observer has reported a problem.
    time.sleep(0.6)
    raise SystemExit(2)
if task["stage"]=="executing":
    files=home/"artifacts"/task["id"]
    files.mkdir(parents=True,exist_ok=True)
    sha=str(task["round"]+2)*40
    tests=json.dumps(dict(sha=sha,spec_digest=task["spec"]["digest"],cases_digest=task["project"]["tests_digest"],passed=True)).encode()
    (files/("tests-%s.json"%task["round"])).write_bytes(tests)
    print(json.dumps(dict(sha=sha,report_digest="sha256:"+hashlib.sha256(tests).hexdigest(),tests_passed=True,
        pr="http://localhost/pr",checks="none",platform_review="none",branch="test",commit_url="http://localhost/sha",report="http://localhost/tests")))
elif task["stage"]=="reviewing":
    result=dict(verdict="reject",sha=task["build"]["sha"],spec_digest=task["spec"]["digest"],reason="test-only rejection",report_digest=task["build"]["report_digest"])
    print(json.dumps(result))
else:
    raise AssertionError("unexpected publication")
"""


class Api(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.path = Path(self.tmp.name)
        self.home = self.path / "lab"
        (self.path / "scripts").mkdir()
        (self.path / "scripts/job.py").write_text(JOB)
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        self.base = f"http://127.0.0.1:{port}"
        subprocess.run(
            [
                sys.executable,
                ROOT / "scripts/setup.py",
                "--home",
                self.home,
                "--port",
                str(port),
                "--bin-dir",
                BIN.parent,
            ],
            check=True,
            capture_output=True,
        )
        cfg = self.home / "config.json"
        config = json.loads(cfg.read_text())
        # Only the timeout test uses the intentionally short two-second job deadline.
        config["timeout_secs"] = 2 if self._testMethodName == "test_timeout_then_close" else 30
        cfg.write_text(json.dumps(config))
        self.token = (self.home / "operator.token").read_text().strip()
        self.start()
        self.addCleanup(self.stop)

    def start(self, command=None):
        self.process = subprocess.Popen(
            [BIN, "--home", self.home, *(command or ["serve"])],
            cwd=self.path,
            start_new_session=True,
            env={**os.environ, "GITFAB_ROOT": str(self.path)},
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        for _ in range(100):
            if self.process.poll() is not None:
                raise RuntimeError("server did not start")
            try:
                if self.request("state")[0] == 200:
                    return
            except OSError:
                pass
            time.sleep(0.1)
        self.stop()
        self.fail("server not ready")

    def stop(self):
        if self.process.poll() is None:
            self.process.terminate()
            self.process.wait(timeout=20)
        # The server may have exited while its final Git commit was still writing
        # objects. Wait for just this fixture's process group before removing files.
        until = time.monotonic() + 30
        while time.monotonic() < until:
            # macOS may deny killpg(..., 0) while launchd reaps a child.
            # Only numeric process groups and states are needed to check liveness.
            groups = subprocess.check_output(["ps", "-A", "-o", "pgid=", "-o", "stat="], text=True)
            if not any(
                parts[0] == str(self.process.pid) and not parts[1].startswith("Z")
                for parts in (line.split() for line in groups.splitlines())
                if len(parts) == 2
            ):
                return
            time.sleep(0.1)
        self.fail("fixture Git process did not finish")

    def request(self, path, payload=None, login=True, extra=None):
        headers = {"Content-Type": "application/json"}
        if login:
            headers["Authorization"] = "Bearer " + self.token
        headers.update(extra or {})
        req = urllib.request.Request(
            self.base + "/api/" + path,
            headers=headers,
            data=None if payload is None else json.dumps(payload).encode(),
        )
        try:
            with HTTP.open(req, timeout=10) as res:
                return res.status, json.load(res)
        except urllib.error.HTTPError as e:
            return e.code, None

    def state(self):
        return self.request("state")[1]["selected"]

    def wait(self, stage):
        deadline = time.monotonic() + 120
        snap = None
        while time.monotonic() < deadline:
            snap = self.state()
            if snap and snap["run"]["stage"] == stage:
                return snap
            time.sleep(0.15)
        latest = snap["run"] if snap else {}
        self.fail(
            f"did not reach {stage}: last stage {latest.get('stage')}, round {latest.get('round')}, reason {latest.get('reason')}"
        )

    def create(self, request):
        body = dict(key=str(uuid.uuid4()), project="DEMO-01", request=request)
        code, _ = self.request("tasks", body)
        self.assertEqual(code, 200)
        return self.state()["run"]

    def decide(self, run, **action):
        return self.request(
            "decision", dict(key=str(uuid.uuid4()), version=run["version"], run=run["id"], action=action)
        )[0]

    def approve(self, r):
        return self.decide(
            r, op="decide", approve=True, revision=r["spec"]["revision"], spec_digest=r["spec"]["digest"]
        )

    def test_loopback_boundaries(self):
        req = dict(key=str(uuid.uuid4()), project="DEMO-02", request="test")
        self.assertEqual(self.request("tasks", req, False)[0], 403)
        self.assertEqual(self.request("tasks", req, True, {"Origin": "https://other.invalid"})[0], 403)
        self.assertEqual(self.request("state", extra={"Host": "other.invalid"})[0], 403)
        self.assertEqual(self.request("tasks", dict(req, owner="@other:localhost"))[0], 400)
        self.assertEqual(self.request("tasks", dict(req, request="x" * 40000))[0], 413)
        self.assertIsNone(self.state())
        run = self.create("安全检查")
        example = {"run": run["id"], "revision": run["version"]}
        self.assertEqual(self.request("samples", example, False)[0], 403)
        self.assertEqual(self.request("samples", example, extra={"Origin": "https://other.invalid"})[0], 403)
        for extra in ({"port": 9090}, {"image": "anything"}, {"command": "echo"}):
            self.assertEqual(self.request("samples", {**example, **extra})[0], 400)
        self.assertEqual(self.request("samples", example)[0], 400)
        self.assertEqual(self.request("runtime?run=" + run["id"], login=False)[0], 400)
        self.assertEqual(self.request("runtime?run=unknown", login=False)[0], 400)
        self.assertEqual(self.state()["run"], run)
        for name in [
            "../operator.token",
            "..%2Fkeys%2Fworkshop.key",
            "config.json",
            "%2Fetc%2Fhosts",
            "runner.key",
        ]:
            self.assertEqual(self.request(f"artifact?run={run['id']}&name={name}", login=False)[0], 404)
        self.assertEqual(self.request("bundle?run=" + run["id"])[0], 400)
        with HTTP.open(self.base + "/") as response:
            doc = response.read().decode()
            self.assertIn(run["id"], doc)
            self.assertNotIn(self.token, doc)

    def test_showcase_without_signing_or_owner_credentials(self):
        run = self.create("展示端只读")
        self.stop()
        owner = self.token
        # This is a fresh, private test profile. Remove these files from its search path.
        for leaf in ("keys/workshop.key", "operator.token"):
            (self.home / leaf).rename(self.path / Path(leaf).name)
        key = self.path / "showcase.token"
        self.token = uuid.uuid4().hex
        key.write_text(self.token)
        key.chmod(0o600)
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        self.base = f"http://127.0.0.1:{port}"
        self.start(["showcase", "--port", str(port), "--token-file", key])
        self.assertTrue(self.request("state")[1]["showcase"])
        self.assertEqual(self.request("login", {})[0], 200)
        self.assertEqual(
            self.request("login", {}, extra={"Authorization": "Bearer " + owner})[0], 403
        )
        self.assertEqual(self.request("agents/check", {})[0], 403)
        create = {"key":str(uuid.uuid4()),"project":"DEMO-02","request":"refused"}
        self.assertEqual(self.request("tasks", create)[0], 403)
        self.assertEqual(self.approve(run), 403)
        self.assertEqual(self.state()["run"], run)
        with HTTP.open(self.base + "/apps") as response:
            self.assertIn("frame-ancestors 'none'", response.headers["Content-Security-Policy"])
            self.assertNotIn(self.token, response.read().decode())
        for code in ["styles", "workspace", *(f"DEMO-0{i}" for i in range(1, 6))]:
            with HTTP.open(self.base + "/apps-file?name=" + code) as response:
                self.assertEqual(response.headers["X-Content-Type-Options"], "nosniff")
                self.assertIn(
                    "text/css" if code == "styles" else "text/javascript",
                    response.headers["Content-Type"],
                )
        with self.assertRaises(urllib.error.HTTPError) as failure:
            HTTP.open(self.base + "/apps-file?name=proposal-0.json")
        self.assertEqual(failure.exception.code, 404)

    def test_monitor_replay_is_a_verified_prefix_without_current_projection(self):
        task = self.create("original input")
        self.assertEqual(self.decide(task, op="revise", body="future update"), 200)
        self.create("independent future order")
        path = "state?monitor=1&run=" + task["id"] + "&revision="
        code, view = self.request(path + str(task["version"]), login=False)
        self.assertEqual(code, 200)
        self.assertTrue(view["activity"]["verified"])
        self.assertEqual(view["activity"]["tokens"], task["tokens"])
        self.assertEqual(view["nodes"], {"state": "replay"})
        self.assertIsNone(view["worker"])
        self.assertIsNone(view["matrix"])
        self.assertIsNone(view["delivery_checks"])
        self.assertEqual(len(view["runs"]), 1)
        self.assertEqual(set(view["selected"]), {"run", "events"})
        self.assertEqual(view["selected"]["run"], task)
        self.assertEqual(len(view["selected"]["events"]), task["version"])
        self.assertFalse(set(view["selected"]["events"][0]) & {"thread", "comment"})
        for future in ("future update", "independent future order"):
            self.assertNotIn(future, json.dumps(view))
        for invalid in ("NaN", "-1", "0", "9999", "4294967296"):
            self.assertEqual(self.request(path + invalid, login=False)[0], 400)

    def test_concurrent_intake_and_approval(self):
        body = dict(key=str(uuid.uuid4()), project="DEMO-01", request="repeat")
        with ThreadPoolExecutor(max_workers=6) as pool:
            results = list(pool.map(lambda _: self.request("tasks", body), range(6)))
        self.assertEqual(len({r["id"] for code, r in results if code == 200}), 1)
        self.assertTrue(all(code == 200 for code, r in results))
        self.assertEqual(self.request("tasks", dict(body, request="changed"))[0], 400)
        run = self.state()["run"]
        self.assertEqual(self.decide(run, op="revise", body="new human version"), 200)
        self.assertEqual(self.approve(run), 400)
        time.sleep(0.8)
        self.assertEqual(self.state()["run"]["stage"], "awaiting_spec")
        self.assertEqual(self.approve(self.state()["run"]), 200)
        result = self.wait("manual")
        self.assertEqual(result["run"]["round"], 2)
        self.assertIsNone(result["run"]["retry"])
        self.assertEqual(sum(e["action"] == "execute" for e in result["events"]), 3)
        self.assertIsNone(result["run"]["release"])
        self.assertEqual(self.decide(result["run"], op="recover", note="no more retries"), 400)
        self.assertEqual(self.decide(result["run"], op="fail", note="closed"), 200)
        self.assertEqual(self.state()["run"]["stage"], "failed")

    def test_timeout_then_close(self):
        r = self.create("hang")
        self.assertEqual(self.approve(r), 200)
        stopped = self.wait("manual")["run"]
        self.assertIn("超时", stopped["reason"])
        self.assertEqual(self.decide(stopped, op="fail", note="timeout confirmed"), 200)

    def test_restart_and_single_writer(self):
        result = subprocess.run(
            [BIN, "--home", self.home, "step"], cwd=self.path, capture_output=True, timeout=5
        )
        self.assertNotEqual(result.returncode, 0)
        r = self.create("restart")
        self.assertEqual(self.approve(r), 200)
        self.wait("executing")
        self.stop()
        self.start()
        manual = self.wait("manual")["run"]
        self.assertIn("进程重启", manual["reason"])
        time.sleep(0.85)
        self.assertEqual(self.state()["run"]["version"], manual["version"])
        self.assertEqual(self.decide(manual, op="recover", note="confirmed not published"), 200)
        result = self.wait("manual")
        self.assertEqual(sum(e["action"] == "execute" for e in result["events"]), 2)
        self.assertIsNone(result["run"]["release"])


if __name__ == "__main__":
    unittest.main(verbosity=2)
