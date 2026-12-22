#!/usr/bin/env python3
"""Restricted service operations on already deployed images. No Git, credentials or shell RPC."""

import argparse
import concurrent.futures
import datetime as dt
import http.server
import ipaddress
import os
import re
import ssl
import subprocess
import tempfile
import threading
import time
from pathlib import Path

from mdcheck_probe import RESTRICTIONS, docker
from runner_link import encode, private, strict
from service_examples import example, req
from setup import sha

from production import DIGEST, SHA, require

PROJECTS = {f"DEMO-0{i}" for i in range(1, 6)}
SESSION_LOCK = threading.Lock()


def check_scope(config):
    entries = config["projects"]
    require(len(entries) == 5 and {p["id"] for p in entries} == PROJECTS, "five entries required")
    require(len({p["port"] for p in entries}) == 5, "duplicate ports")
    for p in entries:
        require(
            1024 <= p["port"] <= 65535
            and p["id"] in PROJECTS
            and DIGEST.fullmatch(p["image"])
            and SHA.fullmatch(p["sha"])
            and DIGEST.fullmatch(p["tests"])
            and re.fullmatch(r"gf-[0-9a-f]{20}", p["run"])
            and re.fullmatch(r"v\d+\.\d+\.\d+", p["tag"])
            and re.fullmatch(r"gitfab-[0-9a-f]{10}-demo-0[1-5]", p["container"]),
            "invalid deployment",
        )
    return {p["id"]: p for p in entries}


def probe(p):
    now = int(time.time() * 1000)
    try:
        health = req(p["port"], "/health")
        v = req(p["port"], "/version")
        require(
            health["status"] == "ok"
            and SHA.fullmatch(v["git_sha"])
            and re.fullmatch(r"v\d+\.\d+\.\d+", v["version"]),
            "unhealthy instance",
        )
        image = (
            docker("inspect", "--type=container", "--format", "{{.Image}}", p["container"])
            .stdout.decode()
            .strip()
        )
        require(DIGEST.fullmatch(image), "image unavailable")
        return {
            "id": p["id"],
            "checked": now,
            "online": True,
            "sha": v["git_sha"],
            "tag": v["version"],
            "image": image,
        }
    except (OSError, KeyError, TypeError, ValueError, subprocess.SubprocessError):
        return {"id": p["id"], "checked": now, "online": False}


def matches(p, observed):
    return observed["online"] and all(observed[k] == p[k] for k in ("sha", "tag", "image", "id"))


def command_input(img, exe, sources, *args, expected=0):
    require(exe in {"relnotes", "ledger", "mdcheck"}, "unknown application")
    with tempfile.TemporaryDirectory(prefix="gitfab-read-") as home:
        folder = Path(home) / "data"
        folder.mkdir()
        folder.chmod(0o755)
        for name, body in sources.items():
            require(
                re.fullmatch(r"(keys/[a-z0-9_.-]+\.pub|records\.json|events\.jsonl|doc\.md)", name),
                "forbidden input file",
            )
            path = folder / name
            path.parent.mkdir(exist_ok=True)
            path.parent.chmod(0o755)
            path.write_bytes(body)
            path.chmod(0o444)
        resp = docker(
            "run",
            *RESTRICTIONS,
            "--network=none",
            "--mount",
            f"type=bind,source={folder},target=/inputs,readonly",
            "--entrypoint",
            "/usr/local/bin/" + exe,
            img,
            *args,
            check=False,
        )
    require(resp.returncode == expected and len(resp.stdout) <= 1_000_000, "unexpected CLI result")
    return resp.stdout


def frozen(base, manifest, name):
    raw = private(base / name).read_bytes()
    require(sha(raw) == manifest[name], "input snapshot changed")
    return raw


def notes(base, p, config):
    raw = frozen(base, config["inputs"], "records.json")
    records = strict(raw)
    require(0 < len(records) <= 500, "empty or oversized history")
    tag = config["notes_tag"]
    date = config["notes_date"]
    dt.date.fromisoformat(date)
    require(re.fullmatch(r"v\d+\.\d+\.\d+", tag), "wrong range")

    def invoke(*flags):
        return command_input(
            p["image"],
            "relnotes",
            {"records.json": raw},
            "--version",
            tag,
            "--date",
            date,
            *flags,
            "/inputs/records.json",
        )

    body = invoke()
    require(
        body and body == invoke() and invoke("--digest").decode().strip() == sha(body),
        "release notes not reproducible",
    )
    return {
        "markdown": body.decode(),
        "digest": sha(body),
        "count": len(records),
        "source": sha(raw),
        "range": config["range"],
        "merged": config["merged"] is True,
    }


def ledger(base, p, config, duplicate):
    raw = frozen(base, config["inputs"], "events.jsonl")
    content = {"events.jsonl": raw}
    for name in ("workshop.pub", "runner.pub"):
        content["keys/" + name] = frozen(base, config["inputs"], name)
    args = ["/inputs/events.jsonl"] * (2 if duplicate else 1)
    result = strict(command_input(p["image"], "ledger", content, "--keys", "/inputs/keys", *args))
    totals = {dimension: {} for dimension in ("project", "module", "spec", "contributor")}
    seen = set()
    for line in raw.splitlines():
        row = strict(line)
        require(row["event_id"] not in seen and type(row["token_delta"]) is int, "invalid source")
        seen.add(row["event_id"])
        for dimension, sums in totals.items():
            k = row[dimension]
            sums[k] = sums.get(k, 0) + row["token_delta"]
    require(
        result["ok"]
        and result["events"] == len(seen) * len(args)
        and result["duplicates"] == len(seen) * int(duplicate)
        and result["total"] == sum(totals["project"].values())
        and all(result["by_" + d] == sums for d, sums in totals.items()),
        "accounting mismatch",
    )
    # Do not send raw event records, contributor identities or private discussion to browsers.
    return {
        "source": sha(raw),
        "events": result["events"],
        "duplicates": result["duplicates"],
        "total": result["total"],
        "projects": totals["project"],
        "dimensions": {k: len(v) for k, v in totals.items()},
        "checked": True,
        "basis": config["ledger_basis"],
    }


def invoke(base, config, projects, data):
    if data == {"op": "status"}:
        with concurrent.futures.ThreadPoolExecutor(max_workers=5) as workers:
            return {"projects": list(workers.map(probe, projects.values()))}
    require(
        isinstance(data, dict)
        and set(data) <= {"op", "id", "sha", "task", "text", "sample"}
        and data["id"] in projects,
        "unsupported operation",
    )
    p = projects[data["id"]]
    ident = p["id"]
    require(data["sha"] == p["sha"] and matches(p, probe(p)), "version changed")
    op = data["op"]
    params = {key: data[key] for key in ("task", "text", "sample") if key in data}
    if op == "example":
        require("task" not in params or ident == "DEMO-02", "wrong application")
        require(
            "sample" not in params
            or (
                ident == "DEMO-05"
                and params["sample"] in ("duplicate", "conflict", "tampered", "valid", "float")
            ),
            "not a supported case",
        )
        require(
            "text" not in params
            or (
                ident in {"DEMO-02", "DEMO-03"}
                and isinstance(params["text"], str)
                and len(params["text"].encode()) <= 8192
            ),
            "unsupported input",
        )
        with SESSION_LOCK:
            result = example(
                dict(
                    project=ident,
                    run=p["run"],
                    revision=1,
                    port=p["port"],
                    image=p["image"],
                    tests=p["tests"],
                    sha=p["sha"],
                    tag=p["tag"],
                    **params,
                )
            )
    elif ident == "DEMO-03" and op == "document" and not params:
        body = frozen(base, config["inputs"], "doc.md")
        require(len(body) <= 8192, "document exceeds preview limit")
        actual = req(p["port"], "/check", "POST", body, 200, "text/markdown; charset=utf-8")
        cli = command_input(
            p["image"],
            "mdcheck",
            {"doc.md": body},
            "/inputs/doc.md",
            expected=1 if actual["summary"]["error"] else 0,
        )
        require(strict(cli) == actual, "CLI and HTTP differ")
        result = {
            "input": body.decode(),
            "source": sha(body),
            "commit": config["doc_commit"],
            "path": "specs/next.md",
            "response": actual,
            "matches": True,
        }
    elif ident == "DEMO-04" and op == "notes" and not params:
        result = notes(base, p, config)
    elif ident == "DEMO-05" and op in {"ledger", "repeat"} and not params:
        result = ledger(base, p, config, op == "repeat")
    else:
        raise ValueError("unsupported request")
    require(matches(p, probe(p)), "version changed during operation")
    return {"result": result, "sha": p["sha"], "id": ident, "checked": int(time.time() * 1000)}


class Endpoint(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.0"

    def log_message(self, *_):
        pass

    def do_POST(self):
        try:
            require(
                self.path == "/v1/inspect"
                and not self.headers.get("Transfer-Encoding")
                and len(self.headers.get_all("Content-Length") or []) == 1
                and self.headers.get("Content-Type") == "application/json",
                "invalid request",
            )
            n = int(self.headers["Content-Length"])
            require(0 < n <= 12000, "request too large")
            data = strict(self.rfile.read(n))
            server = self.server
            out = encode(invoke(server.root, server.config, server.projects, data))
            require(len(out) <= 262144, "response too large")
            status = 200
        except (OSError, ValueError, TypeError, KeyError, subprocess.SubprocessError):
            status, out = 422, b'{"error":"operation unavailable"}'
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Cache-Control", "no-store")
        self.send_header("Content-Length", str(len(out)))
        self.end_headers()
        self.wfile.write(out)


class Service(http.server.ThreadingHTTPServer):
    daemon_threads = True

    def get_request(self):
        raw, address = super().get_request()
        raw.settimeout(8)
        try:
            return self.tls.wrap_socket(raw, server_side=True), address
        except OSError:
            raw.close()
            raise


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--home", type=Path, required=True)
    parser.add_argument("--bind", required=True)
    parser.add_argument("--port", type=int, default=19190)
    args = parser.parse_args()
    root = args.home.resolve(strict=True)
    config = strict(private(root / "operations.json").read_bytes())
    addr = ipaddress.ip_address(args.bind)
    require(
        addr.is_loopback or addr in ipaddress.ip_network("100.64.0.0/10"),
        "private service address required",
    )
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.minimum_version = ssl.TLSVersion.TLSv1_2
    tls.verify_mode = ssl.CERT_REQUIRED
    tls.load_verify_locations(cafile=private(root / "client.crt"))
    tls.load_cert_chain(private(root / "service.crt"), private(root / "service.key"))
    with Service((str(addr), args.port), Endpoint) as httpd:
        httpd.tls, httpd.root, httpd.config, httpd.projects = tls, root, config, check_scope(config)
        httpd.serve_forever()


if __name__ == "__main__":
    os.umask(0o077)
    main()
