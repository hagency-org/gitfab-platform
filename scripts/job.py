"""One durable worker operation. No interactive shell and no trust in task-supplied paths."""

import hashlib
import json
import os
import re
import shlex
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from urllib.parse import urlencode

import delivery_checks
import check_observation
import project_ci
import publication
import recovery
import resolution
import runner_link
from check_observation import gitcode_confirm, verify_progress
from forge_state import checked_merge, observe_pull, production_ready
from inventory import graph
from order_checks import OrderError, toolchain
from order_checks import verify as verify_order
from scaffold import inspect_tree, pending_prd, test_fixture_layer
from setup import REPO, fixture_digest, sha

import production


def configure(home, binary, current, config):
    """Bind a fresh, single-operation worker process to its private state."""
    global HOME, BIN, RUN, CFG, PROJECT, ID, DEMO, ROUND, LIVE, PRODUCTION, CI_IMAGE
    global BACKEND, REPO_NAME, TARGET, UPSTREAM, WORK, OUT, FIX, BRANCH, TAG
    global ENV, PLATFORM, PLATFORM_ARGS, LOG
    os.umask(0o077)
    HOME = Path(home).resolve()
    BIN = Path(binary).resolve()
    RUN = current
    CFG = config
    PROJECT = RUN["project"]
    ID = RUN["id"]
    DEMO = PROJECT["id"]
    ROUND = RUN["round"]
    LIVE = CFG["mode"] == "live"
    PRODUCTION = PROJECT.get("production") is not None
    CI_IMAGE = os.environ.get("GITFAB_PROJECT_CI_IMAGE", "")
    BACKEND = PROJECT["backend"]
    REPO_NAME = PROJECT["repo"]
    TARGET = "github.com" if BACKEND == "github" else "gitcode.com"
    UPSTREAM = f"https://{TARGET}/{REPO_NAME}"
    WORK = HOME / "work" / ID
    OUT = HOME / "artifacts" / ID
    OUT.mkdir(parents=True, exist_ok=True)
    WORK.parent.mkdir(parents=True, exist_ok=True)
    FIX = REPO / "acceptance" / "fixtures" / DEMO
    BRANCH = f"gitfab/{ID}"
    TAG = "v1." + str(int(ID[3:11], 16)) + "." + str(ROUND)
    # Limit build tools and credentials to their own processes. Keep deployment profiles distinct.
    ENV = {
        k: v
        for k, v in os.environ.items()
        if k
        in {
            "PATH",
            "HOME",
            "TMPDIR",
            "USER",
            "LANG",
            "DOCKER_HOST",
            "DOCKER_CONTEXT",
            "DOCKER_CONFIG",
            "XDG_RUNTIME_DIR",
            "SSH_AUTH_SOCK",
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "http_proxy",
            "https_proxy",
            "GITFAB_MODEL_CONFIG",
            "GITFAB_GITHUB_AUTH",
            "GITFAB_GITCODE_TOKEN_FILE",
            "GITFAB_GITHUB_TOKEN_FILE",
            "GITFAB_SYFT_IMAGE",
        }
    }
    ENV.update(
        GIT_TERMINAL_PROMPT="0",
        GITFAB_INSTANCE=hashlib.sha256(str(HOME).encode()).hexdigest()[:10],
        NO_PROXY="127.0.0.1,localhost,::1",
        no_proxy="127.0.0.1,localhost,::1",
        PYTHONDONTWRITEBYTECODE="1",
    )
    PLATFORM = CFG.get("platform")
    PLATFORM_ARGS = ["--platform", PLATFORM] if PLATFORM else []
    LOG = HOME / "logs"
    LOG.mkdir(exist_ok=True)
    LOG = LOG / (ID + "-" + str(RUN["version"]) + ".log")


def require(condition, why):
    if not condition:
        raise ValueError(why)


def write(file, content):
    raw = (
        content
        if isinstance(content, bytes)
        else content.encode()
        if isinstance(content, str)
        else (json.dumps(content, ensure_ascii=False, sort_keys=True, indent=2) + "\n").encode()
    )
    temp = file.with_suffix(file.suffix + ".tmp")
    temp.write_bytes(raw)
    temp.replace(file)
    return sha(raw)


def link(name):
    return CFG["public_url"].rstrip("/") + "/api/artifact?" + urlencode({"run": ID, "name": name})


def scrub_output(data):
    hidden = re.compile(
        rb"(?i)(authorization|bearer |password|[_-]token|api[_-]?key|private key|gh[pousr]_|github_pat_|https?://[^\s/]+@)"
    )
    return b"\n".join(b"[redacted]" if hidden.search(line) else line for line in data.split(b"\n"))


def run(*cmd, cwd=None, data=None, ok=(0,), env=None, timeout=600):
    proc = subprocess.run(
        [str(s) for s in cmd], input=data, cwd=cwd, env=env or ENV, capture_output=True, timeout=timeout, check=False
    )
    if proc.returncode not in ok:
        with LOG.open("ab") as log:
            # A remote transport can echo tokens, input, or provider response bodies on either stream.
            log.write(f"{Path(cmd[0]).name} exited {proc.returncode}\n".encode())
        raise ValueError(f"{Path(cmd[0]).name} failed ({proc.returncode})")
    return proc.stdout


def git(*args, cwd=None):
    return run(
        "git",
        "-c",
        "user.name=GitFab Worker",
        "-c",
        "user.email=worker@localhost",
        "-c",
        "http.followRedirects=false",
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "commit.gpgSign=false",
        "-c",
        "credential.helper=",
        "-c",
        "credential.helper=!" + shlex.quote(str(REPO / "scripts/gitfab-git-credential")),
        *args,
        cwd=WORK if cwd is None else cwd,
    )


def check_lease():
    if PRODUCTION and os.environ.get("GITFAB_OFFICE_TRANSPORT"):
        import courier
        courier.check_lease()


def forge(op, *args, allow_failure=False):
    if op in ("pull", "release"):
        check_lease()
    require(LIVE, "external Git disabled during rehearsal")
    token = ENV.get(
        "GITFAB_" + BACKEND.upper() + "_TOKEN_FILE",
        str(Path.home() / ".config/gitfab" / (BACKEND + "-token")),
    )
    result = json.loads(
        run(
            BIN / "gitfab-forge",
            "--backend",
            BACKEND,
            op,
            REPO_NAME,
            *args,
            ok=(0, 1) if allow_failure else (0,),
            env=dict(ENV, GITFAB_TOKEN_FILE=token),
        )
    )
    require("error" not in result, "forge operation failed")
    return result


def adapter(role, context, cwd):
    if RUN.get("order") is not None:
        from room_jobs import service_adapter

        # The service adapter reads only the frozen scaffold and the current candidate.
        origin = Path.cwd()
        try:
            os.chdir(cwd)
            return service_adapter(HOME, BIN, RUN, CFG, role, context)
        finally:
            os.chdir(origin)
    # An operator installs each adapter once, outside all worktrees. Never run model-generated commands.
    program = Path(CFG[role]).resolve(strict=True)
    require(
        not program.is_relative_to(WORK) and not program.is_relative_to(OUT), "invalid adapter location"
    )
    safe = {
        k: v
        for k, v in ENV.items()
        if k in {"PATH", "HOME", "LANG", "USER", "TMPDIR", "GITFAB_MODEL_CONFIG"}
    }
    data = json.dumps(context, ensure_ascii=False).encode()
    raw = run(program, cwd=cwd, data=data, env=safe, timeout=CFG["timeout_secs"])
    require(len(raw) <= 16384, "oversized adapter result")
    result = json.loads(raw)
    agent = result["agent"]
    require(
        agent["role"] == role
        and set(agent) == {"model", "requested_model", "role", "prompt_digest", "response_digest"}
        and all(re.fullmatch("[a-zA-Z0-9@_./:-]{1,150}", agent[s]) for s in ("model", "requested_model"))
        and all(
            re.fullmatch("sha256:[0-9a-f]{64}", agent[s]) for s in ("prompt_digest", "response_digest")
        ),
        "bad model metadata",
    )
    return result


def validate_tree():
    require(
        not any(p.is_symlink() for p in WORK.rglob("*") if ".git" not in p.parts), "symlink in candidate"
    )
    for path in WORK.rglob("*"):
        if ".git" in path.parts or not path.is_file():
            continue
        require(
            path.name not in (".env", ".gitmodules", ".gitattributes")
            and path.suffix not in (".key", ".pem", ".p12"),
            "private or unsafe candidate file",
        )
        require(path.stat().st_size < 10_000_000, "oversized candidate file")
        if path.name not in ("Cargo.lock",) and path.stat().st_size < 2_000_000:
            data = path.read_bytes()
            require(
                not re.search(
                    rb"-----BEGIN (?:[A-Z ]+ )?PRIVATE KEY|github_pat_[A-Za-z0-9_]{20}|ghp_[A-Za-z0-9]{25}",
                    data,
                ),
                "credential in candidate",
            )
    require(
        (WORK / "PRD.md").is_file() and sha((WORK / "PRD.md").read_bytes()) == PROJECT["prd_digest"],
        "PRD changed",
    )


def checkout():
    if not WORK.exists():
        if LIVE:
            require(
                forge("branch", PROJECT["branch"])["sha"] == PROJECT["baseline"], "remote baseline moved"
            )
            git(
                "clone",
                "--no-tags",
                "--no-checkout",
                "--single-branch",
                "--branch",
                PROJECT["branch"],
                UPSTREAM + ".git",
                WORK,
                cwd=HOME,
            )
            inspect_tree(WORK, PROJECT)
        else:
            git("clone", "--no-local", "--no-tags", HOME / "sources" / DEMO, WORK, cwd=HOME)
        git("switch", "-c", BRANCH, PROJECT["baseline"])
    require(git("branch", "--show-current").decode().strip() == BRANCH, "wrong checkout")
    status = git("status", "--porcelain=v1", "-z", "--untracked-files=all")
    require(
        not status
        or (
            LIVE
            and ROUND == 0
            and not RUN["build"]
            and pending_prd(WORK, PROJECT, git("rev-parse", "HEAD").decode().strip(), status)
        ),
        "uncommitted files require operator inspection",
    )
    git("merge-base", "--is-ancestor", PROJECT["baseline"], "HEAD")


def materialize(root, commit):
    # Only files tracked by the approved commit can enter the Docker build context.
    files = git("ls-tree", "-r", "-z", commit).split(b"\0")
    for record in files:
        if not record:
            continue
        meta, filename = record.split(b"\t", 1)
        mode, kind, obj = meta.split()
        require(kind == b"blob" and mode in (b"100644", b"100755"), "invalid checkout mode")
        dest = root / filename.decode()
        require(dest.resolve().is_relative_to(root.resolve()), "invalid checkout path")
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_bytes(git("cat-file", "blob", obj.decode()))
        dest.chmod(0o755 if mode == b"100755" else 0o644)


def docker_test(commit, tree):
    # The test stage executes on Linux. Do not mount the host workspace, Git configuration or credentials.
    template = """FROM rust:1.99.0-bookworm@sha256:114c7a4425406451c2866b6aafe69fe29b1b298832db1277d411ac73c82d04d6 AS catalog
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
RUN mkdir -p src && touch src/main.rs && cargo metadata --locked --filter-platform "$(rustc -vV | sed -n 's/^host: //p')" --format-version 1 > /cargo.json && rm src/main.rs
FROM catalog AS tests
COPY src ./src
# TEST_FIXTURES
ARG TEST_RUN
RUN --network=none echo "$TEST_RUN" && echo "GF_ARCH=$(uname -m)" && echo "GF_RUST=$(rustc -V)" && cargo test --locked --offline && touch /passed
FROM scratch
COPY --from=catalog /cargo.json /
COPY --from=tests /passed /
"""
    template = template.replace("# TEST_FIXTURES", test_fixture_layer(tree, FIX, DEMO))
    result = {
        "command": "cargo test --locked --offline",
        "target": "linux",
        "sha": commit,
        "spec_digest": RUN["spec"]["digest"],
        "cases_digest": PROJECT["tests_digest"],
        "round": ROUND,
    }
    with tempfile.TemporaryDirectory(dir=HOME) as output:
        p = subprocess.run(
            [
                "docker",
                "build",
                *PLATFORM_ARGS,
                "--progress=plain",
                "-f",
                "-",
                "--build-arg",
                f"TEST_RUN={ID}-{ROUND}-{os.urandom(12).hex()}",
                "--output",
                f"type=local,dest={output}",
                str(tree),
            ],
            env=ENV,
            input=template.encode(),
            check=False,
            capture_output=True,
            timeout=600,
        )
        if p.returncode == 0:
            require((Path(output) / "passed").is_file(), "test stage incomplete")
            result["cargo"] = graph(
                json.loads((Path(output) / "cargo.json").read_bytes()),
                (tree / "Cargo.lock").read_bytes(),
            )
    result["exit_code"] = p.returncode
    log = p.stdout + p.stderr
    # Never retain HTTP responses or credentials from a registry or build command.
    LOG.write_bytes(scrub_output(log))
    result["log_digest"] = sha(log)
    for field, pattern in [
        ("machine", rb"GF_ARCH=([a-zA-Z0-9_]+)"),
        ("rustc", rb"GF_RUST=(rustc [^\r\n]+)"),
    ]:
        match = re.search(pattern, log)
        require(match, "missing " + field + " in test output")
        result[field] = match.group(1).decode()
    result["container_engine"] = (
        run("docker", "version", "--format", "{{.Server.Version}}").decode().strip()
    )
    result["buildx"] = run("docker", "buildx", "version").decode().strip()
    result["runner"] = (
        run("docker", "info", "--format", "{{.OSType}}/{{.Architecture}}").decode().strip()
    )
    result["execution_mode"] = RUN["mode"]
    result["platform"] = PLATFORM
    if PLATFORM:
        require(
            result["machine"] == {"linux/amd64": "x86_64", "linux/arm64": "aarch64"}[PLATFORM],
            "test CPU mismatch",
        )
    result["summaries"] = re.findall(r"test result: [^\n]{0,170}", log.decode(errors="replace"))
    if p.returncode != 0:
        require(
            b"test result: FAILED" in log or b"could not compile" in log,
            "Linux test build failed; inspect private log",
        )
        result["passed"] = False
        return result
    require(
        any(re.search(r"ok\. [1-9][0-9]* passed", line) for line in result["summaries"]),
        "no passing unit tests",
    )
    image = f"gitfab-test/{ID}:r{ROUND}"
    run(
        "docker",
        "build",
        *PLATFORM_ARGS,
        "--quiet",
        "--tag",
        image,
        "--label",
        "org.hagency.gitfab.project=" + DEMO,
        "--label",
        "org.hagency.gitfab.tag=" + TAG,
        "--label",
        "org.hagency.gitfab.commit=" + commit,
        "--build-arg",
        "GITFAB_RELEASE=" + TAG,
        "--build-arg",
        "GITFAB_COMMIT=" + commit,
        tree,
    )
    result["tested_image"] = run("docker", "image", "inspect", "-f", "{{.Id}}", image).decode().strip()
    result["image_platform"] = (
        run("docker", "image", "inspect", "-f", "{{.Os}}/{{.Architecture}}", result["tested_image"])
        .decode()
        .strip()
    )
    require(not PLATFORM or result["image_platform"] == PLATFORM, "wrong architecture")
    blackbox = json.loads(
        run(
            sys.executable,
            REPO / "acceptance/lib/container_check.py",
            FIX / "cases.json",
            result["tested_image"],
            "--release",
            TAG,
            "--sha",
            commit,
            ok=(0, 1),
        )
    )
    result["blackbox"] = blackbox
    cases = blackbox["sections"]
    result["passed"] = bool(cases) and all(not section["failed"] for section in cases.values())
    if LIVE and DEMO == "DEMO-03" and result["passed"]:
        # The frozen cases cover the CLI only. Execute the binary and its server
        # independently, without granting generated Rust tests process capabilities.
        probe = json.loads(
            run(
                sys.executable,
                REPO / "scripts/mdcheck_probe.py",
                result["tested_image"],
                TAG,
                commit,
                ok=(0, 1),
            )
        )
        require(
            probe["image"] == result["tested_image"]
            and probe["sha"] == commit
            and probe["release"] == TAG
            and len(probe["observations"]) == 17
            and probe["ok"] is (not probe["failed"]),
            "unbound mdcheck probe",
        )
        result["mdcheck_probe"] = probe
        result["passed"] = probe["ok"]
    return result


def approved_prd():
    if PRODUCTION:
        source = git("show", PROJECT["baseline"] + ":PRD.md")
    else:
        source = (FIX / f"PRD-{DEMO}-v1.md").read_bytes()
    require(sha(source) == PROJECT["prd_digest"], "incorrect PRD digest")
    return source


def public_metadata(commit, report):
    return publication.Publication(DEMO, ID, ROUND, TAG, commit, RUN["spec"]["digest"], report)


def target_plan(head):
    name = PROJECT["branch"]
    target = forge("branch", name)["sha"]
    require(production.SHA.fullmatch(target), "invalid target")
    if target == PROJECT["baseline"]:
        return None
    git("fetch", "--no-tags", "origin", "refs/heads/" + name)
    require(git("rev-parse", "FETCH_HEAD").decode().strip() == target == forge("branch", name)["sha"],
            "target changed during integration")
    return resolution.plan(WORK, PROJECT, head, target, RUN["spec"]["digest"])


def execute():
    checkout()
    previous = RUN["build"]
    old = git("rev-parse", "HEAD").decode().strip()
    base = previous["sha"] if previous else PROJECT["baseline"]
    integration = (RUN.get("review") or {}).get("integration")
    if integration is not None:
        require(PRODUCTION and ROUND > 0 and previous and RUN["review"]["verdict"] == "reject"
                and integration == target_plan(base), "stale integration request")
    title = f"Implement {DEMO} for {ID} round {ROUND}"
    model_file = OUT / f"implementer-{ROUND}.json"
    if old == base:
        if LIVE:
            prd = approved_prd()
            require(sha(prd) == PROJECT["prd_digest"], "incorrect local PRD")
            if not (WORK / "PRD.md").exists():
                write(WORK / "PRD.md", prd)
            validate_tree()
            previous_tests = None
            if previous:
                prior = (OUT / f"tests-{ROUND - 1}.json").read_bytes()
                require(sha(prior) == previous["report_digest"], "previous results changed")
                previous_tests = json.loads(prior)
            result = adapter(
                "implementer",
                {
                    "spec": RUN["spec"],
                    "project": PROJECT,
                    "round": ROUND,
                    "previous_tests": previous_tests,
                    "feedback": RUN["review"],
                    "modules": RUN["modules"],
                },
                WORK,
            )
            require(result["status"] == "implemented", "implementer blocked")
            write(model_file, result["agent"])
            require(git("rev-parse", "HEAD").decode().strip() == old, "adapter may not commit")
        else:
            # This is a fixture replay, never reported as an LLM run.
            for f in (REPO / "demos" / DEMO).iterdir():
                # Keep verifier inputs and local receipts out of the delivery tree.
                if f.name.startswith(".git") or f.name in {"target", "milestones", ".agent-spec", ".ael"}:
                    continue
                if f.is_dir():
                    shutil.copytree(
                        f,
                        WORK / f.name,
                        dirs_exist_ok=True,
                        ignore=shutil.ignore_patterns("target", ".git"),
                    )
                else:
                    shutil.copyfile(f, WORK / f.name)
            write(
                WORK / "IMPLEMENTATION.md",
                f"# {DEMO} · local fixture\n\nSpec {RUN['spec']['digest']} · round {ROUND}\n",
            )
        validate_tree()
        git("add", "--all")
        if integration is not None:
            resolution.commit(git, integration, title)
        else:
            require(git("diff", "--cached", "--name-only"), "agent made no changes")
            git("commit", "-m", title)
    else:
        require(
            git("log", "-1", "--format=%s").decode().strip()
            == title
            and git("show", "-s", "--format=%P", "HEAD").decode().split()
            == ([base, integration["target"]] if integration is not None else [base]),
            "unexpected candidate after restart",
        )
    commit = git("rev-parse", "HEAD").decode().strip()
    if PRODUCTION:
        # Nothing from the candidate is compiled before the original test inputs,
        # build rules and allowed files have been revalidated.
        production.verify(production.snapshot(WORK, commit), PROJECT)
        if integration is not None:
            resolution.check_result(WORK, PROJECT, integration, commit, RUN["spec"]["digest"])
    patch = git("diff", "--no-ext-diff", PROJECT["baseline"], commit)
    require(len(patch) <= 4_000_000, "diff exceeds review limit")
    write(OUT / f"changes-{ROUND}.diff", patch)
    name = f"tests-{ROUND}.json"
    remote = PRODUCTION and os.environ.get("GITFAB_RUNNER_TRANSPORT")
    if remote:
        tests = runner_link.test_project(WORK, commit, RUN, CI_IMAGE)
        tests["linux_report_digest"] = sha(runner_link.encode(tests))
    else:
        with tempfile.TemporaryDirectory(dir=HOME) as tree:
            materialize(Path(tree), commit)
            tests = docker_test(commit, Path(tree))
    if LIVE:
        tests["agent"] = json.loads(model_file.read_bytes())
        # Retain only bounded compiler/test diagnostics to help a later rework.
        if tests["exit_code"] and not remote:
            diagnostics = LOG.read_text(errors="replace")[-5000:]
            tests["diagnostics"] = "\n".join(
                line
                for line in diagnostics.splitlines()
                if "https://" not in line and "http://" not in line
            )
    if RUN.get("order") is not None:
        tests["agent_spec"] = verify_order(RUN, tests, commit, OUT)
        tests["passed"] = tests["passed"] and tests["agent_spec"]["automatic_passed"]
    if PRODUCTION and not remote:
        receipt, diagnostics = project_ci.execute(
            WORK, commit, PROJECT, CI_IMAGE, RUN["spec"]["digest"]
        )
        write(LOG.with_suffix(".project.log"), diagnostics)
        tests["project_ci"] = receipt
        tests["passed"] = tests["passed"] and receipt["verified"]
    if integration is not None:
        require(not remote or tests.get("integration") == integration, "unverified integration")
        tests["integration"] = integration
    digest = write(OUT / name, tests)
    checks = "none"
    review = "none"
    if LIVE:
        require(
            git("remote", "get-url", "--push", "origin").decode().strip() == UPSTREAM + ".git",
            "push target changed",
        )
        public = public_metadata(commit, digest)
        write(OUT / "pr.md", public.pull())
        check_lease()
        git("push", "origin", f"{commit}:refs/heads/{BRANCH}")
        pr = forge(
            "pull",
            "--head",
            BRANCH,
            "--base",
            PROJECT["branch"],
            "--title",
            f"{DEMO} · 第 {ROUND + 1} 轮",
            "--body-file",
            OUT / "pr.md",
        )
        if PRODUCTION and BACKEND == "github":
            delivery_checks.publish(
                WORK, PROJECT, pr["number"], commit, RUN["spec"]["digest"], CI_IMAGE,
                tests["project_ci"],
            )
        pr, checks, review = observe_pull(
            forge, pr, BRANCH, commit, independent=production.linux_policy(PROJECT)
        )
        pr_url = pr["url"]
        commit_url = UPSTREAM + "/commit/" + commit
    else:
        git("push", "origin", f"{commit}:refs/heads/{BRANCH}")
        pr = {
            "mode": "rehearsal",
            "note": "Local branch comparison only. No external pull request.",
            "base": PROJECT["baseline"],
            "head": commit,
            "diff": link(f"changes-{ROUND}.diff"),
        }
        pr_url = link(f"comparison-{ROUND}.json")
        commit_url = link(f"changes-{ROUND}.diff")
    write(OUT / f"comparison-{ROUND}.json", pr)
    return dict(
        sha=commit,
        **({"agent": tests["agent"]} if RUN.get("order") is not None else {}),
        report_digest=digest,
        tests_passed=tests["passed"],
        branch=BRANCH,
        pr=pr_url,
        commit_url=commit_url,
        report=link(name),
        checks=checks,
        platform_review=review,
    )


def validate_build():
    b = RUN["build"]
    commit = b["sha"]
    require(git("rev-parse", "HEAD").decode().strip() == commit, "HEAD differs from tested commit")
    report = (OUT / f"tests-{ROUND}.json").read_bytes()
    require(sha(report) == b["report_digest"], "test report changed")
    tests = json.loads(report)
    require(
        tests["sha"] == commit
        and tests["spec_digest"] == RUN["spec"]["digest"]
        and tests["cases_digest"] == PROJECT["tests_digest"],
        "test provenance mismatch",
    )
    if PRODUCTION:
        tree = git("rev-parse", commit + "^{tree}").decode().strip()
        result = delivery_checks.validate(
            tests["project_ci"], PROJECT, commit, tree, RUN["spec"]["digest"], CI_IMAGE
        )
        require(result == "success" or not tests["passed"], "project check failed")
    diff = git("diff", "--no-ext-diff", PROJECT["baseline"], commit)
    require(diff == (OUT / f"changes-{ROUND}.diff").read_bytes(), "review patch changed")
    return tests, diff


def linux_record(pull, tests, *, merged):
    """Read the PR twice against the validated, locally held project receipt."""
    import gitcode_linux

    require(LIVE and PRODUCTION and BACKEND == "gitcode" and production.linux_policy(PROJECT),
            "independent Linux policy not selected")
    require(pull["headSha"] == tests["sha"] and tests["passed"] is True, "wrong tested candidate")
    row = gitcode_linux.snapshot(
        PROJECT, pull["number"], BRANCH, tests["sha"], tests["project_ci"],
        merged=merged, fetch=check_observation.read,
    )
    require(row["url"] == RUN["build"]["pr"] == pull["url"], "wrong GitCode PR")
    return row["platform_review"], row.get("gitcode_check")


def review():
    tests, diff = validate_build()
    b = RUN["build"]
    binding = {"spec_digest": RUN["spec"]["digest"], "sha": b["sha"], "report_digest": b["report_digest"]}
    checks = b["checks"]
    platform_review = b["platform_review"]
    evidence = None
    independent = production.linux_policy(PROJECT)
    if LIVE and independent:
        require(checks == "none", "unexpected platform checks for independent testing")
        if tests["passed"]:
            pull = json.loads((OUT / f"comparison-{ROUND}.json").read_text())
            platform_review, evidence = linux_record(pull, tests, merged=False)
    elif LIVE:
        pull = json.loads((OUT / f"comparison-{ROUND}.json").read_text())
        for wait in (0, 2, 4, 8, 12, 15):
            time.sleep(wait)
            remote = forge("checks", pull["number"], allow_failure=True)
            current = forge("review", pull["number"], allow_failure=True)
            if PRODUCTION:
                require(remote["number"] == current["number"] == pull["number"], "wrong PR")
            require(remote["headSha"] == b["sha"] == current["headSha"], "upstream PR changed")
            checks = remote["checks"]
            platform_review = current["review"]
            if checks != "pending" and (not PRODUCTION or checks != "none"):
                break
        if PRODUCTION and BACKEND == "gitcode" and tests["passed"] and production_ready(checks, platform_review):
            evidence = gitcode_confirm(
                PROJECT, pull["number"], BRANCH, b["sha"], tests["project_ci"], merged=False
            )
            if evidence is None:
                checks = "pending"
    if LIVE:
        binding.update(checks=checks, platform_review=platform_review)
    ready = (
        evidence is not None and checks == "none" and platform_review in {"none", "approved"}
        if independent else production_ready(checks, platform_review)
    )
    if not tests["passed"] or checks == "failure" or platform_review == "changes_requested":
        reason = "冻结测试或平台审查未通过，请核对测试报告并修改。"
        if tests.get("mdcheck_probe", {}).get("failed"):
            reason = "补充容器测试未通过，请核对 mdcheck_probe 中列出的具体用例。"
        decision = {"verdict": "reject", "reason": reason}
    elif checks == "pending" or (PRODUCTION and not ready):
        message = "等待平台检查完成。"
        if independent:
            message = "请核对 GitCode 当前提交的合入条件、待处理审查与独立 Linux 测试回执。处理后可恢复审查。"
        elif PRODUCTION and BACKEND == "gitcode":
            message = "请核对 GitCode 当前提交的 delivery.yml 运行记录和 PR 状态。检查通过后，在原讨论串请求恢复审查。"
        decision = {"verdict": "blocked", "reason": message}
    elif LIVE:
        if PRODUCTION and BACKEND == "github":
            delivery_checks.confirm(
                PROJECT, pull["number"], BRANCH, b["sha"], tests["project_ci"], merged=False
            )
        integration = target_plan(b["sha"]) if PRODUCTION else None
        if integration is not None:
            decision = {
                "verdict": "reject", "integration": integration,
                "reason": "目标分支已有更新。请保留双方改动，解决列出的冲突后重新测试并独立审查。",
            }
        else:
            extra = {}
            if PRODUCTION and DEMO == "DEMO-02" and RUN.get("order"):
                import task_browser

                extra = task_browser.review(HOME, BIN / "gitfab", RUN, tests)
            with tempfile.TemporaryDirectory(dir=HOME) as temp:
                decision = adapter(
                    "reviewer",
                    {
                        "spec": RUN["spec"],
                        "diff": diff.decode(errors="replace"),
                        "prd": approved_prd().decode(),
                        "tests": tests,
                        "binding": binding,
                        **extra,
                    },
                    temp,
                )
                require(all(decision.get(k) == v for k, v in binding.items()), "reviewer binding mismatch")
                decision = {k: decision[k] for k in ["verdict", "reason", "agent"]}
    else:
        require(diff and tests["exit_code"] == 0 and tests["blackbox"]["ok"], "fixture check incomplete")
        decision = {
            "verdict": "approve",
            "reason": "隔离演练的规则审查已核对差异、锁定测试与黑盒报告。尚未使用独立模型。",
        }
    result = dict(**decision, **binding)
    if evidence is not None:
        # The worker owns this observation. Never ask the model to supply or echo it.
        result["gitcode_check"] = evidence
    write(OUT / f"review-{ROUND}.json", result)
    return result


def observe_tag(tag, commit, publish):
    """Check one exact lightweight tag on both sides of the publication call."""
    ref = "refs/tags/" + tag
    expected = f"{commit}\t{ref}\n".encode()
    existing = git("ls-remote", "origin", ref)
    require(existing in (b"", expected), "existing tag changed or unexpected reference")
    url = publish()
    require(git("ls-remote", "origin", ref) == expected, "published tag mismatch")
    return url, {
        "schema": "gitfab.tag-probe.v1", "tag": tag, "sha": commit,
        "before": "matching" if existing else "absent", "after": "matching",
    }


def release():
    publication.validate_order(DEMO, ID, ROUND, TAG)
    tests, _ = validate_build()
    b = RUN["build"]
    require(
        tests["passed"]
        and RUN["review"]["verdict"] == "approve"
        and json.loads((OUT / f"review-{ROUND}.json").read_text()) == RUN["review"],
        "review not valid",
    )
    commit = b["sha"]
    public = public_metadata(commit, b["report_digest"])
    archive = git("archive", "--format=tar.gz", "--prefix=source/", commit)
    digest = write(OUT / "release.tar.gz", archive)
    write(
        OUT / "release.md",
        publication.private_report(
            public, RUN["input"]["request"], RUN["review"]["reason"], digest, live=LIVE,
        ),
    )
    install = publication.installer(public, digest)
    write(OUT / "install.sh", install)
    (OUT / "install.sh").chmod(0o700)
    if LIVE:
        require(
            tests.get("agent", {}).get("role") == "implementer"
            and RUN["review"].get("agent", {}).get("role") == "reviewer",
            "independent reviewers required",
        )
        pull = json.loads((OUT / f"comparison-{ROUND}.json").read_text())
        independent = production.linux_policy(PROJECT)
        if independent:
            require(
                PRODUCTION and b["checks"] == RUN["review"]["checks"] == "none"
                and b["platform_review"] == RUN["review"]["platform_review"]
                and RUN["review"]["gitcode_check"]["review"] == b["platform_review"],
                "unexpected PR status for independent checks",
            )
        else:
            latest = forge("checks", pull["number"], allow_failure=True)
            current = forge("review", pull["number"], allow_failure=True)
            require(
                latest["headSha"] == commit == current["headSha"]
                and latest["checks"] in ("none", "success")
                and current["review"] != "changes_requested",
                "upstream status changed",
            )
            if PRODUCTION:
                require(
                    production_ready(latest["checks"], current["review"])
                    and latest["number"] == current["number"] == pull["number"],
                    "production checks not ready",
                )
        if PRODUCTION:
            merge = checked_merge(forge, git, PROJECT, pull, commit, BRANCH, tests["project_ci"])
            merge.update(
                project=DEMO, baseline=PROJECT["baseline"], spec_digest=RUN["spec"]["digest"],
                source_digest=tests["project_ci"]["source_digest"], report_digest=b["report_digest"],
            )
            if not independent:
                merge.update(checks=latest["checks"], review=current["review"])
        require(
            git("remote", "get-url", "origin").decode().strip() == UPSTREAM + ".git",
            "wrong release target",
        )

        def publish():
            if PRODUCTION and BACKEND == "github":
                merge["github_check"] = delivery_checks.confirm(
                    PROJECT, pull["number"], BRANCH, commit, tests["project_ci"], merged=True
                )
            elif independent:
                import gitcode_linux

                review_state, proof = linux_record(pull, tests, merged=True)
                gitcode_linux.verify_progress(RUN["review"].get("gitcode_check"), proof)
                require(
                    proof and proof["review"] == review_state and proof["tree"] == merge["tree"],
                    "GitCode release does not match the merged tree or review",
                )
                merge.update(checks="none", review=review_state, gitcode_check=proof)
            elif PRODUCTION and BACKEND == "gitcode":
                native = gitcode_confirm(
                    PROJECT, pull["number"], BRANCH, commit, tests["project_ci"], merged=True
                )
                verify_progress(RUN["review"].get("gitcode_check"), native)
                merge["gitcode_check"] = native
            # Only the validated public projection crosses the forge boundary.
            with tempfile.TemporaryDirectory(dir=OUT) as stage:
                notes = Path(stage) / "notes.md"
                write(notes, public.release())
                return forge("release", "--tag", TAG, "--target", commit, "--notes-file", notes)["url"]

        url, observation = observe_tag(TAG, commit, publish)
        if PRODUCTION:
            # This file is hashed by the release and included in the signed bundle.
            write(OUT / "integration.json", {**merge, "tagProbe": observation})
    else:
        existing = git("tag", "--list", TAG).strip()
        if not existing:
            git("tag", TAG, commit)
        require(git("rev-parse", TAG).decode().strip() == commit, "reused tag points to another commit")
        git("push", "origin", "refs/tags/" + TAG)
        url = link("release.tar.gz")
    names = ["release.md", "release.tar.gz", "install.sh"]
    if PRODUCTION:
        names.append("integration.json")
    for i in range(ROUND + 1):
        names.extend(
            [f"tests-{i}.json", f"review-{i}.json", f"changes-{i}.diff", f"comparison-{i}.json"]
        )
    return {
        "tag": TAG,
        "sha": commit,
        "url": url,
        "archive_digest": digest,
        "files": {name: sha((OUT / name).read_bytes()) for name in names},
    }


def remote_deploy(rollback, *, restore=False):
    tests, _ = validate_build()
    release = RUN["release"]
    require(
        tests["passed"] and release["sha"] == tests["sha"]
        and release["archive_digest"] == sha((OUT / "release.tar.gz").read_bytes())
        and release["files"]["integration.json"] == sha((OUT / "integration.json").read_bytes()),
        "release changed after approval",
    )
    operation = "restore" if restore else "rollback" if rollback else "deploy"
    request = runner_link.binding(RUN, operation, release["sha"], CI_IMAGE)
    if rollback:
        current = RUN["rollback"] if restore else RUN["deployment"]
        request.update(receipt_id=current["receipt_id"], previous=current["previous"])
        if restore:
            require(current["previous"]==RUN["deployment"]["tag"],"wrong restore version")
            request.update(target=RUN["deployment"]["receipt_id"],tested_image=tests["tested_image"])
    else:
        request.update(tested_image=tests["tested_image"], report=tests["linux_report_digest"])
    check_lease()
    result = runner_link.exchange(request)
    with tempfile.TemporaryDirectory(dir=HOME) as temp:
        directory = Path(temp)
        deployment = runner_link.restore_evidence(directory, request, result)
        sbom = next(directory.glob("*.spdx.json"))
        run(BIN / "gitfab", "verify-sbom", "--keys", HOME / "keys", sbom)
        for artifact in directory.iterdir():
            write(OUT / artifact.name, artifact.read_bytes())
    # The Rust supervisor verifies the signed receipt against the runner's pinned public key.
    return deployment


def deploy(rollback, *, staged=None, restore=False):
    require(not restore or rollback,"restore requires a verified rollback")
    if PRODUCTION and os.environ.get("GITFAB_RUNNER_TRANSPORT") and staged is None:
        return remote_deploy(rollback,restore=restore)
    receipts = HOME / "deployments" / DEMO
    receipts.mkdir(exist_ok=True, parents=True)
    file = receipts / "receipts.jsonl"
    keys = HOME / "keys"
    shared = [
        "--project",
        DEMO,
        "--runner-id",
        "linux-" + ENV["GITFAB_INSTANCE"],
        "--key",
        keys / "runner.key",
        "--key-id",
        "runner",
        "--receipts",
        file,
        "--port",
        PROJECT["port"],
        "--health-path",
        "/health",
    ]

    def good():
        if not file.exists():
            return []
        run(BIN / "gitfab", "verify", "--keys", keys, file)
        return [
            row
            for row in (json.loads(line) for line in file.read_text().splitlines())
            if row.get("schema_version") == "gitfab.release.v1"
            and row["project_id"] == DEMO
            and row["healthcheck"]["result"] == "passed"
        ]

    history = good()
    latest = history[-1] if history else {}
    if rollback:
        original=RUN["deployment"]
        prior=RUN["rollback"] if restore else None
        source,_target,applied=recovery.plan(history,original,prior)
        if not applied:
            require(recovery.running_image(run,ENV["GITFAB_INSTANCE"],DEMO)==source["image_digest"],
                    "unexpected active image before switching")
            run(BIN / "gitfab-runner", "rollback", *shared)
    else:
        release = RUN["release"]
        if staged is None:
            tests, _ = validate_build()
            require(
                release["sha"] == tests["sha"]
                and release["archive_digest"] == sha((OUT / "release.tar.gz").read_bytes()),
                "release altered",
            )
        else:
            tests, _ = staged
            require(tests["passed"] and release["sha"] == tests["sha"], "unverified runner image")
        prior = next((r for r in history if r["task_id"] == ID and r["tag"] == TAG), None)
        if prior:
            require(latest == prior, "another release was deployed while recovering")
        else:
            with tempfile.TemporaryDirectory(dir=HOME) as folder:
                if staged is None:
                    materialize(Path(folder), release["sha"])
                else:
                    folder = staged[1]
                args = ["--registry", CFG["registry"]] if CFG.get("registry") else []
                if "cargo" in tests:
                    args.extend(["--test-report", OUT / f"tests-{ROUND}.json"])
                run(
                    BIN / "gitfab-runner",
                    "deploy",
                    *shared,
                    "--task",
                    ID,
                    "--backend",
                    BACKEND,
                    "--repo",
                    REPO_NAME,
                    "--commit",
                    release["sha"],
                    "--tag",
                    TAG,
                    "--tested-image",
                    tests["tested_image"],
                    "--context",
                    folder,
                    "--sbom-dir",
                    receipts / "sbom",
                    *args,
                )
    current = good()
    d = current[-1]
    require(
        d["healthcheck"]["git_sha"] == d["commit_sha"] and d["healthcheck"]["version"] == d["tag"],
        "wrong version",
    )
    if rollback:
        require(recovery.plan(current,original,prior)[2],"missing switch confirmation")
    else:
        require(
            d["image_digest"] == tests["tested_image"]
            and d["commit_sha"] == RUN["release"]["sha"]
            and d["tag"] == TAG
            and d["task_id"] == ID,
            "wrong receipt",
        )
    require(recovery.running_image(run,ENV["GITFAB_INSTANCE"],DEMO)==d["image_digest"],
            "active image differs from receipt")
    recovery.probe(PROJECT["port"],d)
    sbom = receipts / d["sbom_ref"]
    require(
        sbom.resolve().is_relative_to(receipts.resolve()) and sha(sbom.read_bytes()) == d["sbom_digest"],
        "SBOM mismatch",
    )
    run(BIN / "gitfab", "verify-sbom", "--keys", keys, sbom)
    prefix = "restore-" if restore else "rollback-" if rollback else ""
    write(OUT / (prefix + "receipt.json"), d)
    for suffix in ("", ".sha256", ".sig"):
        shutil.copyfile(Path(str(sbom) + suffix), OUT / (prefix + sbom.name + suffix))
    return {
        "tag": d["tag"],
        "sha": d["commit_sha"],
        "image": d["image_digest"],
        "image_ref": d["image_ref"],
        "sbom_digest": d["sbom_digest"],
        "receipt_id": d["release_id"],
        "healthy": True,
        "previous": current[-2]["tag"] if len(current) > 1 else None,
    }


def main():
    concurrent = int(os.environ.get("GITFAB_PARALLELISM", "1")) > 1
    project = DEMO if concurrent else None
    with runner_link.project_lease(HOME, "job", project):
        process_job(project)


def process_job(project):
    # A server restart must not start an operation while its predecessor still holds the lease.
    # A closed WAL database may need a new -shm file before SQLite can read it.
    # Open existing storage only, then forbid SQL writes in this connection.
    with sqlite3.connect((HOME / "workshop.sqlite").as_uri() + "?mode=rw", uri=True) as db:
        db.execute("PRAGMA query_only=ON")
        current = db.execute("SELECT snapshot FROM runs WHERE id=?", (ID,)).fetchone()
        require(current and json.loads(current[0]) == RUN, "stale job")
    require(RUN["mode"] == CFG["mode"] and PROJECT in CFG["projects"], "configuration drift")
    spec = RUN.get("spec")
    require(isinstance(spec, dict), "missing task Spec")
    require(spec.get("approved_by") == CFG["owner"] and spec.get("approval_event"), "unauthorized spec")
    require(fixture_digest(FIX) == PROJECT["tests_digest"], "frozen cases changed")
    if LIVE:
        require(os.environ.get("GITFAB_LIVE_WRITE") == "authorized", "external publication disabled")
    team = (CFG.get("hagency") or {}).get("agents")
    order = RUN.get("order")
    if PRODUCTION:
        require(
            LIVE and CFG.get("platform") == "linux/amd64" and (CFG.get("hagency") or {}).get("space")
            and order and not order["ui"] and team and RUN["input"]["matrix"]
            and production.DIGEST.fullmatch(CI_IMAGE)
            and spec["approval_event"].startswith("$")
            and spec["approval_event"] != RUN["input"]["root"],
            "production requires an approved managed order and an immutable runner",
        )
    if PRODUCTION and os.environ.get("GITFAB_DISPATCH") == "private":
        import courier
        result = courier.submit(HOME, CFG, RUN, project=project)
        print(json.dumps(result, ensure_ascii=False))
        return
    if PRODUCTION:
        require(sys.platform == "linux" or os.environ.get("GITFAB_RUNNER_TRANSPORT"),
                "production requires a configured Linux delivery node")
    if (CFG.get("hagency") or {}).get("ui_only"):
        require(order and order["ui"] and not CFG["registry"], "UI-only profile")
    require(
        team == (order or {}).get("agents")
        and (order or {}).get("review_room") == (CFG.get("hagency") or {}).get("review_room"),
        "configured team or review room changed",
    )
    if order is not None:
        require(
            LIVE and team and RUN["input"]["matrix"]
            and not CFG.get("implementer") and not CFG.get("reviewer"),
            "invalid room profile",
        )
        if RUN["stage"] == "executing":
            toolchain()
        if order["ui"]:
            from room_jobs import ui_job

            result = ui_job(HOME, BIN, RUN, CFG, OUT, write, link)
            print(json.dumps(result, ensure_ascii=False))
            return
    result = {
        "executing": execute,
        "reviewing": review,
        "releasing": release,
        "deploying": lambda: deploy(False),
        "rolling_back": lambda: deploy(True),
        "restoring": lambda: deploy(True, restore=True),
    }[RUN["stage"]]()
    print(json.dumps(result, ensure_ascii=False))


if __name__ == "__main__":
    try:
        base = Path(sys.argv[1]).resolve()
        configure(base, sys.argv[2], json.load(sys.stdin), json.loads((base / "config.json").read_bytes()))
        main()
    except OrderError as error:
        print(json.dumps({"order_error": str(error)}))
        sys.exit(2)
    except (
        ValueError,
        KeyError,
        IndexError,
        TypeError,
        OSError,
        sqlite3.Error,
        subprocess.SubprocessError,
    ) as error:
        with LOG.open("a") as log:
            message = str(error)[:1000] if type(error) is ValueError else "operation interrupted"
            log.write(
                "\n"
                + type(error).__name__
                + " "
                + scrub_output(message.encode()).decode(errors="replace")
                + "\n"
            )
        print(f"job aborted: {LOG.name}", file=sys.stderr)
        sys.exit(2)
