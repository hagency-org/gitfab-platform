"""Synthetic signed-delivery boundaries. Optional native checks use fresh temporary test keys."""

import base64
import contextlib
import io
from itertools import zip_longest
import json
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
import ledger_input as tool
from runner_link import encode
from setup import sha

ACTOR = "@private:example.org"
GITFAB = os.environ.get("GITFAB_TEST_BIN")
LEDGER = os.environ.get("DEMO05_TEST_BIN")
NATIVE = tool.checked


def expected(numbers):
    total = 3 * len(numbers)
    return dict(
        ok=True, events=2 * len(numbers), duplicates=0, total=total,
        by_project={f"DEMO-0{i}": 3 for i in numbers},
        by_spec={sha(bytes([i])): 3 for i in numbers},
        by_module={"work": 4 * len(numbers), "review": -len(numbers)},
        by_contributor={ACTOR: total},
    )


class LedgerInput(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.out = self.root / "out"
        self.keys = self.root / "trusted"
        self.keys.mkdir()
        self.manifest = self.root / "manifest.json"
        self.plan = {"keys": {}, "sources": []}
        self.native = False
        self.change = {}
        for role in ("workshop", "runner"):
            raw = base64.b64encode(role[0].encode() * 32) + b"\n"
            (self.keys / (role + ".pub")).write_bytes(raw)
            self.plan["keys"][role] = sha(raw)
        (self.keys / "other.pub").write_text("untrusted")

    def snapshot(self, number, *, edit=None, revised=False):
        project, task = f"DEMO-0{number}", f"gf-{number:020x}"
        spec, commit, image = sha(bytes([number])), "a" * 40, sha(b"image")
        history = [("work", 4, "task_created", spec, 1), ("review", -1, "spec_approved", spec, 1)]
        if revised:
            history = [
                ("work", 1, "task_created", sha(b"draft"), 1),
                ("work", 1, "spec_revised", spec, 2),
                ("work", 2, "spec_approved", spec, 2),
                ("review", -1, "reviewer_verdict", spec, 2),
            ]
        row = dict(project=project, task=task, version=len(history), spec=spec, snapshot=project)
        folder = self.root / project
        folder.mkdir(exist_ok=True)
        run = dict(
            mode="live", stage="complete", id=task, version=len(history),
            project=dict(id=project, production={"pinned": True}),
            input=dict(matrix=True, root="$start", sender=ACTOR, room="!room", project=project),
            spec=dict(digest=spec, approved_by=ACTOR, approval_event="$yes"),
            review=dict(verdict="approve", sha=commit, spec_digest=spec),
            build=dict(pr="private-link"),
        )
        report = dict(
            ok=True, mode="live", stage="complete", project=project, run=task, sha=commit,
            version="v1.0.0", image=image, tokens=3, ledger_digest=sha(b"summary"),
            rollback=dict(healthy=True), restored=dict(healthy=True, image=image, sha=commit, tag="v1.0.0"),
        )
        anchors = dict(room="!room", root=dict(sender=ACTOR, event_id="$start"),
                       approval=dict(sender=ACTOR, event_id="$yes"))
        summary = dict(expected([number]), token_total=3, ledger_digest=report["ledger_digest"])
        if revised:
            summary["by_spec"] = {sha(b"draft"): 1, spec: 2}
        tasks, events = [], []
        for n, (module, delta, action, digest, revision) in enumerate(history, 1):
            tasks.append(dict(
                schema_version="gitfab.task.v1", event_id=f"{task}-{n}", task_id=task,
                project_id=project, spec_ref=digest, spec_revision=revision, signature={"key_id": "workshop"},
            ))
            event = dict(
                schema_version="gitfab.memory.v1", event_id=f"{task}-{n}-memory",
                task_id=task, project=project, spec=digest, module=module, contributor=ACTOR,
                timestamp="2026-01-01T00:00:00Z", action=action, token_delta=delta,
                input_digest=sha(b"input"), output_digest=sha(b"output"),
            )
            if self.native:
                event = json.loads(subprocess.check_output(
                    [GITFAB, "sign", "--key-id", "workshop", "--key", self.keys / "workshop.key"],
                    input=encode(event),
                ))
            else:
                event["signature"] = {"key_id": "workshop"}
            events.append(event)
        if edit:
            edit(dict(run=run, report=report, anchors=anchors, summary=summary, events=events, tasks=tasks))
        # Whitespace on the signed memory lines must survive the task/identity filtering.
        lines = [b" " + encode(e) + b"\n" for e in events]
        piece = b"".join(lines)
        task_lines = [encode(t) + b"\n" for t in tasks]
        stream = b"".join(t + line for t, line in zip_longest(task_lines, lines, fillvalue=b""))
        stream += b'{"schema_version":"gitfab.identity.v1"}\n'
        with tarfile.open(folder / "delivery.tar.gz", "w:gz") as archive:
            for name, body in (("task.json", encode({"run": run})), ("ledger.json", encode(summary)),
                               ("events.jsonl", stream)):
                member = tarfile.TarInfo(name)
                member.size = len(body)
                archive.addfile(member, io.BytesIO(body))
        index = dict(spec=spec, revision=len(history), pr="private-link", report=report,
                     bundle_digest=sha((folder / "delivery.tar.gz").read_bytes()))
        (folder / "handoff.json").write_bytes(encode(index))
        (folder / "matrix-anchors.json").write_bytes(encode(anchors))
        for key, name in tool.FILES.items():
            row[key] = sha((folder / name).read_bytes())
        self.plan["sources"].append(row)
        return piece

    def verifier(self, operation, binary, *args):
        keys = args[args.index("--keys") + 1]
        self.assertNotEqual(keys, self.keys)
        self.assertEqual({p.name for p in keys.iterdir()}, {"workshop.pub", "runner.pub"})
        if operation.endswith("platform check"):
            self.assertEqual(args, ("check", args[1], "--index", args[1].with_name("handoff.json"),
                                    "--keys", keys, "--anchors", args[1].with_name("matrix-anchors.json")))
            return json.loads(args[3].read_bytes())["report"]
        if self.native:
            return NATIVE(operation, binary, *args)
        numbers = [int(row["project"][-1]) for row in self.plan["sources"]]
        if operation == "gitfab verify":
            count = sum(row["version"] for row in self.plan["sources"])
            return dict(ok=True, events=count, signed=count, failures=[])
        self.assertEqual(operation, "ledger")
        return dict(expected(numbers), **self.change)

    def invoke(self, code, *options, message=""):
        self.manifest.write_bytes(encode(self.plan))
        args = ["--manifest", str(self.manifest), "--keys", str(self.keys), "--out", str(self.out),
                "--platform", "platform", "--gitfab", GITFAB or "gitfab", "--ledger", LEDGER or "ledger"]
        out, err = io.StringIO(), io.StringIO()
        before = set(self.root.iterdir())
        with patch.object(tool, "checked", side_effect=self.verifier), \
                contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            self.assertEqual(tool.main([*args, *options]), code, err.getvalue())
        self.assertNotIn(ACTOR, out.getvalue() + err.getvalue())
        self.assertNotIn(str(self.root), out.getvalue() + err.getvalue())
        self.assertIn(message, err.getvalue())
        if code == 1:
            self.assertEqual(set(self.root.iterdir()), before)
            self.assertEqual(out.getvalue(), "")
            return
        self.assertEqual(self.out.stat().st_mode & 0o777, 0o700)
        self.assertEqual({file.name for file in self.out.iterdir()},
                         {"expected.json", "report.json", "events.jsonl", "workshop.pub"})
        for file in self.out.iterdir():
            self.assertEqual(file.stat().st_mode & 0o777, 0o600)
        report = (self.out / "report.json").read_text()
        self.assertNotIn(ACTOR, report)
        self.assertNotIn("private-link", report)
        self.assertNotIn(str(self.root), report)
        self.assertEqual(json.loads(out.getvalue())["ok"], code == 0)
        return json.loads(report)

    def test_all_four_are_sorted_and_preserve_signed_bytes(self):
        pieces = {i: self.snapshot(i) for i in (4, 2, 1, 3)}
        self.invoke(1, "--allow-partial", message="omit")
        result = self.invoke(0)
        self.assertEqual((result["ok"], result["scope"], result["remaining"]), (True, "complete", []))
        data = b"".join(pieces[i] for i in sorted(pieces))
        self.assertEqual((self.out / "events.jsonl").read_bytes(), data)
        self.assertEqual(result["source_sha"], sha(data))
        self.assertEqual(result["expected"], json.loads((self.out / "expected.json").read_bytes()))
        self.assertEqual(result["expected"]["total"], 12)
        self.assertEqual(result["expected"]["dimensions"]["contributor"], {"groups": 1, "total": 12})
        self.invoke(1, message="output must be new")
        self.assertEqual((self.out / "events.jsonl").read_bytes(), data)

    def test_partial_cannot_pass_as_complete(self):
        self.snapshot(2)
        self.invoke(1, message="missing upstream")
        report = self.invoke(3, "--allow-partial")
        self.assertFalse(report["ok"])
        self.assertEqual(report["scope"], "partial")
        self.assertEqual(report["remaining"], ["DEMO-01", "DEMO-03", "DEMO-04"])

    def test_refuse_duplicate_sources_and_self_reference(self):
        self.snapshot(1)
        self.snapshot(2)
        first, second = self.plan["sources"]
        for key in ("project", "task", "archive"):
            with self.subTest(key=key), patch.dict(second, {key: first[key]}):
                self.invoke(1, "--allow-partial", message="repeated " + key)
        second["project"] = "DEMO-05"
        self.invoke(1, "--allow-partial", message="invalid upstream")

    def test_platform_failure_is_private_and_never_publishes(self):
        self.snapshot(1)
        self.manifest.write_bytes(encode(self.plan))
        platform = self.root / "reject"
        platform.write_text(
            f"#!{sys.executable}\nimport sys\nprint({ACTOR!r}, file=sys.stderr)\n"
            "print(sys.argv)\nsys.exit(1)\n"
        )
        platform.chmod(0o700)
        before = set(self.root.iterdir())
        result = subprocess.run(
            [sys.executable, "-B", tool.__file__, "--manifest", self.manifest, "--keys", self.keys,
             "--out", self.out, "--platform", platform, "--gitfab", platform, "--ledger", platform,
             "--allow-partial"],
            capture_output=True, text=True, check=False,
        )
        self.assertEqual(result.returncode, 1)
        self.assertEqual(result.stdout, "")
        self.assertEqual(result.stderr.strip(), "ledger input rejected: DEMO-01 platform check failed")
        self.assertEqual(set(self.root.iterdir()), before)

    def test_pin_mismatch_and_symlink(self):
        self.snapshot(1)
        for target in (self.plan["keys"], self.plan["sources"][0]):
            for key in ("workshop", "runner", *tool.FILES):
                if key in target:
                    with self.subTest(key=key), patch.dict(target, {key: sha(b"old")}):
                        self.invoke(1, "--allow-partial", message="pinned digest")
        real = self.keys / "workshop.pub"
        real.rename(self.root / "copy")
        real.symlink_to(self.root / "copy")
        self.invoke(1, "--allow-partial")

    def test_selected_task_version_and_spec_are_independent(self):
        self.snapshot(1)
        for key, value in (("task", "gf-" + "f" * 20), ("version", 1), ("spec", sha(b"stale"))):
            with self.subTest(key=key), patch.dict(self.plan["sources"][0], {key: value}):
                self.invoke(1, "--allow-partial", message="unselected")

    def test_all_unfinished_projects_are_reported_without_producing_a_ledger(self):
        def rolled_back(x):
            x["run"]["stage"] = "rolled_back"
            x["report"]["stage"] = "rolled_back"
            del x["report"]["restored"]

        def just_released(x):
            x["report"]["rollback"] = None
            del x["report"]["restored"]

        self.snapshot(4)
        self.snapshot(3, edit=rolled_back)
        self.snapshot(2)
        self.snapshot(1, edit=just_released)
        self.invoke(1, message="pending receipts: DEMO-01 v2 (rollback and restore), DEMO-03 v2 (restore)")

    def test_unfinished_project_is_not_a_partial_ledger_or_an_excuse_for_invalid_evidence(self):
        self.snapshot(1, edit=lambda x: x["report"].update(rollback=None, restored=None))
        self.invoke(1, "--allow-partial", message="pending receipts: DEMO-01 v2 (rollback and restore)")
        self.snapshot(3, edit=lambda x: x["anchors"]["approval"].update(event_id="$old"))
        self.invoke(1, "--allow-partial", message="unrelated approval")

    def test_inconsistent_deployment_records_are_rejected(self):
        def rollback_with_restore(x):
            x["run"]["stage"] = x["report"]["stage"] = "rolled_back"

        for change in (
            rollback_with_restore,
            lambda x: x["report"].update(rollback=None),
            lambda x: x["report"].update(restored=None),
            lambda x: x["report"].update(rollback={"healthy": 1}),
        ):
            with self.subTest(change=change):
                self.plan["sources"].clear()
                self.snapshot(1, edit=change)
                self.invoke(1, "--allow-partial", message="deployment mismatch")

    def test_approval_restore_and_accounting_must_match(self):
        for edit, reason in (
            (lambda x: x["anchors"]["approval"].update(event_id="$old"), "unrelated approval"),
            (lambda x: x["run"].update(mode="rehearsal"), "unselected"),
            (lambda x: x["run"]["review"].update(verdict="reject"), "review"),
            (lambda x: x["report"]["restored"].update(healthy=False), "restored"),
            (lambda x: x["summary"].update(by_module={"other": 3}), "workshop mismatch"),
            (lambda x: x["events"][0].update(signature={"key_id": "other"}), "invalid"),
            (lambda x: x["events"][0].update(task_id="another-task"), "invalid"),
            (lambda x: x["events"][0].update(project="DEMO-04"), "invalid"),
            (lambda x: x["events"][0].update(spec=sha(b"other")), "invalid"),
            (lambda x: x["events"][0].update(token_delta=4.0), "invalid"),
            (lambda x: x["events"][1].update(x["events"][0]), "repeated event"),
            (lambda x: x["events"][1].update(event_id=x["events"][0]["event_id"]), "repeated event"),
            (lambda x: x["events"].reverse(), "wrong revision"),
        ):
            with self.subTest(reason=reason):
                self.plan["sources"].clear()
                self.snapshot(2, edit=edit)
                self.invoke(1, "--allow-partial", message=reason)

    def test_preserve_earlier_spec_and_count_both_groups(self):
        piece = self.snapshot(2, revised=True)
        self.change = dict(events=4, by_spec={sha(b"draft"): 1, sha(bytes([2])): 2})
        result = self.invoke(3, "--allow-partial")
        self.assertEqual(result["expected"]["dimensions"]["spec"], {"groups": 2, "total": 3})
        self.assertEqual((self.out / "events.jsonl").read_bytes(), piece)

    def test_reject_wrong_or_missing_task_and_spec_replacement(self):
        def wrong_approved_spec(x):
            for i in (1, 2):
                x["events"][i]["spec"] = x["tasks"][i]["spec_ref"] = sha(b"unselected")

        def swap_after_approval(x):
            x["events"][-1].update(action="spec_revised", spec=sha(b"late"))
            x["tasks"][-1].update(spec_revision=3, spec_ref=sha(b"late"))

        for edit, reason in (
            (lambda x: x["tasks"][0].update(task_id="another"), "unrelated task"),
            (lambda x: x["tasks"].pop(), "invalid or unrelated memory"),
            (lambda x: x["events"].pop(), "missing memory"),
            (lambda x: (x["tasks"].pop(), x["events"].pop()), "missing or replayed"),
            (lambda x: x["tasks"][0].update(spec_ref=sha(b"other")), "invalid"),
            (lambda x: x["tasks"][1].update(spec_revision=3), "wrong Spec revision"),
            (lambda x: x["events"][1].update(action="spec_denied"), "unexpected Spec change"),
            (lambda x: x["events"][2].update(action="execute"), "missing Spec approval"),
            (wrong_approved_spec, "wrong Spec approval"),
            (swap_after_approval, "invalid Spec revision"),
        ):
            with self.subTest(reason=reason):
                self.plan["sources"].clear()
                self.snapshot(2, revised=True, edit=edit)
                self.invoke(1, "--allow-partial", message=reason)

    def test_wrong_groups_or_float_results_leave_no_output(self):
        self.snapshot(1)
        for change in (dict(by_contributor={"another": 3}), dict(total=3.0), dict(duplicates=1)):
            self.change = change
            self.invoke(1, "--allow-partial", message="ledger mismatch")

    @unittest.skipUnless(GITFAB and LEDGER, "set GITFAB_TEST_BIN and DEMO05_TEST_BIN")
    def test_native_signature_and_ledger(self):
        self.native = True
        for role in ("workshop", "runner"):
            path = self.keys / (role + ".pub")
            path.unlink()
            subprocess.check_output([GITFAB, "keygen", "--key-id", role, "--dir", self.keys])
            self.plan["keys"][role] = sha(path.read_bytes())
        self.snapshot(2, edit=lambda x: x["events"][0].update(output_digest=sha(b"changed")))
        self.invoke(1, "--allow-partial", message="gitfab verify failed")
        self.plan["sources"].clear()
        for number in range(1, 5):
            self.snapshot(number, revised=number == 1)
        result = self.invoke(0)["expected"]
        self.assertEqual(result["dimensions"]["spec"], {"groups": 5, "total": 12})
        # The importer refuses replay. The ledger itself must still be idempotent on a second read.
        events = self.out / "events.jsonl"
        command = [LEDGER, "--keys", self.out, events]
        duplicate = json.loads(subprocess.check_output([*command, events]))
        self.assertEqual((duplicate["events"], duplicate["duplicates"], duplicate["total"]), (20, 10, 12))
        first = json.loads(events.read_bytes().splitlines()[0])
        first["token_delta"] += 1
        conflict = self.root / "conflict.jsonl"
        conflict.write_bytes(subprocess.check_output(
            [GITFAB, "sign", "--key-id", "workshop", "--key", self.keys / "workshop.key"],
            input=encode(first),
        ))
        result = subprocess.run([*command, conflict], capture_output=True, check=False)
        self.assertEqual(result.returncode, 1)
        failure = json.loads(result.stdout)
        self.assertNotIn("total", failure)
        self.assertEqual(failure["conflicts"], [{"event_id": first["event_id"], "lines": [1, 11]}])


if __name__ == "__main__":
    unittest.main()
