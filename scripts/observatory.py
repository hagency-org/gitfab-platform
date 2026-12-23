#!/usr/bin/env python3
"""Incremental repository statistics service. Only signed public aggregates leave this host."""

import argparse
import concurrent.futures
import fcntl
import json
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from project_metrics import check, sample, validate
from runner_link import encode, private, strict, transport
from setup import sha

INTERVAL = 1500
FORMAT = "gitfab.observatory.v1"


def save(path, body):
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as output:
        output.write(body)
        output.flush()
        os.fsync(output.fileno())
    Path(output.name).replace(path)


def capture(root):
    sources = validate(strict((root / "sources.json").read_bytes())["sources"])
    folder = root / "repos"
    folder.mkdir(mode=0o700, exist_ok=True)

    def one(source):
        cache = root / (source["id"] + ".cache.json")
        prior = strict(private(cache).read_bytes()) if cache.exists() else {}
        local, row = sample(source, prior, folder, int(time.time()))
        if local:
            save(cache, encode(local))
        return row

    with concurrent.futures.ThreadPoolExecutor(max_workers=3) as pool:
        items = list(pool.map(one, sources))
    return {"schema": FORMAT, "captured": int(time.time()), "interval": INTERVAL, "items": items}


def signed(root, tool, measurement):
    with tempfile.TemporaryDirectory(dir=root) as temp:
        folder = Path(temp) / "metrics"
        folder.mkdir()
        raw = encode(measurement)
        (folder / "snapshot.json").write_bytes(raw)
        key = private(root / "keys" / "workshop.key")
        for args in (("manifest", "--workshop-key", key), ("check-manifest", "--keys", root / "keys")):
            subprocess.run(
                [tool, *args, folder],
                stdin=subprocess.DEVNULL,
                timeout=15,
                check=True,
                env={"PATH": os.environ["PATH"]},
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
        return {
            "manifest": strict((folder / "manifest.json").read_bytes()),
            "body": raw.decode("utf-8"),
        }


def cycle(root, tool, delivery):
    measurement = capture(root)
    packet = signed(root, tool, measurement)
    save(root / "packet.json", encode(packet))
    digest = sha(packet["body"].encode())
    if delivery:
        confirmation = transport(delivery, packet, timeout=40)
        check(confirmation == {"digest": digest, "accepted": measurement["captured"]})
    summary = {r["source"]["id"]: r["reason"] or r["metrics"]["cursor"] for r in measurement["items"]}
    print(
        json.dumps(
            {
                "captured": measurement["captured"],
                "digest": digest,
                "sources": summary,
                "delivered": bool(delivery),
            }
        ),
        flush=True,
    )
    return all(not row["reason"] for row in measurement["items"])


def main():
    os.umask(0o077)
    arg = argparse.ArgumentParser(description=__doc__)
    arg.add_argument("mode", choices=("collect", "serve"))
    arg.add_argument("--home", type=Path, required=True)
    arg.add_argument("--bin-dir", type=Path, required=True)
    arg.add_argument(
        "--transport", type=Path, help="operator-owned SSH command receiving a signed packet on stdin"
    )
    opts = arg.parse_args()
    root = opts.home.resolve(strict=True)
    tool = opts.bin_dir.resolve(strict=True) / "gitfab"
    check(root.stat().st_uid == os.getuid() and not root.stat().st_mode & 0o077)
    with (root / "collect.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        while True:
            start = time.monotonic()
            try:
                ok = cycle(root, tool, opts.transport)
            except (OSError, ValueError, KeyError, subprocess.SubprocessError) as exc:
                print(f"Measurement unavailable ({type(exc).__name__})", file=sys.stderr, flush=True)
                ok = False
            if opts.mode == "collect":
                return 0 if ok else 1
            # The UI also recomputes age on every read, including when this process is offline.
            time.sleep(max(5, (INTERVAL if ok else 300) - (time.monotonic() - start)))


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, KeyError, subprocess.SubprocessError) as exc:
        print(f"Collector unavailable ({type(exc).__name__})", file=sys.stderr)
        sys.exit(2)
