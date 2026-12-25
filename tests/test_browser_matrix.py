"""Offline contracts for the disposable cross-browser harness."""

import http.client
import json
import threading
import unittest
from pathlib import Path

import browser_matrix as b


def fixture():
    projects, states = [], []
    for i, code in enumerate(b.PROJECTS):
        release = {
            "tag": f"v1.0.{i}",
            "sha": str(i) * 40,
            "image": b.digest(code.encode()),
        }
        projects.append({"id": code, "base": release})
        states.append({"id": code, **release, "state": "matched"})
    return {
        "board": {
            "ok": True,
            "board": {"signature": b.digest(b"snapshot"), "projects": projects},
        },
        "status": {"ok": True, "items": states},
        "open": {
            "ok": True,
            "data": {"digest": b.digest(b"metrics")},
            "draft": {
                "digest": b.digest(b"draft"),
                "plan": {"sources": [{"id": "example"}], "fields": ["stars", "forks"]},
            },
        },
    }


def deployed_bytes(path):
    # Model the portal response, independently of the comparison logic.
    ui = b.ROOT / "ui"
    raw = (ui / b.ASSETS[path]).read_bytes()
    if path == "/":
        header = (ui / "delivery/header.html").read_bytes()
        return raw.replace(
            b"<!--workshop-header-->",
            header.replace(b'data-section="delivery"', b'aria-current="page"'),
        )
    if path == "/delivery.js":
        return (ui / "delivery/shared.js").read_bytes() + b"\n" + raw
    if path == "/insights":
        return raw.replace(b"<!--workshop-link-->", '<a href="/">软件工坊</a>'.encode())
    return raw


def data(inputs=None, override=None):
    values = inputs or fixture()

    def read(path, op):
        if op is None:
            if override and path in override:
                return override[path]
            return deployed_bytes(path)
        return b.encode(values[op])

    return b.Data(17912, read)


def checked():
    projects = [
        code + "-" + pane for code in b.PROJECTS for pane in ("app", "proof", "spec")
    ]
    return {
        "errors": 0,
        "phase": "complete",
        "channels": 1,
        "sizes": [
            [key, width, width - 17, width - 17, height, height]
            for key in ["access", "insights", *projects]
            for width, height in b.VIEWPORTS.items()
        ],
        "projects": projects,
        "sources": ["example"],
        "curves": ["example/stars", "example/forks"],
    }


class Source(unittest.TestCase):
    def test_rejects_nonlocal_inputs_and_unmatched_projects(self):
        snapshot = data()
        for path in ("/", "/delivery.js", "/insights"):
            expected = deployed_bytes(path)
            self.assertEqual(snapshot.assets[path][1], expected)
            self.assertEqual(snapshot.meta["fingerprints"][path], b.digest(expected))
            for wrong in [
                (b.ROOT / "ui" / b.ASSETS[path]).read_bytes(),
                expected + b"!",
            ]:
                with (
                    self.subTest(path=path, size=len(wrong)),
                    self.assertRaisesRegex(ValueError, "different deployed asset"),
                ):
                    data(override={path: wrong})

        for port in (
            -1,
            True,
            "https://example.invalid",
            "127.0.0.1:17912",
            "http://operator@localhost/",
        ):
            with self.assertRaises(ValueError):
                b.Data(port)
        with self.assertRaises(ValueError):
            b.Data(17912, lambda *_: b"stale")
        for key in ("image", "tag", "sha", "id", "state"):
            d = fixture()
            d["status"]["items"][1][key] = "unknown"
            with self.assertRaises(ValueError):
                data(d)
        d = data()
        self.assertEqual(set(d.data), {"board", "status", "open"})
        self.assertEqual(len(d.meta["fingerprints"]), 11)
        for op in ("activate", "publish", "approve", "write", "draft"):
            with self.assertRaises(ValueError):
                d.read("/api/insights", op)


class Isolation(unittest.TestCase):
    def test_only_same_origin_session_may_read_the_frozen_inputs(self):
        with b.Local(data()) as server:
            raw = deployed_bytes("/delivery.js")
            self.assertEqual(server.snapshot.assets["/delivery.js"][1], raw)
            self.assertIn(b'credentials: "omit"', server.delivery_script)
            self.assertIn(b'fetch("./api/" + endpoint,', server.delivery_script)
            self.assertEqual(
                server.delivery_script.replace(b'fetch("./api/', b'fetch("/api/'), raw
            )
            thread = threading.Thread(target=server.serve_forever)
            thread.start()
            try:

                def ask(path, body=None, **extra):
                    client = http.client.HTTPConnection(server.host, timeout=3)
                    headers = {
                        "Content-Type": "application/json",
                        "Origin": server.origin,
                        **extra,
                    }
                    try:
                        client.request(
                            "POST" if body else "GET",
                            path,
                            b.encode(body) if body else None,
                            headers,
                        )
                        response = client.getresponse()
                        response.read()
                        return response.status
                    finally:
                        client.close()

                self.assertEqual(ask(server.prefix + "/check"), 200)
                self.assertEqual(ask(server.prefix + "/check", Host="wrong"), 404)
                self.assertEqual(ask("/insights"), 404)
                self.assertEqual(ask("/insights", Cookie=server.cookie), 200)
                self.assertEqual(ask(server.prefix + "/../etc/passwords"), 404)
                api = server.prefix + "/api/delivery"
                self.assertEqual(ask(api, {"op": "status"}), 200)
                self.assertEqual(ask(api, {"op": "board", "extra": 1}), 403)
                self.assertEqual(ask("/api/delivery", {"op": "status"}), 403)
                self.assertEqual(
                    ask(api, {"op": "status"}, Origin="https://example.invalid"), 403
                )
                self.assertEqual(
                    ask(api, {"op": "status"}, **{"Sec-Fetch-Site": "cross-site"}), 403
                )
                for op in (
                    "create",
                    "activate",
                    "publish",
                    "approve",
                    "write",
                    "draft",
                    "spec",
                    "claim",
                ):
                    self.assertEqual(
                        ask("/api/insights", {"op": op}, Cookie=server.cookie), 403
                    )
                    self.assertEqual(ask(api, {"op": op}), 403)
                self.assertFalse(server.finished.is_set())
                self.assertEqual(ask("/result", checked(), Cookie=server.cookie), 200)
                self.assertEqual(ask("/result", checked(), Cookie=server.cookie), 409)
                self.assertTrue(server.report["ok"])
            finally:
                server.shutdown()
                thread.join()


class Views(unittest.TestCase):
    def test_incomplete_and_duplicate_views_do_not_pass(self):
        context = data()
        self.assertTrue(b.safe_report(context, checked()))
        for key in ("projects", "curves", "sources", "sizes"):
            result = checked()
            result[key].pop()
            self.assertFalse(b.safe_report(context, result))
        result = checked()
        self.assertEqual(len(result["sizes"]), 102)
        for view in ["access", "insights", *result["projects"]]:
            self.assertIn([view, 1920, 1903, 1903, 1080, 1080], result["sizes"])
            self.assertIn([view, 1366, 1349, 1349, 768, 768], result["sizes"])
        result["sizes"][0][3] += 10
        self.assertFalse(b.safe_report(context, result))
        result = checked()
        result["sizes"][0][-1] += 10
        self.assertFalse(b.safe_report(context, result))
        result = checked()
        result["sizes"][1][4:] = [1080, 1080]
        self.assertFalse(b.safe_report(context, result))
        result = checked()
        result["curves"][1] = result["curves"][0]
        self.assertFalse(b.safe_report(context, result))
        result = checked()
        result["errors"] = 1
        self.assertFalse(b.safe_report(context, result))
        result = checked()
        result["phase"] = "layout"
        self.assertFalse(b.safe_report(context, result))


class Report(unittest.TestCase):
    def test_no_raw_environment_or_arbitrary_strings_enter_reports(self):
        context = data()
        for bad in (
            {"reason": "secret"},
            {"password": "x"},
            {"sizes": [["user", 320, 320, 320]]},
            {"sources": ["unapproved"]},
            {"channels": True},
        ):
            with self.assertRaises(ValueError):
                b.safe_report(context, {**checked(), **bad})
        client = b.browser("Macintosh Chrome/150.0 Edg/150.17 private")
        self.assertEqual(
            client, {"platform": "Macintosh", "name": "Edge", "version": "150.17"}
        )
        self.assertFalse(context.meta["physicalTouch"])
        self.assertNotIn(str(Path.home()), json.dumps(context.meta))


class Host(unittest.TestCase):
    def test_only_distinct_fully_rendered_fixture_counts(self):
        from browser_host import hosted_safari, sample, summary

        for host, environment in (
            ("Macintosh", {}),
            (
                "Macintosh",
                {"GITHUB_ACTIONS": "true", "RUNNER_ENVIRONMENT": "self-hosted"},
            ),
            (
                "Windows",
                {"GITHUB_ACTIONS": "true", "RUNNER_ENVIRONMENT": "github-hosted"},
            ),
        ):
            self.assertFalse(hosted_safari(host, environment))
        self.assertTrue(
            hosted_safari(
                "Macintosh",
                {"GITHUB_ACTIONS": "true", "RUNNER_ENVIRONMENT": "github-hosted"},
            )
        )

        snapshot = sample()
        obs = checked()
        obs["sources"] = snapshot.sources
        obs["curves"] = [
            f"{source}/{field}"
            for source in snapshot.sources
            for field in snapshot.fields
        ]
        result = {
            **snapshot.meta,
            "ok": True,
            "observations": obs,
            "client": {"platform": "Windows", "name": "Edge", "version": "130"},
        }
        counts = summary(snapshot, result, "Edge", "Windows")
        self.assertEqual(counts["scope"], "synthetic-host-layout")
        self.assertEqual(
            (counts["sizes"], counts["projects"], counts["curves"]), (102, 15, 24)
        )
        self.assertFalse(counts["physicalTouch"])
        for case in (
            None,
            {**result, "ok": False},
            {**result, "scope": "loopback-read-only-snapshot"},
            {**result, "observations": {**obs, "errors": 1}},
            {**result, "observations": {**obs, "curves": obs["curves"][:-1]}},
            {**result, "observations": {**obs, "sizes": obs["sizes"][:-1]}},
        ):
            with self.assertRaises(ValueError):
                summary(snapshot, case, "Edge", "Windows")
        for name, host in (("Chrome", "Windows"), ("Edge", "Linux")):
            with self.assertRaises(ValueError):
                summary(snapshot, result, name, host)


if __name__ == "__main__":
    unittest.main()
