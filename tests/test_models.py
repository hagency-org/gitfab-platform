"""No model or external network is required. A loopback stub checks the exact adapter protocol."""

import hashlib
import json
import os
import subprocess
import tempfile
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


class Stub(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.server.seen.append(body)
        test = self.server.answer
        if test == "redirect":
            self.send_response(307)
            self.send_header("Location", "/forbidden")
            self.end_headers()
            return
        packet = {
            "model": "local-contract-test",
            "choices": [
                {
                    "message": {"role": "assistant", "content": json.dumps(test)},
                    "finish_reason": "stop",
                }
            ],
        }
        if body.get("stream"):
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            text = json.dumps(test)
            choice = {
                "index": 0,
                "delta": {"role": "assistant", "reasoning_content": "private-payload"},
            }
            mode = getattr(self.server, "mode", "complete")
            if mode == "malformed":
                text = "private-payload " + text
            if mode == "tool":
                choice["delta"]["tool_calls"] = [{"name": "private-payload"}]
            chunks = [
                [choice],
                [{"delta": {"content": text[:12]}}],
                [{"delta": {"content": text[12:]}}],
                [
                    {
                        "delta": {},
                        "finish_reason": "length" if mode == "length" else "stop",
                    }
                ],
                [],
            ]
            stream = b": keepalive\n\n"
            for index, choices in enumerate(chunks):
                item = {"model": packet["model"], "choices": choices}
                if index == 1 and mode == "switched":
                    item["model"] = "different-model"
                if not choices:
                    item["usage"] = {"total_tokens": 35, "details": "private-payload"}
                stream += b"data: " + json.dumps(item).encode() + b"\n\n"
            if mode != "truncated":
                stream += b"data: [DONE]\n\n"
            self.wfile.write(stream)
            return
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(json.dumps(packet).encode())


class TestModels(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.api = ThreadingHTTPServer(("127.0.0.1", 0), Stub)
        self.api.seen = []
        self.api.answer = {}
        threading.Thread(target=self.api.serve_forever, daemon=True).start()
        self.addCleanup(self.api.server_close)
        self.addCleanup(self.api.shutdown)
        self.work = self.root / "work"
        self.work.mkdir()
        self.env = dict(os.environ, GITFAB_MODEL_CONFIG=str(self.root))
        for role in ("implementer", "reviewer"):
            cfg = {
                "role": role,
                "model": "test-" + role,
                "endpoint": f"http://127.0.0.1:{self.api.server_port}/v1/chat/completions",
            }
            file = self.root / (role + ".json")
            file.write_text(json.dumps(cfg))
            file.chmod(0o600)
        (self.work / "PRD.md").write_text("a test specification")
        self.spec = {
            "project": {
                "id": "DEMO-01",
                "prd_digest": "sha256:"
                + hashlib.sha256((self.work / "PRD.md").read_bytes()).hexdigest(),
            },
            "round": 0,
        }
        self.binding = {
            "sha": "a" * 40,
            "spec_digest": "sha256:" + "b" * 64,
            "report_digest": "sha256:" + "c" * 64,
            "checks": "none",
            "platform_review": "none",
        }

    def run_adapter(self, role, request, expected=0):
        response = subprocess.run(
            [ROOT / "adapters" / role],
            check=False,
            cwd=self.work,
            input=json.dumps(request),
            env=self.env,
            capture_output=True,
            text=True,
            timeout=8,
        )
        self.assertEqual(response.returncode, expected, response.stderr)
        if expected == 0:
            return json.loads(response.stdout)
        self.assertEqual(response.stdout, "")
        self.assertNotIn("private-payload", response.stderr)
        self.assertNotIn("http", response.stderr)
        return {}

    def test_stream_requires_complete_text_and_private_metadata(self):
        cfg = self.root / "implementer.json"
        calls = self.root / "calls"
        calls.mkdir(mode=0o700)
        conf = dict(
            json.loads(cfg.read_text()),
            stream=True,
            json_mode=True,
            max_tokens=8192,
            trace=True,
            thinking_budget=2048,
            reasoning_effort="low",
        )
        cfg.write_text(json.dumps(conf))
        self.api.answer = {"source": "fn main() {}\n#[test] fn check() {}"}
        for bad in ("truncated", "switched", "tool", "length", "malformed"):
            self.api.mode = bad
            self.run_adapter("implementer", self.spec, 2)
            self.assertFalse((self.work / "src/main.rs").exists())
        self.api.mode = "complete"
        result = self.run_adapter("implementer", self.spec)
        self.assertEqual(self.api.seen[-1]["response_format"], {"type": "json_object"})
        self.assertEqual(self.api.seen[-1]["max_tokens"], 8192)
        self.assertEqual(self.api.seen[-1]["thinking"], {"type": "enabled", "budget_tokens": 2048})
        self.assertEqual(self.api.seen[-1]["reasoning_effort"], "low")
        self.assertEqual(self.api.seen[-1]["stream_options"], {"include_usage": True})
        traces = []
        for path in calls.iterdir():
            self.assertFalse(path.stat().st_mode & 0o077)
            text = path.read_text()
            self.assertNotIn("private-payload", text)
            self.assertNotIn("fn main", text)
            self.assertNotIn("PRD", text)
            traces.append(json.loads(text))
        self.assertEqual(sum(row["status"] == "failed" for row in traces), 5)
        (bad,) = [row for row in traces if row.get("phase") == "parse"]
        self.assertEqual(bad["error"], "JSONDecodeError")
        self.assertEqual(bad["usage"]["total_tokens"], 35)
        (row,) = [row for row in traces if row["status"] == "parsed"]
        self.assertEqual(row["usage"], {"total_tokens": 35})
        self.assertEqual(row["response_digest"], result["agent"]["response_digest"])
        self.assertEqual(row["model"], "local-contract-test")

    def test_invalid_stream_settings_never_reach_the_endpoint(self):
        cfg = self.root / "reviewer.json"
        initial = json.loads(cfg.read_text())
        for item in (
            {"max_tokens": 4096, "thinking_budget": 4096},
            {"reasoning_effort": "yes"},
            {"max_tokens": True},
            {"max_tokens": 0},
            {"max_tokens": 65537},
            {"stream": "true"},
            {"json_mode": 1},
            {"trace": True},
        ):
            cfg.write_text(json.dumps({**initial, **item}))
            self.run_adapter("reviewer", {"binding": self.binding}, 2)
        self.assertFalse(self.api.seen)

    def test_only_source_can_be_changed(self):
        code = "fn main() {}\n#[test] fn check() {assert_eq!(2,1+1);}\n"
        self.api.answer = {"source": code}
        response = self.run_adapter("implementer", self.spec)
        self.assertNotIn("response_format", self.api.seen[-1])
        self.assertEqual(response["status"], "implemented")
        self.assertEqual(response["agent"]["role"], "implementer")
        self.assertEqual(response["agent"]["model"], "local-contract-test")
        self.assertEqual((self.work / "src/main.rs").read_text(), code)
        self.assertEqual(
            (self.work / "Cargo.lock").read_text(),
            (ROOT / "demos/DEMO-01/Cargo.lock").read_text(),
        )
        self.assertFalse((self.work / ".git").exists())
        data = json.loads(self.api.seen[0]["messages"][1]["content"])
        self.assertEqual(data["current"], "")
        self.assertNotIn("src/main.rs", data["scaffold"])
        self.api.answer = {"source": code, "path": "../private-payload"}
        self.run_adapter("implementer", self.spec, 2)
        self.assertFalse((self.root / "private-payload").exists())
        self.api.answer = {"source": code + 'fn bad() {std::process::Command::new("example");}'}
        self.run_adapter("implementer", self.spec, 2)
        self.assertEqual((self.work / "src/main.rs").read_text(), code)

    def test_scaffold_rejects_external_includes_and_ffi(self):
        for code in (
            'include_str!("local.txt")',
            'include_bytes! { "local.bin" }',
            'include ! ("other.rs")',
            'extern "C" { fn x(); }',
            'Command :: new("example")',
        ):
            self.api.answer = {"source": "fn main() {}\n#[test] fn test() {}\n" + code}
            self.run_adapter("implementer", self.spec, 2)
            self.assertFalse((self.work / "src/main.rs").exists())

    def test_reviewer_must_bind_to_observed_sha_and_results(self):
        self.api.answer = {
            "binding": self.binding,
            "verdict": "reject",
            "reason": "补充越界测试",
        }
        response = self.run_adapter("reviewer", {"binding": self.binding})
        self.assertEqual(response["verdict"], "reject")
        self.assertEqual(response["sha"], self.binding["sha"])
        self.assertEqual(response["agent"]["role"], "reviewer")
        self.api.answer["verdict"] = "approve"
        for key in self.binding:
            self.run_adapter("reviewer", {"binding": {**self.binding, key: "unexpected"}}, 2)
        self.assertFalse((self.work / "src").exists())

    def test_provider_redirect_and_bad_config_never_leak(self):
        self.api.answer = "redirect"
        self.run_adapter("reviewer", {"binding": self.binding}, 2)
        self.assertEqual(len(self.api.seen), 1)
        file = self.root / "implementer.json"
        file.chmod(0o644)
        self.run_adapter("implementer", self.spec, 2)
        file.chmod(0o600)
        cfg = json.loads(file.read_text())
        for endpoint in (
            "http://external.invalid/chat/completions",
            "https://user:private-payload@provider.invalid/chat/completions",
            "https://provider.invalid/chat/completions?key=private-payload",
        ):
            file.write_text(json.dumps(dict(cfg, endpoint=endpoint)))
            self.run_adapter("implementer", self.spec, 2)
        self.assertEqual(len(self.api.seen), 1)

    def test_untrusted_project_does_not_override_entrypoint(self):
        (self.work / "src").symlink_to(self.root, target_is_directory=True)
        self.run_adapter("implementer", self.spec, 2)
        self.assertFalse(self.api.seen)
        self.assertFalse((self.root / "main.rs").exists())


if __name__ == "__main__":
    unittest.main()
