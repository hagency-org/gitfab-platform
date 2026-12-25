"""Exercise the actual worker with local fake Git and forge transports. No credentials."""

import io
import os
import subprocess
import sys
import tarfile
import tempfile
import unittest
from contextlib import ExitStack, contextmanager
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import job
from setup import sha

COMMIT = "b" * 40
BASE = "a" * 40
SPEC = sha(b"approved")
TAG = "v1.18.0"
HIDDEN = "https://workshop.internal.invalid"
REQUEST = "仅项目内部 @member:example.org\n\n```\n![示例](https://asset.invalid/img)"
REVIEW = "审查专用记录\n<img src='https://asset.invalid/img'>"
AGENT = {"role": "implementer", "private": "device-internal"}


def source():
    stream = io.BytesIO()
    with tarfile.open(fileobj=stream, mode="w:gz") as tar:
        info = tarfile.TarInfo("source/Dockerfile")
        info.size = 12
        tar.addfile(info, io.BytesIO(b"FROM scratch"))
    return stream.getvalue()


@contextmanager
def worker(
    project=1,
    *,
    backend="gitcode",
    production=True,
    round_no=0,
    request=REQUEST,
    reason=REVIEW,
):
    with ExitStack() as stack:
        directory = Path(stack.enter_context(tempfile.TemporaryDirectory()))
        work = directory / "project"
        work.mkdir()
        demo = f"DEMO-0{project}"
        contract = {
            "id": demo,
            "branch": "main",
            "backend": backend,
            "baseline": BASE,
            "prd_digest": sha(b"PRD"),
            "tests_digest": sha(b"frozen"),
        }
        run = {
            "id": "gf-" + "00000012" + "3" * 12,
            "project": contract,
            "round": round_no,
            "version": 19,
            "modules": [],
            "build": None,
            "spec": {"digest": SPEC},
            "input": {"request": request},
            "review": {
                "verdict": "approve",
                "reason": reason,
                "agent": {"role": "reviewer"},
            },
        }
        upstream = "https://" + backend + ".com/example/project"
        tag = TAG[:-1] + str(round_no)
        reports = {
            "passed": True,
            "agent": AGENT,
            "sha": COMMIT,
            "exit_code": 0,
            "cases_digest": contract["tests_digest"],
            "spec_digest": SPEC,
            "blackbox": {"ok": True},
            "project_ci": {"verified": True, "source_digest": sha(b"tree")},
        }
        ref = f"refs/tags/{tag}"
        tags = iter([b"", f"{COMMIT}\t{ref}\n".encode()])
        archive = source()
        calls, log = {}, []
        committed = False

        def git(op, *args):
            nonlocal committed
            if op == "commit":
                committed = True
            if op == "ls-remote":
                return next(tags)
            if op == "archive":
                return archive
            if op == "rev-parse":
                return (COMMIT if committed else BASE).encode()
            if op == "remote":
                return (upstream + ".git").encode()
            if op in {"diff", "add", "push", "commit"}:
                return b"patch"
            raise AssertionError(op)

        def forge(op, *args, **opts):
            log.append(op)
            if op in {"pull", "release"}:
                flag = "--body-file" if op == "pull" else "--notes-file"
                file = Path(args[args.index(flag) + 1])
                calls[op] = (file, file.read_text())
                return {"number": 3, "headSha": COMMIT, "url": upstream + "/" + op}
            if op == "branch":
                return {"sha": BASE}
            if op in {"checks", "review"}:
                return {
                    "number": 3,
                    "headSha": COMMIT,
                    "checks": "success",
                    "review": "approved",
                }
            raise AssertionError(op)

        state = {
            "HOME": directory,
            "CFG": {"public_url": HIDDEN},
            "LIVE": True,
            "PRODUCTION": production,
            "PROJECT": contract,
            "RUN": run,
            "ID": run["id"],
            "DEMO": demo,
            "BRANCH": "gitfab/" + run["id"],
            "BACKEND": backend,
            "TAG": tag,
            "OUT": directory,
            "WORK": work,
            "LOG": directory / "log",
            "CI_IMAGE": sha(b"ci"),
            "ROUND": round_no,
            "UPSTREAM": upstream,
            "git": git,
            "forge": forge,
        }
        stack.enter_context(patch.multiple(job, create=True, **state))
        stub = stack.enter_context
        stub(
            patch.dict(
                os.environ,
                {"GITFAB_OFFICE_TRANSPORT": "", "GITFAB_RUNNER_TRANSPORT": "dummy"},
            )
        )
        stub(patch.object(job, "checkout"))
        stub(patch.object(job, "approved_prd", return_value=b"PRD"))
        stub(patch.object(job, "validate_tree"))
        stub(
            patch.object(
                job, "adapter", return_value={"status": "implemented", "agent": AGENT}
            )
        )
        stub(patch.object(job.production, "snapshot"))
        stub(patch.object(job.production, "verify"))
        stub(patch.object(job.runner_link, "test_project", return_value=reports))
        stub(patch.object(job, "docker_test", return_value=reports))
        stub(patch.object(job, "materialize"))
        stub(patch.object(job.delivery_checks, "publish"))
        stub(patch.object(job.delivery_checks, "confirm", return_value={"status_id": 76}, create=True))
        if production and backend == "gitcode":
            native = {
                "pipeline_status": "passed",
                "run": {"workflow_id": "ci", "workflow_run_id": "run-1", "run_number": 1},
                "receipt_digest": sha(b"receipt"),
            }
            run["review"]["gitcode_check"] = native
            stub(patch.object(job, "gitcode_confirm", return_value=native))
        stub(patch.object(job.delivery_checks, "validate", return_value="success"))
        stub(patch.object(job, "checked_merge", return_value={"verified": True}))
        for n in range(round_no):
            for prefix, suffix in (
                ("tests", "json"),
                ("review", "json"),
                ("changes", "diff"),
                ("comparison", "json"),
            ):
                job.write(directory / f"{prefix}-{n}.{suffix}", b"prior")
        job.write(directory / f"review-{round_no}.json", run["review"])
        yield SimpleNamespace(
            root=directory, calls=calls, run=run, tag=tag, archive=archive, log=log
        )


def build(w):
    w.run["build"] = job.execute()
    return w.run["build"]


class Pull(unittest.TestCase):
    def test_both_backends_and_revisions(self):
        for p in range(1, 6):
            for n in (0, 1, 2):
                with (
                    self.subTest(p=p, n=n),
                    worker(
                        p, backend="github" if p in (2, 4, 5) else "gitcode", round_no=n
                    ) as w,
                ):
                    b = build(w)
                    self.assertTrue(b["report"].startswith(HIDDEN + "/api/artifact?"))
                    body = w.calls["pull"][1]
                    for required in (
                        COMMIT,
                        SPEC,
                        b["report_digest"],
                        f"DEMO-0{p}",
                        f"第 {n + 1} 轮",
                    ):
                        self.assertIn(required, body)
                    for private in (
                        HIDDEN,
                        "/api/",
                        "@member:",
                        "device-internal",
                        REQUEST,
                        REVIEW,
                    ):
                        self.assertNotIn(private, body)
                    self.assertEqual(w.log, ["pull", "checks", "review"])


class Release(unittest.TestCase):
    def test_changes_in_private_text_do_not_change_public_notes(self):
        for production in (False, True):
            for p in range(1, 6):
                notes = []
                for request, reason in ((REQUEST, REVIEW), ("替代文本", "内部意见")):
                    with (
                        self.subTest(p=p, production=production),
                        worker(
                            p,
                            backend="gitcode" if p in (1, 3) else "github",
                            production=production,
                            request=request,
                            reason=reason,
                        ) as w,
                    ):
                        b = build(w)
                        job.release()
                        path, text = w.calls["release"]
                        self.assertNotEqual(path, w.root / "release.md")
                        for value in (
                            request,
                            reason,
                            "asset.invalid",
                            "@member:",
                            HIDDEN,
                            "device-internal",
                            "install.sh",
                            "internal.invalid",
                        ):
                            self.assertNotIn(value, text)
                        for value in (
                            w.tag,
                            COMMIT,
                            SPEC,
                            b["report_digest"],
                            f"DEMO-0{p}",
                        ):
                            self.assertIn(value, text)
                        notes.append(text)
                self.assertEqual(len(set(notes)), 1)

    def test_invalid_metadata_does_not_reach_the_transport(self):
        for field, bad in (
            ("DEMO", "DEMO-01\nnot public"),
            ("TAG", TAG + " $(echo bad)"),
            ("TAG", "v2.0.0"),
            ("TAG", "v1.18.2"),
            ("TAG", "v1.19.0"),
            ("ROUND", True),
        ):
            with self.subTest(field=field, bad=bad), worker() as w:
                build(w)
                with patch.object(job, field, bad), self.assertRaises(ValueError):
                    job.release()
                self.assertNotIn("release", w.calls)
        for value in ("sha256:abc", SPEC + "\n", SPEC + " @member:other", SPEC.upper()):
            with worker() as w:
                w.run["spec"]["digest"] = value
                with self.assertRaises(ValueError):
                    build(w)
                self.assertNotIn("pull", w.calls)

    def test_no_publish_after_review_or_file_change(self):
        for field in ("review-0.json", "changes-0.diff", "tests-0.json"):
            with worker() as w:
                build(w)
                (w.root / field).write_bytes(b"{}")
                with self.assertRaises(ValueError):
                    job.release()
                self.assertNotIn("release", w.calls)


class Handoff(unittest.TestCase):
    def test_internal_notes_and_integrity(self):
        with worker(round_no=1) as w:
            b = build(w)
            rel = job.release()
            doc = (w.root / "release.md").read_text()
            for value in (
                "我做了什么",
                COMMIT,
                SPEC,
                w.tag,
                b["report_digest"],
                "tests-1.json",
                "changes-1.diff",
                "review-1.json",
                "install.sh",
                "release.tar.gz",
                rel["archive_digest"],
                "/health",
                "/version",
                "第 2 轮",
            ):
                self.assertIn(value, doc)
            for value in (REQUEST, REVIEW):
                for line in value.splitlines():
                    if line:
                        self.assertIn("\n    " + line + "\n", doc)
                        self.assertNotIn("\n" + line + "\n", doc)
            for name in (
                "release.md",
                "install.sh",
                "release.tar.gz",
                "integration.json",
            ):
                self.assertEqual(sha((w.root / name).read_bytes()), rel["files"][name])
            self.assertNotEqual(w.calls["release"][1], doc)
            self.assertEqual(rel["archive_digest"], sha(w.archive))


class Install(unittest.TestCase):
    def test_bootstrap_can_fetch_locked_dependencies_before_offline_compilation(self):
        for n in range(1, 6):
            with self.subTest(n=n), worker(n) as w:
                build(w)
                job.release()
                text = (job.REPO / "demos" / job.DEMO / "Dockerfile").read_text()
                prefix, app = text.split("COPY src ./src", 1)
                self.assertIn("RUN --network=none ", app)
                self.assertIn("cargo build --release --locked --offline", app)
                if n > 1:
                    self.assertIn("cargo metadata --locked", prefix)
                    self.assertNotIn("RUN --network=none", prefix)
                    for body in [
                        w.calls["release"][1],
                        (w.root / "install.sh").read_text(),
                    ]:
                        self.assertNotIn("docker build --network=none", body)
                    self.assertIn("Cargo.lock", w.calls["release"][1])

    def test_linux_instructions_and_offline_verification(self):
        with worker() as w:
            build(w)
            job.release()
            notes = w.calls["release"][1]
            for needle in (
                "docker build",
                "docker run",
                "GITFAB_RELEASE=" + w.tag,
                "GITFAB_COMMIT=" + COMMIT,
                "127.0.0.1:8080:8080",
                "/health",
                "/version",
            ):
                self.assertIn(needle, notes)
            # This local stub records the container command boundary without accessing a daemon.
            docker = w.root / "docker"
            docker.write_text(
                '#!/bin/sh\nprintf "%s\\n" "$*" >> "$LOG"\n'
                'if [ "$1" = build ]; then exit "$BUILD_RC"; fi\n'
            )
            docker.chmod(0o700)
            record = w.root / "calls"

            def install(port, build_rc=0):
                record.write_text("")
                proc = subprocess.run(
                    [w.root / "install.sh"],
                    env={
                        "PORT": port,
                        "BUILD_RC": str(build_rc),
                        "LOG": str(record),
                        "PATH": str(w.root) + ":/usr/bin:/bin",
                        "TMPDIR": str(w.root),
                    },
                    capture_output=True,
                    timeout=15,
                    check=False,
                )
                return proc.returncode, record.read_text().splitlines()

            for bad in (
                "0",
                "-1",
                "65536",
                "65536000000000000000",
                "8080:9090",
                "8000/udp",
                " 8080",
                "19\n",
            ):
                status, lines = install(bad)
                self.assertNotEqual(status, 0, bad)
                self.assertFalse(lines)
            for port in ("", "19180", "65535"):
                status, lines = install(port)
                self.assertEqual(status, 0)
                self.assertEqual(len(lines), 2)
                self.assertIn("GITFAB_RELEASE=" + w.tag, lines[0])
                self.assertIn("GITFAB_COMMIT=" + COMMIT, lines[0])
                self.assertIn("127.0.0.1:" + (port or "8080") + ":8080", lines[1])
            status, lines = install("8888", 1)
            self.assertNotEqual(status, 0)
            self.assertEqual(len(lines), 1)
            (w.root / "release.tar.gz").write_bytes(b"corrupt")
            status, lines = install("8080")
            self.assertNotEqual(status, 0)
            self.assertFalse(lines)


if __name__ == "__main__":
    unittest.main()
