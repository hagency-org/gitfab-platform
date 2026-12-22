"""The reference kit can be audited without network, a model runtime or weights."""

import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1] / "local-model"
sys.path.insert(0, str(ROOT))
import validate as kit


class Fixture(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.directory = Path(folder.name).resolve()
        self.program = self.directory / "llama-completion"
        self.program.write_bytes(b"executable-placeholder")
        self.program.chmod(0o700)
        self.weight = self.directory / "sample.gguf"
        self.weight.write_bytes(b"GGUF\x03\0\0\0" + b"dummy")
        self.entry = {"filename": self.weight.name, "format": "GGUF-v3"}
        self.engine = kit.settings()["engine"]

    def check(self, raw=None):
        raw = raw or self.weight.read_bytes()
        return kit.weights(
            self.directory, dict(self.entry, sha256=kit.sha(raw), bytes=len(raw))
        )

    def invoke(self):
        return kit.offline(self.program, self.weight, self.engine)


class Pin(Fixture):
    def test_header_hash_length_and_symlink(self):
        old = self.weight.read_bytes()
        self.assertEqual(self.check(), self.weight)
        for changed in (b"bad", old[:-1] + b"X"):
            self.weight.write_bytes(changed)
            with self.assertRaises(ValueError):
                self.check(old)
        self.weight.write_bytes(b"wrong header")
        with self.assertRaises(ValueError):
            self.check()
        other = self.directory / "other"
        other.write_bytes(old)
        self.weight.unlink()
        self.weight.symlink_to(other)
        with self.assertRaises(ValueError):
            self.check()
        self.weight.unlink()
        with self.assertRaises(ValueError):
            self.check(old)
        (self.directory / "weights.lock.json").write_bytes(
            (ROOT / "weights.lock.json").read_bytes() + b" "
        )
        with self.assertRaises(ValueError):
            kit.settings(self.directory)


class Config(Fixture):
    def test_original_weights_and_adapter_projections(self):
        shutil.copyfile(
            ROOT / "weights.lock.json", self.directory / "weights.lock.json"
        )
        sample = json.loads((ROOT / "lora.example.json").read_bytes())
        for change in (
            {"enabled": True},
            {"model": {"source": kit.settings()["inference"]["repo"]}},
            {"adapter": {"target_modules": ["unknown"]}},
            {"extra": "not allowed"},
        ):
            (self.directory / "lora.example.json").write_text(
                json.dumps({**sample, **change})
            )
            with self.assertRaises(ValueError):
                kit.settings(self.directory)
        cfg = b'{"model_type":"qwen2","num_hidden_layers":24,"hidden_size":896}'
        (self.directory / "config.json").write_bytes(cfg)
        values = {
            f"model.layers.{layer}.self_attn.{name}.weight": {"shape": [100, 896]}
            for layer in range(24)
            for name in ("q_proj", "v_proj")
        }

        def read():
            raw = json.dumps(values).encode()
            body = len(raw).to_bytes(8, "little") + raw
            (self.directory / "model.safetensors").write_bytes(body)
            return kit.weights(
                self.directory,
                {
                    "filename": "model.safetensors",
                    "format": "safetensors",
                    "bytes": len(body),
                    "sha256": kit.sha(body),
                    "config_sha256": kit.sha(cfg),
                },
            )

        read()
        values["model.layers.23.self_attn.v_proj.weight"]["shape"] = [100, 1024]
        with self.assertRaises(ValueError):
            read()
        del values["model.layers.23.self_attn.v_proj.weight"]
        with self.assertRaises(KeyError):
            read()


class Offline(Fixture):
    def test_constrained_input_and_required_output(self):
        def done(payload):
            return subprocess.CompletedProcess(["example"], 0, payload, b"")

        version = done(
            ("version: example (commit " + self.engine["revision"][:7] + ")").encode()
        )
        with (
            patch.dict(os.environ, {"EXAMPLE_SECRET": "must-not-leave"}),
            patch.object(
                kit.subprocess,
                "run",
                side_effect=[version, done(b"WAIT [end of text]\n")],
            ) as run,
        ):
            report = self.invoke()
            argv = run.call_args.args[0]
            self.assertEqual(argv[argv.index("-ngl") + 1], "0")
            self.assertEqual(argv[argv.index("-p") + 1], kit.PROMPT)
            self.assertIn("--offline", argv)
            self.assertNotIn("EXAMPLE_SECRET", run.call_args.kwargs["env"])
            self.assertEqual(run.call_args.kwargs["timeout"], 90)
            self.assertEqual(report["answer"], "WAIT")
        for invalid in (done(b"START"), done(b"WAIT and run anyway"), done(b"")):
            with (
                patch.object(kit.subprocess, "run", side_effect=[version, invalid]),
                self.assertRaises(ValueError),
            ):
                self.invoke()
        with (
            patch.object(kit.subprocess, "run", return_value=done(b"commit deadbee")),
            self.assertRaises(ValueError),
        ):
            self.invoke()
        with (
            patch.object(
                kit.subprocess,
                "run",
                side_effect=[version, subprocess.TimeoutExpired("example", 1)],
            ),
            self.assertRaises(subprocess.TimeoutExpired),
        ):
            self.invoke()


class Handoff(Fixture):
    def test_closed_inventory_and_clean_copy(self):
        files = {"README.md", "lora.example.json", "weights.lock.json", "validate.py"}
        self.assertEqual(
            {p.name for p in ROOT.iterdir() if p.name != "__pycache__"}, files
        )
        for filename in files:
            path = ROOT / filename
            self.assertFalse(path.is_symlink())
            self.assertNotIn(str(Path.home()), path.read_text())
            shutil.copyfile(path, self.directory / filename)
        for code in re.findall(
            r"```bash\n(.*?)\n```", (ROOT / "README.md").read_text(), re.DOTALL
        ):
            subprocess.run(["bash", "-n"], check=True, input=code.encode())
        command = [sys.executable, "-B", str(self.directory / "validate.py")]
        result = subprocess.run(
            [*command, "config"], check=True, cwd=self.directory, capture_output=True
        )
        self.assertFalse(json.loads(result.stdout)["training"])
        failed = subprocess.run(
            [*command, "probe", "--directory", str(self.directory)],
            capture_output=True,
            check=False,
        )
        self.assertNotEqual(failed.returncode, 0)
        self.assertNotIn(str(self.directory), failed.stderr.decode())
        self.assertFalse(json.loads(failed.stderr)["ok"])


if __name__ == "__main__":
    unittest.main()
