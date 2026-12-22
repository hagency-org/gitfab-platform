"""Exercise service and UI validation without a forge, model API or production credentials."""

import json
import os
import shutil
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
import room_jobs
from order_checks import OrderError, verify
from setup import sha


class OrderChecks(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.spec = {
            "body": "# DEMO-01\n\n## 目标\n验证健康和版本。\n\n## 验收\n"
            "- `binding` 已确认。\n- `locked_tests` 单元测试。\n- `blackbox` 黑盒。\n\n"
            "## 相关文档\n- 需求来源 $test\n",
            "revision": 1,
            "digest": sha(b"fixture milestone"),
            "approved_by": "@owner:test",
            "approval_event": "$yes",
        }
        self.prd = (ROOT / "acceptance/fixtures/DEMO-01/PRD-DEMO-01-v1.md").read_bytes()
        self.run = {
            "id": "gf-test",
            "spec": self.spec,
            "round": 0,
            "started_ms": 1800000000000,
            "input": {"sender": "@owner:test", "room": "!project:test"},
            "order": {
                "ui": False,
                "agents": {"implementer": "@impl:test", "reviewer": "@review:test"},
            },
            "project": {
                "id": "DEMO-01",
                "tests_digest": sha(b"tests"),
                "prd_digest": sha(self.prd),
            },
        }

    def actor(self, role):
        return {
            "role": role,
            "room": {
                "mxid": self.run["order"]["agents"][role],
                "room": "!project:test",
                "task_id": self.run["id"],
                "spec_digest": self.spec["digest"],
                "round": 0,
                "request_event": "$sent",
                "reply_event": "$reply",
            },
        }

    def test_service_uses_only_room_responses_and_rejects_a_changed_binding(self):
        (self.root / "PRD.md").write_bytes(self.prd)
        source = "fn main() {}\n#[test] fn example() {}\n"
        version = {
            "sha": "a" * 40,
            "spec_digest": self.spec["digest"],
            "report_digest": sha(b"report"),
        }
        args = self.root, self.root, self.run, {}
        original = Path.cwd()
        self.addCleanup(os.chdir, original)
        os.chdir(self.root)
        with (
            patch.object(room_jobs.model, "ask", side_effect=AssertionError("called provider")),
            patch.object(room_jobs, "rpc") as request,
        ):
            request.return_value = {"source": source}, self.actor("implementer")
            result = room_jobs.service_adapter(*args, "implementer", self.run)
            self.assertEqual(request.call_args.args[-1]["prd"], self.prd.decode())
            self.assertEqual(result["agent"]["room"]["mxid"], "@impl:test")
            self.assertEqual((self.root / "src/main.rs").read_text(), source)
            answer = {"binding": dict(version), "verdict": "approve", "reason": "测试回复"}
            request.return_value = answer, self.actor("reviewer")
            data = {"binding": version, "spec": self.spec}
            self.assertEqual(
                room_jobs.service_adapter(*args, "reviewer", data)["agent"], self.actor("reviewer")
            )
            answer["binding"]["sha"] = "b" * 40
            with self.assertRaisesRegex(OrderError, "room_reply"):
                room_jobs.service_adapter(*args, "reviewer", data)
            request.return_value = answer, self.actor("implementer")
            with self.assertRaisesRegex(OrderError, "room_reply"):
                room_jobs.service_adapter(*args, "reviewer", data)

    @unittest.skipUnless(os.environ.get("AGENT_SPEC_BIN"), "set AGENT_SPEC_BIN to agent-spec 2.0.0")
    def test_service_delivery_requires_frozen_tests_and_the_bound_sender(self):
        receipt = {
            "sha": "c" * 40,
            "cases_digest": self.run["project"]["tests_digest"],
            "agent": self.actor("implementer"),
            "spec_digest": self.spec["digest"],
            "machine": "x86_64",
            "platform": "linux/amd64",
            "exit_code": 0,
            "summaries": ["test result: ok. 1 passed; 0 failed; 0 ignored;"],
            "tested_image": sha(b"test image"),
            "image_platform": "linux/amd64",
            "blackbox": {"ok": True, "sections": {"http": {"failed": [], "passed": 4}}},
        }
        gate = verify(self.run, receipt, receipt["sha"], self.root)
        self.assertTrue(gate["automatic_passed"])
        self.assertEqual(gate["manual_pending"], 0)
        self.assertEqual((self.root / "delivery-v1.md").read_bytes(), self.spec["body"].encode())
        receipt["blackbox"]["sections"]["http"]["failed"].append("version")
        receipt["agent"]["room"]["mxid"] = "@review:test"
        receipt["summaries"] = ["test result: ok. 0 passed; 0 failed;"]
        failed = verify(self.run, receipt, receipt["sha"], self.root)
        self.assertFalse(failed["automatic_passed"])
        self.assertEqual([r["verdict"] for r in failed["report"]["items"]], ["fail"] * 3)

    @unittest.skipUnless(shutil.which("node"), "requires Node for syntax checks")
    def test_ui_never_executes_the_proposal_and_checks_only_the_named_project(self):
        marker = self.root / "not-executed"
        files = {
            "ui/apps/demo_01.js": "export async function mount(root, runtime) {}\n",
            "tests/demo_01.cjs": f"require('fs').writeFileSync({json.dumps(str(marker))}, 'ran');\n"
            "module.exports = async function check(page) {await page.title();}\n",
        }
        room_jobs.validate_files("DEMO-01", files)
        with self.assertRaisesRegex(OrderError, "ui_scope"):
            room_jobs.validate_files("DEMO-02", files)
        with self.assertRaisesRegex(OrderError, "ui_scope"):
            room_jobs.validate_files("DEMO-01", {**files, "../other.js": "x"})
        version, diff, checks = room_jobs.patch(files, self.run)
        self.assertTrue(all(r["exit"] == 0 for r in checks.values()))
        self.assertEqual((version, diff), room_jobs.patch(files, self.run)[:2])
        files["ui/apps/demo_01.js"] += "function ("
        self.assertNotEqual(room_jobs.syntax(files, self.root)["ui/apps/demo_01.js"]["exit"], 0)
        self.assertFalse(marker.exists())


if __name__ == "__main__":
    unittest.main()
