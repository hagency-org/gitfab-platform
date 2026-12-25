#!/usr/bin/env python3
"""One-shot browser verification with local, read-only page resources and API snapshots."""

import argparse
import datetime
import hashlib
import http.server
import json
import os
import re
import secrets
import sys
import threading
import urllib.request
import uuid
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
VIEWPORTS = {1920: 1080, 1366: 768, 1024: 768, 768: 1024, 390: 844, 320: 640}
PROJECTS = ["DEMO-0" + str(n) for n in range(1, 6)]
ASSETS = {
    "/": "delivery/index.html",
    "/delivery.js": "delivery/delivery.js",
    "/delivery.css": "delivery/delivery.css",
    "/insights": "observatory/index.html",
    "/studio.js": "observatory/studio.js",
    "/studio.css": "observatory/studio.css",
    "/charts.js": "observatory/charts.js",
    "/charts.css": "observatory/charts.css",
}
ACTIONS = {"/api/delivery": ("board", "status"), "/api/insights": ("open",)}
MIME = {".css": "text/css", ".js": "text/javascript", ".html": "text/html"}
HEADER = """<!doctype html><html lang="zh-Hans"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<link rel="icon" href="data:,"><title>GitFab · 本机页面复验</title>
<link rel="stylesheet" href="/test.css"><script src="/test.js" defer></script>
</head><body><h1>正在检查浏览器</h1>
<p>使用只读快照，不发起审批、派工或发布。请等本页显示结果。</p>
<iframe width="1366" height="860" title="只读页面复验"></iframe></body></html>""".encode()
STYLE = b"""body{font:15px system-ui;margin:0;padding:24px;color:#18365c;background:#f6f8fc}
h1{font-size:22px}iframe{border:1px solid #bccadc;border-radius:12px;pointer-events:none}"""


def demand(value, why):
    if not value:
        raise ValueError(why)


def encode(value):
    return json.dumps(value, separators=(",", ":"), ensure_ascii=False).encode()


def digest(raw):
    return "sha256:" + hashlib.sha256(raw).hexdigest()


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *_):
        return None


def expected_asset(asset):
    """Reconstruct the combined portal responses in src/bin/gitfab-delivery.rs."""
    ui = ROOT / "ui"
    raw = (ui / asset).read_bytes()
    if asset == "delivery/index.html":
        header = (ui / "delivery/header.html").read_bytes()
        return raw.replace(
            b"<!--workshop-header-->",
            header.replace(b'data-section="delivery"', b'aria-current="page"'),
        )
    if asset == "delivery/delivery.js":
        return (ui / "delivery/shared.js").read_bytes() + b"\n" + raw
    if asset == "observatory/index.html":
        return raw.replace(b"<!--workshop-link-->", '<a href="/">软件工坊</a>'.encode())
    return raw


class Data:
    def __init__(self, port, read=None):
        demand(type(port) is int and 1024 <= port <= 65535, "expected a local port")
        self.origin = "http://127.0.0.1:" + str(port)
        self.client = urllib.request.build_opener(
            urllib.request.ProxyHandler({}), NoRedirect()
        )
        read = read or self.read
        self.assets = {}
        fingerprints = {}
        for path, asset in ASSETS.items():
            body = read(path, None)
            demand(
                body == expected_asset(asset),
                "different deployed asset: " + asset,
            )
            self.assets[path] = (MIME[Path(asset).suffix], body)
            fingerprints[path] = digest(body)
        self.data = {}
        for path, names in ACTIONS.items():
            for name in names:
                raw = read(path, name)
                payload = json.loads(raw)
                demand(payload["ok"] is True, "missing verified dataset")
                self.data[name] = raw
                fingerprints[path + "/" + name] = digest(raw)
        board = json.loads(self.data["board"])["board"]
        states = json.loads(self.data["status"])["items"]
        demand(
            [row["id"] for row in board["projects"]] == PROJECTS, "unexpected projects"
        )
        demand(
            {r["id"] for r in states if r["state"] == "matched"} == set(PROJECTS)
            and len(states) == 5,
            "unavailable versions",
        )
        for p in board["projects"]:
            live = next(x for x in states if x["id"] == p["id"])
            release = (p.get("newTask") or {}).get("active") or p["base"]
            demand(
                all(live[k] == release[k] for k in ("sha", "tag", "image")),
                "mismatched runtime",
            )
        readback = json.loads(self.data["open"])
        plan = readback["draft"]["plan"]
        metrics = readback["data"]["digest"]
        draft = readback["draft"]["digest"]
        demand(
            all(
                re.fullmatch(r"sha256:[0-9a-f]{64}", value)
                for value in (metrics, draft)
            ),
            "missing metrics or dashboard fingerprint",
        )
        self.sources = [s["id"] for s in plan["sources"]]
        self.fields = plan["fields"]
        demand(
            self.fields
            and self.sources
            and len(set(self.sources)) == len(self.sources)
            and len(set(self.fields)) == len(self.fields),
            "unbound metrics",
        )
        demand(
            re.fullmatch(r"sha256:[0-9a-f]{64}", board["signature"]),
            "missing manifest digest",
        )
        demand(
            all(
                re.fullmatch(r"[a-zA-Z0-9_-]{1,64}", v)
                for v in self.fields + self.sources
            ),
            "unsupported source identifiers",
        )
        self.meta = {
            "schema": "gitfab.browser-check.v2",
            "captured": datetime.datetime.now(datetime.timezone.utc).isoformat(),  # noqa: UP017
            "fingerprints": fingerprints,
            "manifest": board["signature"],
            "metrics": metrics,
            "draft": draft,
            "scope": "loopback-read-only-snapshot",
            "physicalTouch": False,
            "sources": self.sources,
            "fields": self.fields,
        }

    def read(self, path, op):
        demand(
            (op is None and path in ASSETS) or op in ACTIONS.get(path, ()),
            "unsupported snapshot",
        )
        request = urllib.request.Request(
            self.origin + path,
            data=encode({"op": op}) if op else None,
            headers={
                "Origin": self.origin,
                "X-GitFab-Tab": str(uuid.uuid4()),
                "Content-Type": "application/json",
            },
        )
        with self.client.open(request, timeout=20) as response:
            result = response.read(4 * 1024 * 1024 + 1)
            demand(len(result) <= 4 * 1024 * 1024, "oversized snapshot")
            return result


def passed(data, report):
    expected = {p + "-" + v for p in PROJECTS for v in ("app", "proof", "spec")}
    curves = {s + "/" + f for s in data.sources for f in data.fields}
    dimensions = {
        (view, width, height)
        for view in expected | {"access", "insights"}
        for width, height in VIEWPORTS.items()
    }
    rows = report["sizes"]
    return (
        report["phase"] == "complete"
        and report["channels"] == 1
        and report["errors"] == 0
        and set(report["sources"]) == set(data.sources)
        and len(report["sources"]) == len(data.sources)
        and set(report["projects"]) == expected
        and len(report["projects"]) == len(expected)
        and set(report["curves"]) == curves
        and len(report["curves"]) == len(curves)
        and len(dimensions) == len(rows)
        and dimensions == {(r[0], r[1], r[4]) for r in rows}
        and all(
            0 < client <= width and width - client <= 24 and 0 < scroll <= client + 2
            and 0 < actual <= height and height - actual <= 24
            for _, width, client, scroll, height, actual in rows
        )
    )


def safe_report(data, body):
    def integer(value):
        return type(value) is int and 0 <= value <= 100_000

    demand(
        type(body) is dict
        and set(body)
        == {"errors", "phase", "channels", "sizes", "sources", "projects", "curves"},
        "invalid fields",
    )
    demand(
        body["phase"]
        in ("load", "roles", "projects", "layout", "insights", "curves", "complete")
        and integer(body["channels"])
        and integer(body["errors"]),
        "invalid phase",
    )
    allowed = {p + "-" + pane for p in PROJECTS for pane in ("app", "proof", "spec")}
    for key, keys in {
        "projects": allowed,
        "sources": set(data.sources),
        "curves": {s + "/" + f for s in data.sources for f in data.fields},
    }.items():
        demand(
            isinstance(body[key], list)
            and len(body[key]) <= len(keys)
            and all(name in keys for name in body[key]),
            "invalid results",
        )
    demand(
        isinstance(body["sizes"], list)
        and len(body["sizes"]) <= (len(allowed) + 2) * len(VIEWPORTS),
        "invalid sizes",
    )
    for row in body["sizes"]:
        demand(
            isinstance(row, list)
            and len(row) == 6
            and row[0] in allowed | {"access", "insights"}
            and all(integer(n) for n in row[1:]),
            "invalid width",
        )
    return passed(data, body)


def browser(ua):
    result = {}
    for name, pattern in (
        ("Edge", "Edg/"),
        ("Firefox", "Firefox/"),
        ("Chrome", "Chrome/"),
        ("Safari", "Version/"),
    ):
        m = re.search(pattern + r"([0-9.]{1,32})", ua)
        if m:
            result = {"name": name, "version": m[1]}
            break
    os_name = next(
        (
            p
            for p in ("Android", "iPad", "iPhone", "Macintosh", "Linux", "Windows")
            if p in ua
        ),
        "unknown",
    )
    return {**result, "platform": os_name}


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def reply(self, code, payload=b"", mime="application/json", cookie=False):
        self.send_response(code)
        self.send_header("Content-Type", mime + "; charset=utf-8")
        self.send_header("Content-Length", str(len(payload)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("Referrer-Policy", "no-referrer")
        self.send_header("X-Content-Type-Options", "nosniff")
        self.send_header("Cross-Origin-Resource-Policy", "same-origin")
        self.send_header(
            "Content-Security-Policy",
            "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self';"
            " img-src data:; frame-src 'self'; frame-ancestors 'self'; base-uri 'none'; form-action 'none'",
        )
        if cookie:
            self.send_header(
                "Set-Cookie",
                self.server.cookie + "; HttpOnly; SameSite=Strict; Path=/; Max-Age=240",
            )
        self.end_headers()
        self.wfile.write(payload)

    def path_for(self):
        server = self.server
        if (
            self.headers.get_all("Host") != [server.host]
            or self.headers.get("Origin", server.origin) != server.origin
            or self.headers.get("Sec-Fetch-Site", "none") not in ("same-origin", "none")
        ):
            return None
        if self.path.startswith(server.prefix + "/"):
            return self.path[len(server.prefix) :]
        if server.cookie in self.headers.get("Cookie", "").split("; "):
            return self.path
        return None

    def do_GET(self):
        s = self.server
        path = self.path_for()
        if path == "/check" and self.path == s.prefix + "/check":
            return self.reply(200, HEADER, "text/html", True)
        if path == "/test.js":
            return self.reply(200, s.script, "text/javascript")
        if path == "/test.css":
            return self.reply(200, STYLE, "text/css")
        if path in s.snapshot.assets:
            mime, body = s.snapshot.assets[path]
            if path == "/delivery.js":
                body = s.delivery_script
            return self.reply(200, body, mime)
        return self.reply(404)

    def do_POST(self):
        path = self.path_for()
        s = self.server
        if (
            self.headers.get_all("Origin") != [s.origin]
            or self.headers.get_content_type() != "application/json"
            or self.headers.get("Transfer-Encoding")
            or path not in {*ACTIONS, "/result"}
        ):
            return self.reply(403)
        try:
            n = int(self.headers["Content-Length"])
            demand(0 < n <= 16384, "invalid request size")
            data = json.loads(self.rfile.read(n))
            if path in ACTIONS:
                if (
                    type(data) is dict
                    and set(data) == {"op"}
                    and data["op"] in ACTIONS[path]
                ):
                    return self.reply(200, s.snapshot.data[data["op"]])
                return self.reply(403)
            success = safe_report(s.snapshot, data)
        except (AttributeError, ValueError, KeyError, TypeError, RecursionError):
            return self.reply(400)
        with s.lock:
            if s.finished.is_set():
                return self.reply(409)
            s.report = {
                **s.snapshot.meta,
                "client": browser(self.headers.get("User-Agent", "")),
                "observations": data,
                "ok": success,
                "harness": digest(s.script),
                "replay_delivery_js": digest(s.delivery_script),
            }
            self.reply(200, encode({"ok": success}))
            s.finished.set()


class Local(http.server.ThreadingHTTPServer):
    def __init__(self, data, port=0):
        self.snapshot = data
        # Only after verifying the exact deployed bytes. The delivery iframe
        # runs under /<random>/, while its fetch explicitly omits cookies.
        # Resolve its API there without granting access to unscoped requests.
        script = data.assets["/delivery.js"][1]
        endpoint = b'fetch("/api/" + endpoint,'
        demand(script.count(endpoint) == 1, "unknown delivery API path")
        self.delivery_script = script.replace(endpoint, b'fetch("./api/" + endpoint,')
        self.prefix = "/" + secrets.token_hex(24)
        self.cookie = "matrix_" + secrets.token_hex(8) + "=" + secrets.token_hex(24)
        self.script = (ROOT / "tests/browser_matrix.js").read_bytes()
        self.finished = threading.Event()
        self.lock = threading.Lock()
        self.report = None
        super().__init__(("127.0.0.1", port), Handler)
        self.host = "127.0.0.1:" + str(self.server_port)
        self.origin = "http://" + self.host

    def get_request(self):
        conn, address = super().get_request()
        conn.settimeout(10)
        return conn, address


def main():
    os.umask(0o077)
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--source-port", type=int, default=17912)
    p.add_argument("--port", type=int, default=0)
    p.add_argument(
        "--out",
        type=Path,
        required=True,
        action="append",
        help="one new path per client; repeat for a shared snapshot",
    )
    p.add_argument("--timeout", type=int, default=90)
    options = p.parse_args()
    demand(
        len(options.out) <= 8
        and len(set(options.out)) == len(options.out)
        and all(not p.exists() and p.parent.is_dir() for p in options.out)
        and (options.port == 0 or 1024 <= options.port <= 65535)
        and 1 <= options.timeout <= 240,
        "expected a new path and short check",
    )
    data = Data(options.source_port)
    ok = True
    for path in options.out:
        ok = observe(data, options.port, path, options.timeout) and ok
    return 0 if ok else 1


def observe(data, port, path, timeout):
    with Local(data, port) as service:
        worker = threading.Thread(target=service.serve_forever, daemon=True)
        worker.start()
        print(service.origin + service.prefix + "/check", flush=True)
        try:
            demand(service.finished.wait(timeout), "check timed out")
        finally:
            service.shutdown()
            worker.join()
    with path.open("xb") as handle:
        handle.write(encode(service.report) + b"\n")
    return service.report["ok"]


if __name__ == "__main__":
    sys.exit(main())
