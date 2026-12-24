"""Exercise the production link without any Git host credentials, network or writable shared state."""

import copy
import json
import os
import sqlite3
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest.mock import patch

from test_production import IMAGE, SPEC, Checkout, pin, sources

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "acceptance" / "lib"))
import container_check as blackbox
import courier
import increment
import increment_gate
import job
import linux_worker
import room_jobs
import runner_link as link
from order_checks import OrderError
from setup import fixture_digest, sha

import production

ID = "gf-" + "9" * 20


class Worker(Checkout):
    def setUp(self):
        super().setUp()
        self.project.update(
            tests_digest=fixture_digest(ROOT / "acceptance/fixtures/DEMO-01"),
            port=19101,
        )
        self.request = {
            "id": ID,
            "project": self.project,
            "round": 0,
            "spec": {"digest": SPEC},
        }
        self.config = {
            "projects": [self.project],
            "image": IMAGE,
            "platform": "linux/amd64",
        }
        self.message = link.binding(self.request, "test", self.sha, IMAGE)
        self.message["candidate"] = link.candidate(self.root, self.sha, self.request)
        self.message["control"] = link.baseline_objects(self.root, self.project)

    def reconstruct(self, data):
        with tempfile.TemporaryDirectory() as folder:
            return link.checked_tree(folder, data, self.sha, self.project)


class Source(Worker):
    def test_git_source_round_trip_in_disposable_database(self):
        self.assertEqual(
            self.reconstruct(self.message["candidate"]),
            production.snapshot(self.root, self.sha),
        )
        for name, body in (
            ("src/main.rs", b"changed"),
            ("../outside", b"no"),
            ("tests/delivery.rs", b"new"),
        ):
            data = copy.deepcopy(self.message["candidate"])
            data["files"][name] = link.b64(body)
            with self.assertRaises(ValueError):
                self.reconstruct(data)
        for field in ("parent", "commit"):
            data = copy.deepcopy(self.message["candidate"])
            data[field] = "3" * 40
            with self.assertRaises(ValueError):
                self.reconstruct(data)

    def test_reject_protocol_drift(self):
        self.assertEqual(link.check_request(self.message, self.config), self.project)
        for k, v in (
            ("image", sha(b"other")),
            ("project", "DEMO-02"),
            ("repo", "team/foreign"),
            ("contract", "drift"),
            ("op", "command"),
            ("shell", "date"),
            ("id", "../out"),
            ("round", 3),
            ("round", True),
            ("sha", self.baseline),
        ):
            with self.subTest(k=k), self.assertRaises(ValueError):
                link.check_request({**self.message, k: v}, self.config)
        for raw in (b'{"key":"a","key":"b"}', b'{"tree":{"x":1,"x":2}}', b""):
            with self.assertRaises(ValueError):
                link.strict(raw)
        with self.assertRaises(ValueError):
            link.unpack(link.b64(b"two bytes"), 2)

    def test_non_root_mount_keeps_original_permissions_and_bytes(self):
        original = self.root / "protected"
        original.mkdir(mode=0o700)
        (original / "sample.md").write_text("# Hi")
        (original / "sample.md").chmod(0o600)
        with tempfile.TemporaryDirectory() as tmp:
            mount = blackbox.cli_mount(original, tmp)
            self.assertEqual((mount / "sample.md").read_bytes(), b"# Hi")
            self.assertEqual((mount / "sample.md").stat().st_mode & 0o777, 0o444)
            self.assertEqual(mount.stat().st_mode & 0o777, 0o755)
            self.assertEqual((original / "sample.md").stat().st_mode & 0o777, 0o600)
            (original / "secret").symlink_to(self.root / "PRD.md")
            with tempfile.TemporaryDirectory() as tmp2, self.assertRaises(ValueError):
                blackbox.cli_mount(original, tmp2)


class Execution(Worker):
    def test_result_bound_to_exact_commit_and_input_files(self):
        ok = {
            "sha": self.sha,
            "spec_digest": SPEC,
            "cases_digest": self.project["tests_digest"],
            "platform": "linux/amd64",
            "project_ci": self.receipt(),
            "tested_image": sha(b"service"),
            "blackbox": {"ok": True},
            "passed": True,
            "exit_code": 0,
        }

        def read():
            return link.test_project(self.root, self.sha, self.request, IMAGE)

        with patch.object(link, "exchange", return_value=ok):
            self.assertEqual(read(), ok)
            for k, v in (
                ("exit_code", 1),
                ("spec_digest", sha(b"stale")),
                ("blackbox", {"ok": False}),
            ):
                with (
                    patch.object(link, "exchange", return_value={**ok, k: v}),
                    self.assertRaises(ValueError),
                ):
                    read()
            ok["project_ci"]["source_digest"] = sha(b"wrong source")
            with self.assertRaises(ValueError):
                read()

    def test_runner_persists_combined_verdict_only(self):
        files = production.snapshot(self.root, self.sha)
        log = b"ok"
        ci = self.receipt()
        stage, _ = linux_worker.load_state(self.root, self.message, self.project)
        for suite, black in (
            (True, False),
            (False, True),
            (False, False),
            (True, True),
        ):
            report = {
                "machine": "x86_64",
                "image_platform": "linux/amd64",
                "passed": black,
                "exit_code": 0,
                "blackbox": {"ok": black},
                "sha": self.sha,
                "spec_digest": SPEC,
                "tested_image": sha(b"build"),
                "cases_digest": self.project["tests_digest"],
            }
            project_ci = dict(ci, verified=suite, log_digest=sha(log))
            with (
                patch.object(job, "docker_test", return_value=report),
                patch.object(job, "LOG", self.root / "run.log", create=True),
                patch.object(
                    linux_worker.project_ci, "execute", return_value=(project_ci, log)
                ),
            ):
                tests = linux_worker.run_test(
                    self.root, self.message, self.project, self.config, stage
                )
            self.assertIs(tests["passed"], suite and black)
            state = json.loads((stage / "state.json").read_bytes())
            self.assertIs(state["passed"], suite and black)
            self.assertEqual(
                state["source"], production.fingerprint(files, protected_only=False)
            )

    def test_timeout_or_wrong_packet_does_not_succeed(self):
        env = {"GITFAB_RUNNER_TRANSPORT": "/path/to/transport"}
        with (
            patch.dict(os.environ, env),
            patch.object(link, "transport", return_value={"request": "wrong"}),
            self.assertRaises(ValueError),
        ):
            link.exchange(self.message)
        with (
            patch.dict(os.environ, env),
            patch.object(
                link, "transport", side_effect=subprocess.TimeoutExpired("ssh", 5)
            ),
            self.assertRaises(subprocess.TimeoutExpired),
        ):
            link.exchange(self.message)


class Deploy(Worker):
    def test_cannot_deploy_without_a_successful_bound_round(self):
        folder, _ = linux_worker.load_state(self.root, self.message, self.project)
        deploy = {**self.message, "op": "deploy"}
        with self.assertRaises(ValueError):
            linux_worker.load_state(self.root, deploy, self.project)
        state = {k: v for k, v in self.message.items() if k not in ("op", "candidate")}
        state.update(parent=self.baseline, passed=True)
        job.write(folder / "state.json", state)
        self.assertEqual(
            linux_worker.load_state(self.root, deploy, self.project)[1], state
        )
        for key, val in (
            ("sha", "f" * 40),
            ("round", 1),
            ("contract", sha(b"wrong")),
            ("spec", sha(b"wrong")),
        ):
            with self.assertRaises(ValueError):
                linux_worker.load_state(self.root, {**deploy, key: val}, self.project)
        for num in (1, 2):
            with self.assertRaises(ValueError):
                linux_worker.load_state(
                    self.root, {**self.message, "round": num}, self.project
                )
        job.write(folder / "state.json", {**state, "passed": False})
        with self.assertRaises(ValueError):
            linux_worker.load_state(self.root, deploy, self.project)

    def test_receipt_and_rollback_chain(self):
        doc = "DEMO-01-v1.2.3.spdx.json"
        request = {
            "op": "deploy",
            "id": ID,
            "repo": "t/p",
            "project": "DEMO-01",
            "backend": "github",
            "sha": self.sha,
            "tested_image": IMAGE,
        }
        deployment = {
            "receipt_id": "r",
            "image": IMAGE,
            "sha": self.sha,
            "tag": "v1.2.3",
            "sbom_digest": sha(b"inventory"),
        }
        receipt = {
            "project_id": "DEMO-01",
            "repo_ref": "t/p",
            "git_backend": "github",
            "task_id": ID,
            "release_id": "r",
            "commit_sha": self.sha,
            "tag": "v1.2.3",
            "image_digest": IMAGE,
            "sbom_ref": "sbom/" + doc,
            "sbom_digest": sha(b"inventory"),
            "healthcheck": {
                "git_sha": self.sha,
                "version": "v1.2.3",
                "result": "passed",
                "exit_code": 0,
            },
        }

        def receive(req, r, prefix=""):
            files = {
                prefix + "receipt.json": link.b64(link.encode(r)),
                prefix + doc: link.b64(b"inventory"),
                prefix + doc + ".sig": link.b64(b"test bytes"),
                prefix + doc + ".sha256": link.b64(b"checksum"),
            }
            return link.restore_evidence(
                self.root, req, {"deployment": deployment, "artifacts": files}
            )

        self.assertEqual(receive(request, receipt), deployment)
        for k, v in (
            ("task_id", "other"),
            ("commit_sha", self.baseline),
            ("sbom_ref", "../other"),
            ("release_id", "x"),
            ("image_digest", sha(b"other")),
        ):
            with self.assertRaises(ValueError):
                receive(request, {**receipt, k: v})
        rollback = {
            **request,
            "op": "rollback",
            "receipt_id": "latest",
            "previous": "v1.2.3",
        }
        receipt["rollback"] = {"result": "passed", "from_release_id": "latest"}
        self.assertEqual(receive(rollback, receipt, "rollback-"), deployment)
        with self.assertRaises(ValueError):
            receive({**rollback, "receipt_id": "stale"}, receipt, "rollback-")


class Queue(Worker):
    def setUp(self):
        super().setUp()
        members = {"implementer": "@impl:t", "reviewer": "@review:t"}
        self.config.update(
            mode="live",
            owner="@user:t",
            hagency={
                "base": "https://team.example",
                "space": "!space:t",
                "project": "prj_x",
                "coordinator": "@bot:t",
                "agents": members,
            },
            timeout_secs=120,
            registry="127.0.0.1:15000/example",
            public_url="http://127.0.0.1:17900",
        )
        self.request.update(
            mode="live",
            input={
                "sender": "@user:t",
                "root": "$start",
                "room": "!room:t",
                "matrix": True,
                "project": "DEMO-01",
            },
            order={"ui": False, "agents": members},
            stage="executing",
            version=4,
        )
        p = self.project["production"]
        self.request["spec"].update(
            approved_by="@user:t",
            approval_event="$ok",
            revision=1,
            body=p["proposal_digest"]
            + " "
            + p["protected_digest"]
            + " "
            + increment_gate.digest("DEMO-01")
            + "\n- 实现 @impl:t\n- 审查 @review:t\n- 服务基线 main",
        )
        self.request["id"] = "gf-" + sha(link.encode([True, "!room:t", "$start"]))[7:27]
        self.request["spec"]["digest"] = sha(
            link.encode(
                [self.request["id"], self.project, 1, self.request["spec"]["body"]]
            )
        )
        ci = patch.dict(os.environ, GITFAB_PROJECT_CI_IMAGE=IMAGE)
        ci.start()
        self.addCleanup(ci.stop)
        (self.root / "keys").mkdir()
        for name in ("runner", "workshop"):
            (self.root / "keys" / (name + ".pub")).write_text(
                link.b64(name[0].encode() * 32)
            )
        self.offer = {
            "schema": courier.VERSION,
            "run": self.request,
            "config": sha(link.encode(courier.node_scope(self.root, self.config))),
            "expires": int(time.time()) + 120,
            "nonce": "1" * 40,
        }
        conn = sqlite3.connect(self.root / "workshop.sqlite")
        self.addCleanup(conn.close)
        conn.execute("create table runs(id text,snapshot text)")
        conn.execute(
            "insert into runs values (?,?)",
            (self.request["id"], json.dumps(self.request)),
        )
        conn.commit()
        (self.root / "dispatch").mkdir()
        courier.atomic(self.root / "dispatch/current.json", link.encode(self.offer))
        courier.atomic(self.root / "config.json", link.encode(self.config))
        self.ref = courier.ticket(self.offer)

    def endpoint(self, op, **data):
        return courier.coordinator(
            self.root, self.root, dict(schema=courier.VERSION, op=op, **data)
        )

    def test_project_scoped_transport_and_exclusive_compatibility(self):
        folder = self.root / "dispatch"
        path = folder / "current-DEMO-01.json"
        (folder / "current.json").rename(path)
        self.assertEqual(self.endpoint("fetch"), {"idle": True})
        self.assertEqual(self.endpoint("fetch", project="DEMO-02"), {"idle": True})
        self.assertEqual(self.endpoint("fetch", project="DEMO-01")["offer"], self.offer)
        self.assertEqual(self.endpoint("validate", project="DEMO-01", ticket=self.ref)["ticket"], self.ref)
        for bad in ("../DEMO-01", "", "DEMO-06", 1, True):
            with self.assertRaises(ValueError):
                self.endpoint("fetch", project=bad)
        courier.atomic(folder / "current-DEMO-02.json", link.encode(self.offer))
        for op in ("validate", "finish", "agent"):
            with self.assertRaises(ValueError):
                self.endpoint(op, project="DEMO-02", ticket=self.ref)
        self.assertEqual(list(folder.glob("*.answer")), [])
        for service in ("job", "delivery", "linux"):
            with link.project_lease(self.root, service, "DEMO-01"):
                with link.project_lease(self.root, service, "DEMO-02"):
                    with self.assertRaises(BlockingIOError):
                        with link.project_lease(self.root, service, "DEMO-01"):
                            self.fail("same project reentered")
                    with self.assertRaises(BlockingIOError):
                        with link.project_lease(self.root, service, None):
                            self.fail("unscoped worker overlapped")
            with link.project_lease(self.root, service, None):
                with self.assertRaises(BlockingIOError):
                    with link.project_lease(self.root, service, "DEMO-01"):
                        self.fail("scoped worker overlapped a legacy operation")

    def approved_split(self):
        destination = "!review:t"
        config = copy.deepcopy(self.config)
        request = copy.deepcopy(self.request)
        config["hagency"]["review_room"] = request["order"]["review_room"] = destination
        spec = request["spec"]
        spec["body"] = spec["body"].replace(
            "\n- 服务基线 ",
            f"\n- 独立审查频道 {sha(link.encode(destination))}\n- 服务基线 ",
        )
        spec["digest"] = sha(link.encode([request["id"], self.project, 1, spec["body"]]))
        return config, request

    def test_split_review_route_must_match_the_approved_spec(self):
        config, request = self.approved_split()
        courier.validate(config, request)
        with self.assertRaises(ValueError):
            courier.validate(config, {**request, "spec": self.request["spec"]})
        for wrong in ("!another:t", "!space:t", "!room:t", "", None):
            with self.subTest(room=wrong), self.assertRaises(ValueError):
                altered = copy.deepcopy(request)
                altered_config = copy.deepcopy(config)
                altered["order"]["review_room"] = wrong
                altered_config["hagency"]["review_room"] = wrong
                courier.validate(altered_config, altered)
        # Moving both the worker and the order must not allow a different reviewer either.
        config["hagency"]["agents"]["reviewer"] = "@other:t"
        request["order"]["agents"]["reviewer"] = "@other:t"
        with self.assertRaises(ValueError):
            courier.validate(config, request)

    def test_release_requires_implementation_and_review_in_their_approved_rooms(self):
        config, request = self.approved_split()
        destination = request["order"]["review_room"]
        shared = dict(
            checks="success", platform_review="approved", sha="a" * 40, report_digest=sha(b"r")
        )
        request["build"] = dict(
            **shared, tests_passed=True, agent={"room": {"mxid": "@impl:t", "room": "!room:t"}}
        )
        request["review"] = dict(
            **shared,
            verdict="approve",
            spec_digest=request["spec"]["digest"],
            agent={"room": {"mxid": "@review:t", "room": destination}},
        )
        for stage in ("releasing", "deploying", "rolling_back", "restoring"):
            request["stage"] = stage
            courier.validate(config, request)
            for side, room in (("review", "!room:t"), ("build", destination)):
                with self.subTest(stage=stage, side=side), self.assertRaises(ValueError):
                    wrong = copy.deepcopy(request)
                    wrong[side]["agent"]["room"]["room"] = room
                    courier.validate(config, wrong)

    def test_linux_delivery_requires_the_exact_review_before_dispatch(self):
        config, request = self.approved_split()
        project = request["project"]
        project["backend"] = "gitcode"
        project["production"]["schema"] = production.GITCODE_LINUX
        config["projects"] = [project]
        spec = request["spec"]
        spec["digest"] = sha(link.encode([request["id"], project, 1, spec["body"]]))
        shared = dict(checks="none", platform_review="none", sha="a" * 40, report_digest=sha(b"r"))
        request["build"] = dict(
            **shared, tests_passed=True, branch="gitfab/task",
            pr="https://gitcode.com/team/demo/merge_requests/42",
            agent={"room": {"mxid": "@impl:t", "room": "!room:t"}},
        )
        request["review"] = dict(
            **shared, verdict="approve", spec_digest=spec["digest"],
            agent={"room": {"mxid": "@review:t", "room": "!review:t"}},
            gitcode_check=dict(
                schema="gitfab.gitcode-linux.v1", repo="team/demo", number=42,
                base="main", head="gitfab/task", head_sha=shared["sha"], tree="b" * 40,
                receipt_digest=sha(b"linux"), review="none", phase="open",
            ),
        )
        for stage in ("releasing", "deploying", "rolling_back", "restoring"):
            request["stage"] = stage
            courier.validate(config, request)
            for key, value in (
                ("schema", "gitfab.gitcode-check.v1"), ("repo", "other/demo"), ("number", 1),
                ("base", "next"), ("head", "new"), ("head_sha", "c" * 40), ("tree", ""),
                ("receipt_digest", None), ("review", "approved"), ("phase", "merged"),
            ):
                with self.subTest(stage=stage, key=key), self.assertRaises(ValueError):
                    wrong = copy.deepcopy(request)
                    wrong["review"]["gitcode_check"][key] = value
                    courier.validate(config, wrong)
            for key, value in (("gitcode_check", None), ("verdict", "reject"), ("checks", "success")):
                with self.subTest(stage=stage, key=key), self.assertRaises(ValueError):
                    wrong = copy.deepcopy(request)
                    wrong["review"][key] = value
                    if key == "checks":
                        wrong["build"][key] = value
                    courier.validate(config, wrong)
            invalid = copy.deepcopy(request)
            invalid["build"]["tests_passed"] = False
            with self.assertRaises(ValueError):
                courier.validate(config, invalid)

    def test_authorized_stage_and_expiry(self):
        courier.validate(self.config, self.request)
        for k, v in (
            ("approved_by", "@bot:t"),
            ("approval_event", "$start"),
            ("body", "old"),
        ):
            bad = copy.deepcopy(self.request)
            bad["spec"][k] = v
            with self.assertRaises(ValueError):
                courier.validate(self.config, bad)
        self.assertEqual(self.endpoint("fetch"), {"offer": self.offer})
        self.assertEqual(self.endpoint("validate", ticket=self.ref)["ticket"], self.ref)
        with self.assertRaises(ValueError):
            courier.current(self.offer, self.ref, self.offer["expires"])
        with self.assertRaises(ValueError):
            self.endpoint("finish", ticket={**self.ref, "nonce": "different"})
        with self.assertRaises(ValueError):
            self.endpoint("approve", ticket=self.ref)
        with self.assertRaises(ValueError):
            self.endpoint(
                "agent",
                ticket=self.ref,
                prompt={"instructions": "x", "context": {"spec": {"digest": "wrong"}}},
            )

    def test_delivery_results_are_single_use(self):
        result = {"ticket": self.ref, "failure": "room_timeout"}
        self.endpoint("finish", **result)
        self.assertTrue(self.endpoint("fetch")["idle"])
        with self.assertRaises(ValueError):
            self.endpoint("finish", **result)
        with self.assertRaises(OrderError):
            courier.accept(self.root, self.offer, result)
        self.request["version"] += 1
        with self.assertRaises(ValueError):
            courier.accept(
                self.root, self.offer, {**result, "ticket": courier.ticket(self.offer)}
            )

    def test_no_unlisted_files_imported(self):
        with self.assertRaises(ValueError):
            courier.accept(
                self.root,
                self.offer,
                {"ticket": self.ref, "result": {}, "files": {"../file": "eA=="}},
            )


class Transfer(Queue):
    def test_profile_exchange_has_no_grant_or_handshake_side_effect(self):
        self.config["hagency"].update(
            token_file="/secret/grant", reader_token_file="/reader"
        )
        profile = courier.node_scope(self.root, self.config)
        self.assertNotIn(b"/secret", link.encode(profile))
        self.assertNotIn(b"/reader", link.encode(profile))
        self.assertEqual(
            self.endpoint("status"),
            {
                "schema": courier.VERSION,
                "scope": courier.accepted_scope(self.root, profile),
            },
        )
        self.assertIn("offer", self.endpoint("fetch"))
        with patch.dict(os.environ, GITFAB_PROJECT_CI_IMAGE=sha(b"changed")):
            with self.assertRaises(ValueError):
                self.endpoint("fetch")
            with self.assertRaises(ValueError):
                courier.accepted_scope(self.root, profile)
        # Public fingerprints are pinned independently of the identity of the SSH target.
        (self.root / "keys/runner.pub").write_text(link.b64(b"z" * 32))
        with self.assertRaises(ValueError):
            self.endpoint("validate", ticket=self.ref)
        with self.assertRaises(ValueError):
            courier.accepted_scope(self.root, profile)

    def test_unsent_and_changed_orders_are_rejected(self):
        for change in ("room", "root", "body", "revision"):
            altered = copy.deepcopy(self.request)
            if change == "room":
                altered["input"]["room"] = "!elsewhere:team"
            elif change == "root":
                altered["input"]["root"] = "$modified"
            elif change == "body":
                altered["spec"]["body"] += " new requirement"
            else:
                altered["spec"]["revision"] += 1
            with self.assertRaises(ValueError):
                courier.validate(self.config, altered)

    def test_only_one_offered_version_can_cross_stdio(self):
        import concurrent.futures

        # Run the actual endpoint in another process. It must have no way to accept a Human decision.
        def call(op, **args):
            message = link.encode({"schema": courier.VERSION, "op": op, **args})
            return subprocess.run(
                [
                    sys.executable,
                    "-B",
                    ROOT / "scripts/courier.py",
                    "endpoint",
                    "--home",
                    self.root,
                    "--bin-dir",
                    self.root,
                ],
                input=message,
                capture_output=True,
                check=False,
            )

        self.assertEqual(link.strict(call("fetch").stdout)["offer"], self.offer)
        self.assertNotEqual(call("approve", ticket=self.ref).returncode, 0)
        with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
            results = list(
                pool.map(
                    lambda _: call("finish", ticket=self.ref, failure="room_member"),
                    range(2),
                )
            )
        self.assertEqual(sum(r.returncode == 0 for r in results), 1)
        self.assertTrue(link.strict(call("fetch").stdout)["idle"])
        self.assertNotEqual(call("validate", ticket=self.ref).returncode, 0)


class ReviewChannel(Worker):
    def test_review_payload_preserves_all_decisions_and_provenance(self):
        ci = self.receipt()
        binding = {
            "spec_digest": SPEC,
            "sha": self.sha,
            "report_digest": sha(b"report"),
        }
        original = {
            "spec": {"digest": SPEC},
            "binding": binding,
            "diff": "original change",
            "tests": {
                "project_ci": ci,
                "agent_spec": {"report": ci["reports"]["delivery"], "sha": self.sha},
                "blackbox": {"ok": True},
                "cargo": {"dependency": "do not expose"},
                "diagnostics": "private log",
            },
        }
        keep = copy.deepcopy(original)
        compact = room_jobs.compact(original)
        self.assertEqual(original, keep)
        self.assertEqual(compact["binding"], binding)
        self.assertEqual(compact["spec"], original["spec"])
        self.assertEqual(compact["diff"], original["diff"])
        self.assertNotIn("private log", json.dumps(compact))
        self.assertNotIn("do not expose", json.dumps(compact))
        tests = compact["tests"]
        self.assertEqual(tests["project_ci"]["increment"], ci["increment"])
        self.assertEqual(
            tests["project_ci"]["reports"]["delivery"]["items"][0]["verdict"], "pass"
        )
        self.assertEqual(tests["agent_spec"]["report"]["items"][0]["key"], "one")
        self.assertEqual(tests["project_ci"]["tree"], ci["tree"])
        self.assertEqual(tests["blackbox"], original["tests"]["blackbox"])
        for field in binding:

            def reply(role, ctx, field=field):
                self.assertEqual(role, "reviewer")
                return {
                    "binding": {**ctx["binding"], field: "other"},
                    "verdict": "approve",
                    "reason": "looks good",
                }, {}

            with self.assertRaises(ValueError):
                room_jobs.model.review(original, responder=reply)
        with self.assertRaises(OrderError):
            room_jobs.rpc(
                None, None, self.request, {}, "instruction", {"diff": "改" * 16_000}
            )


class Roles(unittest.TestCase):
    def setUp(self):
        self.source = {"src/main.rs": "fn main() {}\n"}
        self.edits = [
            {
                "path": "src/main.rs",
                "before": "fn main()",
                "after": "mod increment;\nfn main()",
            },
            {
                "path": "src/increment.rs",
                "before": "",
                "after": "#[test]\nfn check() { assert_eq!(2+2,4); }\n",
            },
        ]

    def test_edit_scope_is_atomic(self):
        changed = increment.apply_edits(self.source, {"edits": self.edits})
        self.assertEqual(len(changed), 2)
        for path in (
            "tests/delivery.rs",
            "PRD.md",
            "src/../build.rs",
            "src/runtime.rs",
            "ci/verify.sh",
        ):
            with self.assertRaises(ValueError):
                increment.apply_edits(
                    self.source,
                    {
                        "edits": [
                            *self.edits,
                            {"path": path, "before": "", "after": "x"},
                        ]
                    },
                )
        for body in (
            "unsafe {}",
            'include_str!("../private")',
            'Command::new("sh")',
            'extern "C"',
            'env!("TOKEN")',
        ):
            bad = copy.deepcopy(self.edits)
            bad[1]["after"] += body
            with self.assertRaises(ValueError):
                increment.apply_edits(self.source, {"edits": bad})
        with self.assertRaises(ValueError):
            increment.apply_edits(
                self.source,
                {
                    "edits": [
                        *self.edits,
                        {"path": "src/main.rs", "before": "absent", "after": "x"},
                    ]
                },
            )
        self.assertEqual(self.source["src/main.rs"], "fn main() {}\n")

    def test_keeps_preexisting_tests_unchanged(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            files = sources("DEMO-01")
            project = pin(files)
            for name, body in files.items():
                (root / name).parent.mkdir(exist_ok=True, parents=True)
                (root / name).write_bytes(body)
            tail = "#[cfg(test)]\nmod tests { #[test] fn original() {} }\n"
            (root / "src/main.rs").write_text("fn main() {}\n" + tail)
            args = {
                "project": project,
                "round": 0,
                "spec": {
                    "body": project["production"]["proposal_digest"]
                    + " "
                    + increment_gate.digest("DEMO-01"),
                    "approved_by": "@human:team",
                    "approval_event": "$decision",
                },
            }
            for note in ("", "Bearer private", "https://example.invalid", "x"*801):
                with self.assertRaises(ValueError):
                    increment.implement(args, lambda *_: ({"edits": self.edits, "rationale": note}, {}), root)
            answer = increment.implement(
                args, lambda role, data: ({"edits": self.edits, "rationale": "覆盖原行为"}, {}), root
            )
            self.assertEqual(answer["agent"]["rationale"], "覆盖原行为")
            self.assertTrue((root / "src/main.rs").read_text().endswith(tail))
            args["spec"]["approved_by"] = None
            with self.assertRaises(ValueError):
                increment.implement(
                    args, lambda *_: self.fail("sent without approval"), root
                )


class Secrets(Worker):
    def test_transport_gets_no_inherited_credentials(self):
        stub = self.root / "transport"
        stub.write_text(
            '#!/bin/sh\nif [ -n "$GITFAB_GITHUB_TOKEN_FILE$GITFAB_GITCODE_TOKEN_FILE$HOME_SECRET" ]; then exit 2; fi\ncat\n'
        )
        stub.chmod(0o700)
        with patch.dict(
            os.environ,
            {
                "HOME_SECRET": "x",
                "GITFAB_GITHUB_TOKEN_FILE": "y",
                "GITFAB_GITCODE_TOKEN_FILE": "z",
            },
        ):
            self.assertEqual(link.transport(stub, {"test": "ok"}), {"test": "ok"})
        stub.chmod(0o755)
        with self.assertRaises(ValueError):
            link.transport(stub, {"test": "no"})
        symlink = self.root / "unsafe"
        symlink.symlink_to(stub)
        with self.assertRaises(ValueError):
            link.private(symlink)

    def test_packet_does_not_copy_grants_or_operator_fields(self):
        self.request["spec"].update(
            body="private scope", approved_by="@human:e", approval_event="$approve"
        )
        self.request.update(
            input={"private": "owner credential"}, oauth={"refresh_token": "sensitive"}
        )
        data = link.encode(link.binding(self.request, "test", self.sha, IMAGE))
        for value in (
            b"sensitive",
            b"@human:e",
            b"credential",
            b"private scope",
            b"$approve",
        ):
            self.assertNotIn(value, data)


if __name__ == "__main__":
    unittest.main()
