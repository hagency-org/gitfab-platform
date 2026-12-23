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

from activate import gate, selection
from mdcheck_probe import RESTRICTIONS, docker
from runner_link import encode, private, strict
from service_examples import example, req
from setup import sha

from production import DIGEST, SHA, require

PROJECTS = {f"DEMO-0{i}" for i in range(1, 6)}
SESSION_LOCK = threading.Lock()


def check_scope(config):
    entries = config["projects"]
    require(
        len(entries) == 5 and {p["id"] for p in entries} == PROJECTS,
        "five entries required",
    )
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
            and re.fullmatch(r"gitfab-[0-9a-f]{10}-" + p["id"].lower(), p["container"])
            and (
                "stage" not in p
                or (
                    p["stage"] in ("released", "rolled_back", "restored")
                    and type(p["revision"]) is int
                    and p["revision"] > 0
                    and SHA.fullmatch(p["previous_sha"])
                )
            ),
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
        output = docker(
            "inspect",
            "--type=container",
            "--format",
            '{{index .Config.Labels "io.gitfab.instance"}} {{.Image}} {{.State.Running}} '
            '{{json (index .NetworkSettings.Ports "8080/tcp")}}',
            p["container"],
        )
        instance, image, running, bindings = output.stdout.strip().split(b" ", 3)
        image = image.decode()
        require(
            instance.decode() == p["container"].split("-")[1]
            and running == b"true"
            and strict(bindings)
            == [{"HostIp": "127.0.0.1", "HostPort": str(p["port"])}]
            and DIGEST.fullmatch(image),
            "wrong container binding",
        )
        return {
            "id": p["id"],
            "checked": now,
            "online": True,
            "revision": p.get("revision"),
            "sha": v["git_sha"],
            "tag": v["version"],
            "image": image,
        }
    except (OSError, KeyError, TypeError, ValueError, subprocess.SubprocessError):
        return {"id": p["id"], "checked": now, "online": False}


def matches(p, observed):
    return observed["online"] and all(
        observed[k] == p[k] for k in ("sha", "tag", "image", "id")
    )


def command_input(img, exe, sources, *args, expected=0):
    require(exe in {"relnotes", "ledger", "mdcheck"}, "unknown application")
    with tempfile.TemporaryDirectory(prefix="gitfab-read-") as home:
        folder = Path(home) / "data"
        folder.mkdir()
        folder.chmod(0o755)
        for name, body in sources.items():
            require(
                re.fullmatch(
                    r"(keys/[a-z0-9_.-]+\.pub|records\.json|events\.jsonl|doc\.md)",
                    name,
                ),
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
    require(
        resp.returncode == expected and len(resp.stdout) <= 1_000_000,
        "unexpected CLI result",
    )
    return resp.stdout


def frozen(base, manifest, name):
    raw = private(base / name).read_bytes()
    require(sha(raw) == manifest[name], "input snapshot changed")
    return raw


def increment(p):
    return p.get("stage") in ("released", "restored")


def notes(base, p, config):
    raw = frozen(base, config["inputs"], "records.json")
    records = strict(raw)
    require(0 < len(records) <= 500, "empty or oversized history")
    tag = config["notes_tag"]
    date = config["notes_date"]
    dt.date.fromisoformat(date)
    require(re.fullmatch(r"v\d+\.\d+\.\d+", tag), "wrong range")

    extra = []
    if increment(p):
        start = config["notes_from"]
        require(
            re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", start)
            and tag != start
            and config["range"] == [start, tag]
            and config["merged"] is True,
            "unverified range",
        )
        extra = ["--from", start]

    def invoke(*flags):
        return command_input(
            p["image"],
            "relnotes",
            {"records.json": raw},
            "--version",
            tag,
            "--date",
            date,
            *extra,
            *flags,
            "/inputs/records.json",
        )

    body = invoke()
    if increment(p):
        require(
            body.decode().split("\n")[1:4] == ["", f"Range: {start}..{tag}", ""],
            "wrong tag range",
        )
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
        "repository": config.get("notes_repo"),
        "rangeVerified": bool(extra),
        "merged": config["merged"] is True,
    }


def ledger(base, p, config, duplicate):
    raw = frozen(base, config["inputs"], "events.jsonl")
    content = {"events.jsonl": raw}
    for name in ("workshop.pub", "runner.pub"):
        content["keys/" + name] = frozen(base, config["inputs"], name)
    args = ["/inputs/events.jsonl"] * (2 if duplicate else 1)
    result = strict(
        command_input(p["image"], "ledger", content, "--keys", "/inputs/keys", *args)
    )
    totals = {
        dimension: {} for dimension in ("project", "module", "spec", "contributor")
    }
    seen = set()
    for line in raw.splitlines():
        row = strict(line)
        require(
            row["event_id"] not in seen and type(row["token_delta"]) is int,
            "invalid source",
        )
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
    audit = None
    if increment(p):
        output = command_input(
            p["image"],
            "ledger",
            content,
            "--keys",
            "/inputs/keys",
            "--report",
            "audit",
            *args,
        )
        audit = strict(output)
        want = {k: result[k] for k in ("events", "duplicates", "total")}
        want.update(
            ok=True,
            dimensions={
                d: {"groups": len(sums), "total": sum(sums.values())}
                for d, sums in totals.items()
            },
        )
        require(
            encode(audit) == encode(want), "audit does not match signed accounting data"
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
        "audit": audit,
    }


def review_document(base, p, config, text=None):
    pinned = frozen(base, config["inputs"], "doc.md")
    body = pinned if text is None else text.encode()
    require(
        0 < len(body) <= 8192 and SHA.fullmatch(config["doc_commit"]),
        "document exceeds preview limit",
    )
    actual = req(p["port"], "/check", "POST", body, 200, "text/markdown; charset=utf-8")
    cli = command_input(
        p["image"],
        "mdcheck",
        {"doc.md": body},
        "/inputs/doc.md",
        expected=1 if actual["summary"]["error"] else 0,
    )
    require(encode(strict(cli)) == encode(actual), "CLI and HTTP differ")
    origin = {"commit": config["doc_commit"], "path": "specs/next.md"}
    if increment(p):
        response = req(
            p["port"], "/review", "POST", encode(dict(origin, text=body.decode()))
        )
        require(
            encode(response) == encode(dict(origin, report=actual)),
            "review lost file or diagnostics",
        )
    return dict(
        origin,
        input=body.decode(),
        source=sha(body),
        response=actual,
        original=sha(pinned),
        edited=pinned != body,
        matches=True,
        review=increment(p),
    )


def compare(p, previous):
    require(increment(p), "not available for this version")
    expected = p["previous_sha"] if previous else p["sha"]
    require(
        SHA.fullmatch(expected) and (expected != p["sha"]) == previous,
        "wrong compare source",
    )
    result = req(p["port"], "/compare/" + expected)
    require(
        encode(result)
        == encode({"git_sha": p["sha"], "version": p["tag"], "matches": not previous}),
        "incorrect running version comparison",
    )
    return dict(result, expected=expected)


def invoke(base, config, projects, data):
    if data == {"op": "status"}:
        with concurrent.futures.ThreadPoolExecutor(max_workers=5) as workers:
            return {"projects": list(workers.map(probe, projects.values()))}
    require(
        isinstance(data, dict)
        and set(data) <= {"op", "id", "sha", "task", "text", "sample", "revision"}
        and data["id"] in projects,
        "unsupported operation",
    )
    p = projects[data["id"]]
    ident = p["id"]
    require(
        data["sha"] == p["sha"]
        and data.get("revision") == p.get("revision")
        and ("revision" not in data or type(data["revision"]) is int)
        and matches(p, probe(p)),
        "version changed",
    )
    op = data["op"]
    params = {key: data[key] for key in ("task", "text", "sample") if key in data}
    if ident == "DEMO-01" and op in ("compare", "compare_previous") and not params:
        result = compare(p, op == "compare_previous")
    elif ident == "DEMO-03" and (
        (op == "document" and not params)
        or (op == "example" and set(params) == {"text"} and increment(p))
    ):
        require("text" not in params or isinstance(params["text"], str), "bad document")
        result = review_document(base, p, config, params.get("text"))
    elif op == "example":
        require("task" not in params or ident == "DEMO-02", "wrong application")
        require(
            "sample" not in params
            or (
                ident == "DEMO-05"
                and params["sample"]
                in ("duplicate", "conflict", "tampered", "valid", "float")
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
        if "task" in params:
            require(
                isinstance(params["task"], dict)
                and (params["task"].get("op") != "view" or increment(p)),
                "unsupported task",
            )
        with SESSION_LOCK:
            result = example(
                dict(
                    project=ident,
                    run=p["run"],
                    revision=p.get("revision", 1),
                    port=p["port"],
                    image=p["image"],
                    tests=p["tests"],
                    sha=p["sha"],
                    tag=p["tag"],
                    **params,
                )
            )
    elif ident == "DEMO-04" and op == "notes" and not params:
        result = notes(base, p, config)
    elif ident == "DEMO-05" and op in {"ledger", "repeat"} and not params:
        result = ledger(base, p, config, op == "repeat")
    else:
        raise ValueError("unsupported request")
    require(matches(p, probe(p)), "version changed during operation")
    return {
        "result": result,
        "sha": p["sha"],
        "id": ident,
        "revision": p.get("revision"),
        "checked": int(time.time() * 1000),
    }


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
            with gate(server.root):
                base, config = selection(server.root, server.config)
                out = encode(invoke(base, config, check_scope(config), data))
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
        with gate(root):
            check_scope(selection(root, config)[1])
        httpd.tls, httpd.root, httpd.config = tls, root, config
        httpd.serve_forever()


if __name__ == "__main__":
    os.umask(0o077)
    main()
