"""Production gates exercise committed trees without network, credentials, or a daemon."""

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import delivery_checks
import project_ci
from forge_state import checked_merge, production_ready
from setup import sha

import production

IMAGE = sha(b"project-ci-image")
SPEC = sha(b"approved spec")


def sources(project):
    return {
        "PRD.md": f"# PRD-{project} v1\napproved\n".encode(),
        "specs/next.md": f"# {project} · 增量\n保持接口兼容\n".encode(),
        "src/main.rs": b"fn main() {}",
        "Cargo.toml": b"[package]\n",
        "Cargo.lock": b"version = 4\n",
        "Dockerfile": b"FROM scratch\n",
        "ci/verify.sh": b"exit 0\n",
        "milestones/delivery.md": b"## Acceptance\n- `one` Contract test\n",
        "tests/delivery.rs": b"// @spec: delivery/one\n#[test]\nfn release_contract() {}\n",
    }


def pin(files, name="DEMO-01", baseline="1" * 40):
    prd = sha(files["PRD.md"])
    return {
        "id": name,
        "repo": "team/demo",
        "backend": "github",
        "branch": "main",
        "baseline": baseline,
        "prd_digest": prd,
        "production": production.capture(files, name, prd),
    }


def result():
    return {
        "id": "delivery",
        "state": "verified",
        "passed": 1,
        "reviewed": 0,
        "items": [
            {"key": "one", "verdict": "pass", "source": "tests/delivery.rs", "test": "release_contract"}
        ],
    }


class RunnerTools(unittest.TestCase):
    """The real image is also exercised offline before its digest can be adopted."""

    folder = Path(__file__).resolve().parents[1] / "ci" / "project-runner"

    def probe(self, **changes):
        programs = {
            "uname": 'echo "Linux x86_64"',
            "getconf": 'test "$1" = GNU_LIBC_VERSION && echo "glibc 2.39"',
            "rustc": 'echo "rustc 1.100.0 (test)"',
            "agent-spec": 'test "$1" = --version && echo "agent-spec 2.0.0"',
            "ael": (
                'test "$AEL_NO_DAEMON" = 1 && test "$*" = "assurance --evidence-schema" '
                "&& echo schema"
            ),
            # Stand in for the fixed tool output, including the final newline.
            "sha256sum": (
                'test "$(cat)" = schema || exit 4\n'
                "echo '0b25dd929a5e298853b0a52ba1aa69dfd5408e872cf903596cf704cb76b5ed8b  -'"
            ),
            **changes,
        }
        # Limit the stubs to this Bash process. Do not put executables on the host PATH.
        functions = "\n".join(f"{name}() {{ {body}; }}" for name, body in programs.items())
        return subprocess.run(
            ["bash", "-c", functions + '\nsource "$1"', "probe", self.folder / "verify-tools.sh"],
            env={"PATH": os.environ["PATH"]}, timeout=10, capture_output=True,
        )

    def test_run_under_the_final_unprivileged_user(self):
        text = (self.folder / "Dockerfile").read_text().rsplit("\nFROM ", 1)[1]
        self.assertIn("COPY --chmod=0555 verify-tools.sh /usr/local/bin/gitfab-check-tools", text)
        self.assertIn("RUN --network=none /usr/local/bin/gitfab-check-tools",
                      text.split("USER 65534:65534\n")[-1])
        self.assertIn("USER 65534:65534\n", text)

    def test_loader_must_meet_the_archive_requirement(self):
        for version in ("2.39", "2.41", "2.100"):
            result = self.probe(getconf=f'echo "glibc {version}"')
            self.assertEqual(result.returncode, 0, result.stderr)
        for value in ("glibc 2.36", "glibc 2.38", "glibc 2.9", "unknown", "musl 2.41"):
            self.assertNotEqual(self.probe(getconf=f'echo "{value}"').returncode, 0)

    def test_missing_broken_or_wrong_tools_stop_verification(self):
        self.assertEqual(self.probe().returncode, 0)
        for patch in (
            {"uname": "echo 'Linux aarch64'"},
            {"rustc": "echo 'rustc 1.100.01 (wrong)'"},
            {"agent-spec": "echo 'agent-spec 1.0.0'"},
            {"agent-spec": "echo 'agent-spec 2.0.0'; exit 1"},
            {"ael": "echo schema; exit 127"},
            {"ael": "echo truncated"},
            {"sha256sum": "echo 'wrong  -'"},
        ):
            with self.subTest(patch=patch):
                self.assertNotEqual(self.probe(**patch).returncode, 0)


class Checkout(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.git("init", "-q", "-b", "main")
        self.files = sources("DEMO-01")
        for name, body in self.files.items():
            path = self.root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(body)
        self.baseline = self.commit()
        self.project = pin(self.files, baseline=self.baseline)
        self.git("switch", "-q", "-c", "gitfab/test")
        (self.root / "src/main.rs").write_text('fn main() { println!("next"); }\n')
        self.sha = self.commit()
        self.tree = self.git("rev-parse", "HEAD^{tree}").decode().strip()

    def git(self, *args):
        # The fixture cannot invoke a user's configured helpers or signing tools.
        env = dict(os.environ, GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
        return subprocess.run(
            [
                "git",
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "core.hooksPath=/dev/null",
                *args,
            ],
            cwd=self.root,
            env=env,
            capture_output=True,
            check=True,
            timeout=12,
        ).stdout

    def commit(self):
        self.git("add", "-A")
        self.git("commit", "-qm", "local fixture")
        return self.git("rev-parse", "HEAD").decode().strip()

    def fake_runner(self, image, root, names):
        self.assertEqual(image, IMAGE)
        if names == ["increment"]:
            old = (root / "src/main.rs").read_bytes() == self.files["src/main.rs"]
            verdict = "fail" if old else "pass"
            detail = "GITFAB_BEFORE: no route" if old else "test passed"
            items = [
                {
                    "key": key,
                    "verdict": verdict,
                    "source": "tests/increment.rs",
                    "test": "read_" + key,
                    "detail": detail,
                }
                for key in ["behavior", "limits"]
            ]
            report = {
                "id": "increment",
                "state": "failed" if old else "verified",
                "passed": 0 if old else 2,
                "reviewed": 0,
                "items": items,
            }
            log = (
                b"GITFAB_BEFORE: a\nGITFAB_BEFORE: b\n0 passed; 2 failed;"
                if old
                else b"2 passed; 0 failed;"
            )
            return int(old), json.dumps(report).encode(), log
        self.assertEqual(names, ["delivery"])
        self.assertFalse((root / ".git").exists())
        self.assertEqual((root / "PRD.md").read_bytes(), self.files["PRD.md"])
        return 0, json.dumps(result()).encode(), b"ok"

    def receipt(self):
        return project_ci.execute(
            self.root, self.sha, self.project, IMAGE, SPEC, runner=self.fake_runner
        )[0]


class Integration(Checkout):
    def target(self, name="src/main.rs", text='fn main() { println!("team"); }\n'):
        self.git("switch", "main")
        (self.root / name).write_text(text)
        tip = self.commit()
        self.git("switch", "gitfab/test")
        return tip

    def test_conflicting_lines_need_a_new_two_parent_candidate(self):
        import resolution
        import runner_link

        self.assertIsNone(resolution.plan(self.root, self.project, self.sha, self.baseline, SPEC))
        target = self.target()
        item = resolution.plan(self.root, self.project, self.sha, target, SPEC)
        self.assertEqual(item["common"], self.baseline)
        self.assertEqual(item["conflicts"], ["src/main.rs"])
        view = resolution.preview(self.root, self.project, item, SPEC)
        self.assertIn("<<<<<<<", view["src/main.rs"])
        self.assertIn("team", view["src/main.rs"])
        self.assertIn("next", view["src/main.rs"])
        self.assertEqual(self.git("status", "--porcelain"), b"")
        with self.assertRaises(ValueError):
            resolution.preview(self.root, self.project, item, sha(b"stale"))
        with self.assertRaises(ValueError):
            resolution.preview(self.root, self.project, dict(item, conflicts=[]), SPEC)
        with self.assertRaises(ValueError):
            resolution.validate(view, view, item)
        fixed = {"src/main.rs": 'fn main() { println!("team next"); }\n'}
        resolution.validate(view, fixed, item)
        (self.root / "src/main.rs").write_text(fixed["src/main.rs"])
        self.git("add", "--all")
        resolution.commit(self.git, item, "resolved")
        commit = self.git("rev-parse", "HEAD").decode().strip()
        self.assertEqual(self.git("show", "-s", "--format=%P").decode().split(), [self.sha, target])
        self.assertEqual(self.git("rev-parse", "main").decode().strip(), target)
        self.assertIsNone(resolution.plan(self.root, self.project, commit, target, SPEC))
        run = {"project": self.project, "round": 1, "build": {"sha": self.sha},
               "review": {"integration": item, "verdict": "reject"}, "spec": {"digest": SPEC}}
        packet = runner_link.candidate(self.root, commit, run)
        self.assertEqual(packet["integration"], item)
        with tempfile.TemporaryDirectory() as db:
            checked = runner_link.checked_tree(db, packet, commit, self.project, merge_target=target)
            self.assertEqual(checked["src/main.rs"], fixed["src/main.rs"].encode())
        for fake in (None, self.baseline, "5" * 40):
            with tempfile.TemporaryDirectory() as db, self.assertRaises(ValueError):
                runner_link.checked_tree(db, packet, commit, self.project, merge_target=fake)
        with self.assertRaises(ValueError):
            runner_link.candidate(self.root, commit, dict(run, review=None))

    def test_implementation_sees_both_sides_and_retains_frozen_tests(self):
        import increment
        import increment_gate
        import resolution

        self.git("switch", "main")
        path = self.root / "src/main.rs"
        tail = "#[cfg(test)]\nmod tests { #[test] fn original() {} }\n"
        path.write_text("mod increment;\nfn main() {}\n" + tail)
        (self.root / "src/increment.rs").write_text("#[test] fn check() {}\n")
        self.project["baseline"] = self.commit()
        self.git("switch", "-c", "gitfab/actual")
        path.write_text('mod increment;\nfn main() { println!("one"); }\n' + tail)
        head = self.commit()
        self.git("switch", "main")
        path.write_text('mod increment;\nfn main() { println!("two"); }\n' + tail)
        target = self.commit()
        self.git("switch", "gitfab/actual")
        item = resolution.plan(self.root, self.project, head, target, SPEC)
        spec = {"body": self.project["production"]["proposal_digest"] + " " + increment_gate.digest("DEMO-01"),
                "digest": SPEC, "approved_by": "@human:team", "approval_event": "$decision"}
        args = {"project": self.project, "spec": spec, "round": 1,
                "feedback": {"reason": "integration required", "integration": item}}

        def resolve(role, context):
            before = context["current"]["src/main.rs"]
            self.assertEqual(context["integration"], item)
            self.assertNotIn("fn original()", before)
            self.assertTrue("one" in before and "two" in before)
            return {"rationale": "保留两边的输出", "edits": [{"path": "src/main.rs", "before": before,
                               "after": 'mod increment;\nfn main() { println!("one two"); }\n'}]}, {}

        with self.assertRaises(ValueError):
            increment.implement(args, lambda *_: ({"rationale": "无变化", "edits": []}, {}), self.root)
        self.assertEqual(self.git("status", "--porcelain"), b"")
        increment.implement(args, resolve, self.root)
        self.assertTrue(path.read_text().endswith(tail))
        self.git("add", "--all")
        resolution.commit(self.git, item, "fixed")
        revision = self.git("rev-parse", "HEAD").decode().strip()
        resolution.check_result(self.root, self.project, item, revision, SPEC)

    def test_only_unrelated_changes_are_carried_forward(self):
        import resolution

        target = self.target("src/app.css", "body { color: navy; }")
        item = resolution.plan(self.root, self.project, self.sha, target, SPEC)
        self.assertEqual(item["conflicts"], [])
        self.assertEqual(item["incoming"], ["src/app.css"])
        view = resolution.preview(self.root, self.project, item, SPEC)
        self.assertIn("next", view["src/main.rs"])
        self.assertIn("navy", view["src/app.css"])
        with self.assertRaises(ValueError):
            resolution.validate(view, dict(view, **{"src/app.css": "body{}"}), item)
        self.assertFalse((self.root / "src/app.css").exists())

    def test_protected_changes_or_new_test_boundaries_stop_integration(self):
        import resolution

        for path, body in (("src/main.rs", "fn main() {}\n#[cfg(test)]\n"), ("ci/verify.sh", "evil")):
            with self.subTest(path=path), self.assertRaises(ValueError):
                resolution.plan(self.root, self.project, self.sha, self.target(path, body), SPEC)


class Baseline(Checkout):
    def test_all_five_names_bind_prd_proposal_and_test(self):
        for i in range(1, 6):
            name = f"DEMO-0{i}"
            files = sources(name)
            project = pin(files, name)
            self.assertEqual(production.verify(files, project), project["production"])
            for path in files.keys() - {"src/main.rs"}:
                with self.subTest(project=name, path=path), self.assertRaises(ValueError):
                    production.verify({**files, path: files[path] + b"\n"}, project)
            for changed in (
                {"README.md": b"# Project"},
                {**files, "src/not_allowed.rs": b"fn x(){}"},
                {**files, "tests/delivery.rs": b"// @spec: delivery/other\n"},
            ):
                with self.assertRaises(ValueError):
                    production.verify(changed, project)
            with self.assertRaises(ValueError):
                production.verify(files, {**project, "id": "DEMO-06"})

    def test_clean_git_objects_only(self):
        (self.root / "PRD.md").write_text("untracked drift")
        files = production.snapshot(self.root, self.sha)
        production.verify(files, self.project)
        self.assertEqual(files["PRD.md"], self.files["PRD.md"])
        for revision in ("HEAD", "--help", self.tree, self.sha[:8]):
            with self.assertRaises(ValueError):
                production.snapshot(self.root, revision)
        for path in ("build.rs", ".cargo/config.toml", "keys/signing.key", "src/ref.rs"):
            target = self.root / path
            target.parent.mkdir(exist_ok=True)
            if path.endswith("ref.rs"):
                target.symlink_to("main.rs")
            else:
                target.write_bytes(b"not executable")
            with self.subTest(path=path), self.assertRaises(ValueError):
                production.snapshot(self.root, self.commit())
            target.unlink()

    def test_no_runner_on_drift(self):
        (self.root / "tests/delivery.rs").write_bytes(b"not the pinned test")
        with self.assertRaises(ValueError):
            project_ci.execute(
                self.root,
                self.commit(),
                self.project,
                IMAGE,
                SPEC,
                runner=lambda *_: self.fail("executed a changed test"),
            )


class Evidence(Checkout):
    def check(self, receipt):
        return delivery_checks.validate(receipt, self.project, self.sha, self.tree, SPEC, IMAGE)

    def test_exact_project_and_commit(self):
        receipt = self.receipt()
        self.assertEqual(self.check(receipt), "success")
        for name in (
            "sha",
            "baseline",
            "repo",
            "project",
            "tree",
            "proposal_digest",
            "protected_digest",
            "spec_digest",
            "source_digest",
            "platform",
            "agent_spec",
            "log_digest",
            "image",
        ):
            with self.subTest(field=name), self.assertRaises(ValueError):
                self.check({**receipt, name: "old"})
        for key, bad in (
            ("key", "other"),
            ("verdict", "skip"),
            ("source", "src/main.rs"),
            ("test", ""),
        ):
            invalid = result()
            invalid["items"][0][key] = bad
            with self.assertRaises(ValueError):
                self.check({**receipt, "reports": {"delivery": invalid}})
        self.assertEqual(
            self.check({**receipt, "verified": False, "exit_code": 101, "reports": {}}), "failure"
        )

    def test_trailing_or_missing_suite_is_not_success(self):
        data = json.dumps(result()).encode()
        for raw in (data + data, b"", b"{}", b"null", data.replace(b"verified", b"pending")):
            with self.assertRaises(ValueError):
                project_ci.parse_reports(raw, self.project["production"]["suites"])

    def test_networkless_runner_permissions(self):
        def inspect(command, **kwargs):
            self.assertTrue(
                {
                    "--network=none",
                    "--read-only",
                    "--cap-drop=ALL",
                    "--security-opt=no-new-privileges",
                    "--user=65534:65534",
                    "--platform=linux/amd64",
                    "--pull=never",
                }.issubset(command)
            )
            self.assertFalse({"--env-file", "--env", "-e", "--privileged"}.intersection(command))
            self.assertFalse(any("docker.sock" in item for item in command))
            return subprocess.CompletedProcess(command, 0)

        with patch.object(subprocess, "run", inspect):
            project_ci.run_command(IMAGE, self.root, ["delivery"])
            with self.assertRaises(ValueError):
                project_ci.run_command("tool:latest", self.root, ["delivery"])


class Checks(Checkout):
    def test_explicit_status_only(self):
        for state in ("none", "pending", "failure", "skipped", "neutral", None):
            self.assertFalse(production_ready(state, "approved"))
        self.assertFalse(production_ready("success", "changes_requested"))
        self.assertFalse(production_ready("success", "pending"))
        self.assertTrue(production_ready("success", "none"))

    def test_remote_status_is_idempotent_and_never_follows_head(self):
        receipt = self.receipt()
        repo = {"full_name": self.project["repo"]}
        pr = {
            "number": 3,
            "state": "open",
            "head": {"repo": repo, "sha": self.sha},
            "base": {"repo": repo, "ref": "main"},
        }
        statuses = []

        def call(name, tail, data=None):
            self.assertEqual(name, self.project["repo"])
            if tail == "/pulls/3":
                return pr
            if data is None:
                self.assertIn(self.sha, tail)
                return statuses
            self.assertEqual(tail, "/statuses/" + self.sha)
            statuses.insert(0, data)
            return data

        def send():
            return delivery_checks.publish(
                self.root, self.project, 3, self.sha, SPEC, IMAGE, receipt, call=call
            )

        self.assertEqual(send(), send())
        self.assertEqual(len(statuses), 1)
        pr["base"]["ref"] = "other"
        with self.assertRaises(ValueError):
            send()
        pr["base"]["ref"] = "main"
        pr["head"]["sha"] = "2" * 40
        with self.assertRaises(ValueError):
            send()
        self.assertEqual(len(statuses), 1)


class Merge(Checkout):
    def setUp(self):
        super().setUp()
        self.git("remote", "add", "origin", self.root.as_posix())
        self.git("switch", "-q", "main")
        self.git("merge", "--no-ff", "-qm", "merge", self.sha)
        self.tip = self.git("rev-parse", "HEAD").decode().strip()
        self.pr = {"number": 2, "headSha": self.sha}
        self.link = dict(
            **self.pr,
            head="gitfab/test",
            base="main",
            merged=True,
            sourceRepo="team/demo",
            targetRepo="team/demo",
            mergeSha=self.tip,
        )

    def read(self, op, ref):
        if op == "integration":
            self.assertEqual(ref, 2)
            return self.link
        self.assertEqual((op, ref), ("branch", "main"))
        return {"sha": self.tip}

    def observe(self, forge=None):
        return checked_merge(
            forge or self.read,
            self.git,
            self.project,
            self.pr,
            self.sha,
            "gitfab/test",
            {"sha": self.sha, "tree": self.tree},
        )

    def test_real_git_merge_and_wrong_target(self):
        self.assertEqual(self.observe()["targetSha"], self.tip)
        original = self.link
        for field, value in (
            ("headSha", self.tip),
            ("base", "dev"),
            ("head", "main"),
            ("merged", False),
            ("sourceRepo", "fork/demo"),
            ("number", 1),
            ("mergeSha", self.sha),
        ):
            self.link = {**original, field: value}
            with self.subTest(field=field), self.assertRaises(ValueError):
                self.observe()

    def test_changed_files_not_releasable_even_if_reviewed_head_is_ancestor(self):
        (self.root / "src/main.rs").write_text("fn main() {}")
        self.tip = self.commit()
        self.link["mergeSha"] = self.tip
        with self.assertRaisesRegex(ValueError, "tree"):
            self.observe()

    def test_concurrent_merge_and_unrelated_history(self):
        branches = iter([self.tip, self.baseline])
        with self.assertRaisesRegex(ValueError, "moved"):
            self.observe(lambda op, ref: self.link if op == "integration" else {"sha": next(branches)})
        self.tip = self.baseline
        self.link["mergeSha"] = self.tip
        self.git("branch", "-f", "old", self.baseline)
        self.git("switch", "-q", "old")
        self.git("branch", "-f", "main", self.baseline)
        with self.assertRaises(subprocess.CalledProcessError):
            self.observe()


if __name__ == "__main__":
    unittest.main()
