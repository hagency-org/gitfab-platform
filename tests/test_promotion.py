"""Isolated operator, service and application checks. No real grants or network."""

import copy
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from test_recovery import receipt

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import activate
import operations
import release_inputs as inputs
import task_session
from runner_link import encode, strict
from setup import sha


def original():
    return {
        "inputs": {"doc.md": sha(b"doc")},
        "projects": [
            {
                "id": k,
                "container": "gitfab-0123456789-" + k.lower(),
                "port": 19101 + i,
                "tag": "v1.0.0",
                "sha": "a" * 40,
                "image": sha(b"seed"),
                "run": f"gf-{i:020}",
                "tests": sha(b"t"),
            }
            for i, k in enumerate(inputs.LABELS)
        ],
    }


def example():
    change = {
        "project": "DEMO-01",
        "revision": 14,
        "run": "gf-" + "c" * 20,
        "state": "released",
        "digest": sha(b"bundle"),
        "receipt": "init",
        "active": "b" * 40,
    }
    info = {
        "id": change["project"],
        "revision": 14,
        "run": change["run"],
        "stage": change["state"],
        "sha": change["active"],
        "receipt": "init",
        "release_id": "init",
        "image": sha(b"released"),
        "tag": "v2.0.0",
        "version": "v2.0.0",
        "tag_commit": change["active"],
        "repo": "a/b",
        "backend": "github",
        "archive": change["digest"],
        "events": sha(b"ledger"),
        "from_commit": "a" * 40,
        "from_tag": "v1.0.0",
        "from_receipt": "seed",
        "date": "2026-12-01T12:34:56Z",
        "proposal": sha(b"doc"),
    }
    return {
        "schema": "gitfab.targets.v1",
        "history": sha(encode([change])),
        "changes": [change],
        "targets": [info],
    }


def secure_file(path, data):
    path.write_bytes(data)
    os.chmod(path, 0o600)


class Runtime(unittest.TestCase):
    def test_selection_rejects_reordered_targets_or_forged_rollback(self):
        inputs.check_plan(example())
        for field, value in [
            ("revision", 10),
            ("tag", "v12"),
            ("archive", sha(b"foreign")),
            ("stage", "restored"),
            ("repo", "../org/path"),
            ("tag_commit", "d" * 40),
            ("release_id", "another"),
            ("version", "v1.0.0"),
        ]:
            conf = example()
            conf["targets"][0][field] = value
            with self.subTest(field=field), self.assertRaises(ValueError):
                inputs.check_plan(conf)
        conf = example()
        conf["targets"][0]["id"] = "DEMO-03"
        conf["changes"][0]["project"] = "DEMO-03"
        conf["history"] = sha(encode(conf["changes"]))
        with self.assertRaises(ValueError):
            inputs.check_plan(conf)
        with self.assertRaises(ValueError):
            operations.check_scope(
                {
                    "projects": [
                        dict(p, container="gitfab-0123456789-demo-02")
                        for p in original()["projects"]
                    ]
                }
            )

    def test_selection_is_atomic_frozen_and_binds_the_foundation(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp).resolve()
            seed = original()
            secure_file(root / "operations.json", encode(seed))
            secure_file(root / "doc.md", b"doc")
            with activate.gate(root, write=True):
                self.assertEqual(activate.selection(root, seed), (root, seed))
                config, bodies = activate.derive(
                    seed, seed, example(), root, root, set()
                )
                activate.publish(root, config, bodies)
                activate.publish(root, config, bodies)
            base, approved = activate.selection(root, seed)
            self.assertEqual(approved, config)
            self.assertNotEqual(base, root)
            self.assertEqual(approved["projects"][0]["sha"], "b" * 40)
            self.assertEqual(seed["projects"][0]["sha"], "a" * 40)
            self.assertEqual(approved["projects"][1:], seed["projects"][1:])
            with self.assertRaises(ValueError):
                activate.selection(root, dict(seed, extra=True))
            with self.assertRaises(ValueError):
                activate.derive(
                    seed, dict(approved, changes=[{}]), example(), root, root, set()
                )
            (base / "operations.json").write_bytes(b"{}")
            with self.assertRaises(ValueError):
                activate.selection(root, seed)
            (root / "selection.json").unlink()
            with self.assertRaises(ValueError):
                activate.selection(root, seed)

    def test_matching_signed_tail_all_switches_and_wrong_predecessor(self):
        hist = [
            receipt("a", "seed", None),
            receipt("b", "init", "seed"),
            receipt("a", "back", "seed", "init"),
            receipt("b", "again", "init", "back"),
        ]
        seed = original()["projects"][0]
        plan = example()
        info = plan["targets"][0]
        chain = plan["changes"]
        for i, r in enumerate(hist):
            src = seed if i % 2 == 0 else info
            r.update(
                task_id=src["run"],
                runner_id="linux-0123456789",
                tag=src["tag"],
                image_digest=src["image"],
                artifact_digest=src["image"],
                signature={"key_id": "runner"},
                deployed_at=info["date"],
            )
            r["healthcheck"]["version"] = src["tag"]
        for i in range(1, 4):
            if i != 1:
                r = hist[i]
                info.update(
                    tag=r["tag"],
                    image=r["image_digest"],
                    sha=r["commit_sha"],
                    release_id=r["release_id"],
                    stage=inputs.STEPS[i - 1],
                    revision=13 + i,
                )
                chain.append(
                    dict(
                        chain[0],
                        revision=13 + i,
                        state=info["stage"],
                        active=info["sha"],
                        receipt=info["release_id"],
                    )
                )
                plan["history"] = sha(encode(chain))
            inputs.check_plan(plan)
            self.assertEqual(
                activate.trace(info, hist[: i + 1], seed, chain), hist[: i + 1]
            )
            for j in range(i + 1):
                bad = copy.deepcopy(hist[: i + 1])
                bad[j]["runner_id"] = "other"
                with self.assertRaises(ValueError):
                    activate.trace(info, bad, seed, chain)
        hist[2]["rollback"]["target_release_id"] = "foreign"
        with self.assertRaises(ValueError):
            activate.trace(info, hist, seed, chain)

    def test_wrong_image_identity_port_or_stale_operation(self):
        p = original()["projects"][0]
        p.update(stage="restored", revision=19)

        def get(port, path):
            return (
                {"status": "ok"}
                if path == "/health"
                else {"version": p["tag"], "git_sha": p["sha"]}
            )

        with (
            patch.object(operations, "req", side_effect=get),
            patch.object(operations, "docker") as docker,
        ):
            for host, port, ok in [
                ("127.0.0.1", "19101", True),
                ("127.0.0.1", "19102", False),
                ("0.0.0.0", "19101", False),
            ]:
                docker.return_value.stdout = (
                    b"0123456789 "
                    + p["image"].encode()
                    + b" true "
                    + encode([{"HostIp": host, "HostPort": port}])
                )
                self.assertEqual(operations.probe(p)["online"], ok)
        for rev in (None, 1, True, 18):
            with self.assertRaises(ValueError):
                operations.invoke(
                    None,
                    {},
                    {p["id"]: p},
                    {"id": p["id"], "sha": p["sha"], "revision": rev, "op": "example"},
                )


class Service(unittest.TestCase):
    def test_compare_uses_only_current_and_previous_signed_commits(self):
        p = dict(original()["projects"][0], previous_sha="d" * 40, stage="restored")
        with patch.object(operations, "req") as req:
            for previous in (True, False):
                req.return_value = {
                    "git_sha": p["sha"],
                    "version": p["tag"],
                    "matches": not previous,
                }
                result = operations.compare(p, previous)
                self.assertEqual(
                    result["expected"], p["previous_sha" if previous else "sha"]
                )
                req.assert_called_with(p["port"], "/compare/" + result["expected"])
                req.return_value["matches"] = int(not previous)
                with self.assertRaises(ValueError):
                    operations.compare(p, previous)
            with self.assertRaises(ValueError):
                operations.compare(dict(p, stage="rolled_back"), False)

    def test_filtered_tasks_retain_counts_order_and_read_only_semantics(self):
        items = [
            {"id": n, "completed": n == 1, "title": "中文任务" + str(n)}
            for n in range(3)
        ]
        counts = {"all": 3, "open": 2, "done": 1}
        for name, want in [("all", items), ("open", items[::2]), ("done", items[1:2])]:
            action = {"op": "view", "session": "e" * 32, "filter": name}
            task_session.validate(action, None)
            good = {"counts": counts, "items": want}
            for result, after in [
                (good, items),
                (good, []),
                (dict(good, counts=dict(counts, done=2)), items),
                (dict(good, items=want[::-1] + want), items),
            ]:
                replies = iter([items, result, after])
                paths = []

                def req(port, path, paths=paths, replies=replies):
                    paths.append(path)
                    return next(replies)

                if result == good and after == items:
                    res = task_session.apply(req, 1, action, None)
                    self.assertEqual(res, dict(good, filter=name))
                    self.assertEqual(paths, ["/tasks", "/tasks/view/" + name, "/tasks"])
                else:
                    with self.assertRaises(ValueError):
                        task_session.apply(req, 1, action, None)
        for bad in (
            dict(action, filter="../../"),
            dict(action, op="close"),
            dict(action, id=1),
        ):
            with self.assertRaises(ValueError):
                task_session.validate(bad, None)

    def test_pr_snapshot_local_revision_and_cli_are_distinct(self):
        p = dict(original()["projects"][2], stage="released")
        raw = b"# Example\n"
        report = {"summary": {"error": 0}, "findings": []}
        cfg = {"doc_commit": "b" * 40, "inputs": {}}
        with (
            patch.object(
                operations, "command_input", return_value=encode(report)
            ) as cli,
            patch.object(operations, "frozen", return_value=raw),
            patch.object(operations, "req") as web,
        ):

            def post(port, path, method, data, *args):
                self.assertEqual(method, "POST")
                if path == "/check":
                    return report
                self.assertEqual(path, "/review")
                body = strict(data)
                self.assertEqual(body["commit"], cfg["doc_commit"])
                self.assertEqual(body["path"], "specs/next.md")
                return {
                    "commit": body["commit"],
                    "path": body["path"],
                    "report": report,
                }

            web.side_effect = post
            for value in (None, "# 修订\n"):
                out = operations.review_document(None, p, cfg, value)
                self.assertEqual(out["edited"], value is not None)
                self.assertEqual(out["original"], sha(raw))
                self.assertEqual(out["source"], sha(value.encode() if value else raw))
                self.assertTrue(out["review"] and out["matches"])
            cli.return_value = b"{}"
            with self.assertRaises(ValueError):
                operations.review_document(None, p, cfg)
            cli.return_value = encode(report)
            web.side_effect = [
                report,
                {"commit": "b" * 40, "path": "other.md", "report": report},
            ]
            with self.assertRaises(ValueError):
                operations.review_document(None, p, cfg)


class Tools(unittest.TestCase):
    def test_same_repo_versions_resolved_from_tags_and_tamper_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            env = {"HOME": tmp, "GIT_CONFIG_NOSYSTEM": "1", "PATH": os.environ["PATH"]}

            def git(*args):
                return (
                    subprocess.check_output(["git", "-C", tmp, *args], env=env)
                    .decode()
                    .strip()
                )

            git("init", "-q")
            git("config", "user.name", "测试用户")
            git("config", "user.email", "fixture@example.invalid")
            git("commit", "--allow-empty", "-qm", "initial")
            git("tag", "v1.0.0")
            start = git("rev-parse", "HEAD")
            (home / "specs").mkdir()
            markdown = home / "specs/next.md"
            markdown.write_bytes(b"# Approved\n")
            git("add", "specs")
            git("commit", "-qm", "feat: compare tags")
            git("tag", "v2.0.0")
            stop = git("rev-parse", "HEAD")
            data = {
                "from_commit": start,
                "tag_commit": stop,
                "from_tag": "v1.0.0",
                "version": "v2.0.0",
                "proposal": sha(markdown.read_bytes()),
            }
            markdown.write_bytes(b"unsaved")
            self.assertEqual(inputs.document(home, data), b"# Approved\n")
            entries = strict(inputs.records(home, data))
            self.assertEqual(entries[0]["id"], stop)
            self.assertEqual(entries[0]["author"], "测试用户")
            self.assertNotIn("fixture@", str(entries))
            for fn, bad in [
                (inputs.document, dict(data, proposal=sha(b"unsaved"))),
                (inputs.records, dict(data, version="HEAD")),
                (inputs.records, dict(data, from_commit=stop)),
                (
                    inputs.records,
                    dict(
                        data,
                        from_tag="v2.0.0",
                        version="v1.0.0",
                        from_commit=stop,
                        tag_commit=start,
                    ),
                ),
            ]:
                with self.assertRaises(ValueError):
                    fn(home, bad)
            parallel = git(
                "commit-tree",
                git("rev-parse", start + "^{tree}"),
                "-p",
                start,
                "-m",
                "parallel",
            )
            git("tag", "v3.0.0", parallel)
            with self.assertRaises(ValueError):
                inputs.records(
                    home,
                    dict(data, from_tag="v3.0.0", from_commit=parallel),
                )

    def test_range_and_digest_must_agree(self):
        p = dict(original()["projects"][3], stage="released")
        cfg = {
            "inputs": {},
            "notes_date": "2026-12-14",
            "notes_tag": "v2.0.0",
            "notes_from": "v1.0.0",
            "merged": True,
            "range": ["v1.0.0", "v2.0.0"],
        }
        with (
            patch.object(operations, "command_input") as cli,
            patch.object(operations, "frozen", return_value=b"[{}]"),
        ):
            body = b"# v2.0.0\n\nRange: v1.0.0..v2.0.0\n\n## Changes\n"
            cli.side_effect = [body, body, sha(body).encode()]
            self.assertTrue(operations.notes(None, p, cfg)["rangeVerified"])
            self.assertIn("--from", cli.call_args.args)
            cli.side_effect = [body, body, b"wrong"]
            with self.assertRaises(ValueError):
                operations.notes(None, p, cfg)
            cli.side_effect = [body.replace(b"Range", b"Missing")]
            with self.assertRaises(ValueError):
                operations.notes(None, p, cfg)
            cli.side_effect = [body, body, sha(body).encode()]
            operations.notes(None, dict(p, stage="rolled_back"), cfg)
            self.assertNotIn("--from", cli.call_args.args)

    def test_exact_memory_streams_and_private_audit(self):
        p = dict(original()["projects"][4], stage="restored")
        rows = original()["projects"]
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp).resolve()
            for entry in rows[:4]:
                raw = (
                    encode(
                        {
                            "schema_version": "gitfab.memory.v1",
                            "event_id": entry["id"],
                            "task_id": entry["run"],
                            "project": entry["id"],
                            "module": "test",
                            "spec": "abc",
                            "contributor": "@private:example",
                            "token_delta": 4,
                        }
                    )
                    + b"\n"
                )
                secure_file(home / (entry["id"] + ".jsonl"), raw)
                entry["events"] = sha(raw)
            data = inputs.ledger_inputs(home, rows)
            bad = copy.deepcopy(rows)
            bad[1]["run"] = bad[0]["run"]
            with self.assertRaises(ValueError):
                inputs.ledger_inputs(home, bad)
            cfg = {"inputs": {}, "ledger_basis": "approved"}
            with (
                patch.object(operations, "frozen", return_value=data),
                patch.object(operations, "command_input") as cli,
            ):
                for duplicate in [False, True]:
                    counts = {
                        "ok": True,
                        "events": 8 if duplicate else 4,
                        "duplicates": 4 if duplicate else 0,
                        "total": 16,
                    }
                    full = dict(
                        counts,
                        by_project={i: 4 for i in inputs.LABELS[:4]},
                        by_module={"test": 16},
                        by_spec={"abc": 16},
                        by_contributor={"@private:example": 16},
                    )
                    safe = dict(
                        counts,
                        dimensions={
                            k: {"groups": n, "total": 16}
                            for k, n in [
                                ("project", 4),
                                ("module", 1),
                                ("spec", 1),
                                ("contributor", 1),
                            ]
                        },
                    )
                    cli.side_effect = [encode(full), encode(safe)]
                    out = operations.ledger(None, p, cfg, duplicate)
                    self.assertEqual(out["audit"], safe)
                    self.assertNotIn("@private", str(out))
                    self.assertIn("audit", cli.call_args.args)
                    for invalid in (
                        dict(safe, total=12),
                        dict(safe, leak="private"),
                        dict(safe, total=16.0),
                    ):
                        cli.side_effect = [encode(full), encode(invalid)]
                        with self.assertRaises(ValueError):
                            operations.ledger(None, p, cfg, duplicate)


if __name__ == "__main__":
    unittest.main()
