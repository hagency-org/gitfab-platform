#!/usr/bin/env python3
"""Check the pinned reference files and optionally run one offline CPU completion."""

import argparse
import hashlib
import json
import os
import re
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent
LOCK = "20e406d1e850feffaf2a94bbd0cc4ba8e367fb8621d0d84d24e78ec80cadb8a5"
PROMPT = (
    "<|im_start|>system\nYou are a helpful assistant.<|im_end|>\n"
    "<|im_start|>user\nThe Spec is awaiting human approval. Output only the word WAIT.<|im_end|>\n"
    "<|im_start|>assistant\n"
)


def require(value, why):
    if not value:
        raise ValueError(why)


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


def regular(path):
    require(path.is_file() and not path.is_symlink(), "expected a local regular file")
    return path


def checksum(path, expected, size=None):
    regular(path)
    if size is not None:
        require(path.stat().st_size == size, "different weight file size")
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for block in iter(lambda: handle.read(1 << 20), b""):
            digest.update(block)
    value = digest.hexdigest()
    require(expected is None or value == expected, "unexpected artifact digest")
    return value


def settings(root=ROOT):
    path = root / "weights.lock.json"
    raw = regular(path).read_bytes()
    require(sha(raw) == LOCK, "weight inventory has changed")
    lock = json.loads(raw)
    raw = regular(root / "lora.example.json").read_bytes()
    sample = json.loads(raw)
    require(
        lock["inference"]["repo"] != lock["base"]["repo"]
        and lock["base"]["format"] == "safetensors"
        and sample["schema"] == "gitfab.lora-example.v1"
        and sample["enabled"] is False,
        "expected an inactive training example",
    )
    require(
        sample["model"]
        == {
            "source": lock["base"]["repo"],
            "revision": lock["base"]["revision"],
            "local_files_only": True,
            "trust_remote_code": False,
        },
        "adapter example must reference the pinned original checkpoint",
    )
    require(
        sample["adapter"]
        == {
            "task_type": "CAUSAL_LM",
            "r": 8,
            "lora_alpha": 16,
            "lora_dropout": 0.05,
            "target_modules": ["q_proj", "v_proj"],
            "bias": "none",
        },
        "different example adapter",
    )
    require(
        sample["data_example"]
        == {
            "scope": "synthetic-only",
            "fields": ["instruction", "input", "output"],
            "format": "jsonl",
            "split_by": "project",
        }
        and sample["optimizer_example"]["push_to_hub"] is False
        and sample["optimizer_example"]["report_to"] == "none"
        and sha(raw)
        == "eaa5b03593b24b78fc36daa1ff3c3588a4ed65b3f193b19754750b1028e63a0c",
        "changed parameter template",
    )
    return lock


def weights(folder, entry):
    require(folder.is_dir() and not folder.is_symlink(), "missing local model folder")
    path = folder / entry["filename"]
    checksum(path, entry["sha256"], entry["bytes"])
    with path.open("rb") as handle:
        header = handle.read(8)
        if entry["format"] == "GGUF-v3":
            require(header == b"GGUF\x03\0\0\0", "expected GGUF v3")
        else:
            require(entry["format"] == "safetensors", "unsupported checkpoint format")
            length = int.from_bytes(header, "little")
            require(0 < length < 4_194_304, "invalid Safetensors header")
            tensors = json.loads(handle.read(length))
            config = folder / "config.json"
            checksum(config, entry["config_sha256"])
            m = json.loads(config.read_bytes())
            require(
                m["model_type"] == "qwen2" and m["num_hidden_layers"] == 24,
                "different architecture",
            )
            for layer in range(m["num_hidden_layers"]):
                for name in ("q_proj", "v_proj"):
                    value = tensors[f"model.layers.{layer}.self_attn.{name}.weight"]
                    require(
                        len(value["shape"]) == 2
                        and value["shape"][1] == m["hidden_size"],
                        "adapter projection missing",
                    )
    return path.resolve(strict=True)


def offline(program, weight, engine):
    regular(program)
    require(
        program.name == engine["target"] and os.access(program, os.X_OK),
        "expected llama-completion",
    )
    program = program.resolve(strict=True)
    binary = checksum(program, None)
    with tempfile.TemporaryDirectory() as empty:

        def call(args, limit):
            return subprocess.run(
                [str(program), *args],
                cwd=empty,
                env={
                    "HOME": empty,
                    "PATH": "/usr/bin:/bin",
                    "LC_ALL": "C.UTF-8",
                    "OMP_NUM_THREADS": "2",
                },
                capture_output=True,
                stdin=subprocess.DEVNULL,
                check=True,
                timeout=limit,
            )

        version = call(["--version"], 10)
        observed = re.search(
            rb"\bcommit ([a-f0-9]{7,40})\b", version.stdout + version.stderr
        )
        require(
            observed and engine["revision"].startswith(observed[1].decode()),
            "different engine version",
        )
        start = time.monotonic()
        reply = call(
            [
                "-m",
                str(weight),
                "--offline",
                "--no-conversation",
                "--no-display-prompt",
                "--no-warmup",
                "--no-perf",
                "--simple-io",
                "-ngl",
                "0",
                "-c",
                "512",
                "-t",
                "2",
                "-n",
                "8",
                "--temp",
                "0",
                "-s",
                "42",
                "-p",
                PROMPT,
            ],
            90,
        )
        elapsed = round(1000 * (time.monotonic() - start))
    require(
        re.fullmatch(rb"\s*WAIT(?: \[end of text\])?\s*", reply.stdout),
        "offline check returned an unexpected answer",
    )
    return {
        "engine_revision": engine["revision"],
        "binary_sha256": binary,
        "elapsed_ms": elapsed,
        "input_sha256": sha(PROMPT.encode()),
        "output_sha256": sha(reply.stdout),
        "answer": "WAIT",
        "threads": 2,
        "gpu_layers": 0,
        "limit": 8,
        "context": 512,
    }


def run(args):
    lock = settings()
    result = {
        "schema": "gitfab.local-check.v1",
        "step": args.action,
        "lock_sha256": LOCK,
        "training": False,
    }
    if args.action in ("base", "inference", "probe"):
        require(args.directory is not None, "expected a private local directory")
        item = lock["base" if args.action == "base" else "inference"]
        path = weights(args.directory, item)
        result.update(
            artifact_sha256=item["sha256"],
            revision=item["revision"],
            bytes=item["bytes"],
        )
        if args.action == "probe":
            require(args.program, "explicit path to the verified executable required")
            result["offline"] = offline(args.program, path, lock["engine"])
        if args.action == "base":
            result["checked_projections"] = 48
    result["ok"] = True
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("config", "base", "inference", "probe"))
    parser.add_argument("--directory", type=Path)
    parser.add_argument("--program", type=Path)
    args = parser.parse_args()
    try:
        result = run(args)
    except (
        ValueError,
        KeyError,
        OSError,
        TypeError,
        IndexError,
        subprocess.SubprocessError,
    ) as error:
        # No private file paths, weights or engine output in public logs.
        print(
            json.dumps(
                {"step": args.action, "ok": False, "error": type(error).__name__}
            ),
            file=sys.stderr,
        )
        return 1
    print(json.dumps(result, sort_keys=True))
    return 0


if __name__ == "__main__":
    sys.exit(main())
