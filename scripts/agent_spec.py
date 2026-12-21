#!/usr/bin/env python3
"""Build GitFab's five-project agent-spec board from fresh, isolated evaluations."""

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

from setup import REPO, git, sha

ASSURANCE = REPO / "acceptance/assurance"
PROJECTS = tuple(f"DEMO-{i:02}" for i in range(1, 6))
REPORT = ".agent-spec/ael/latest.report.json"
SNAPSHOT = re.compile(
    r'(<script type="application/json" id="snapshot">)(.*?)(</script>)', re.DOTALL
)


def require(condition, message):
    if not condition:
        raise ValueError(message)


def read(path):
    return json.loads(path.read_bytes())


def write(path, data):
    path.write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


def copy_tree(src, dest):
    for path in sorted(src.rglob("*")):
        require(not path.is_symlink(), f"unexpected link: {path}")
        if path.is_file() and path.name not in {".DS_Store"}:
            out = dest / path.relative_to(src)
            out.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(path, out)


def inputs(root):
    """Bind the checker, every external fixture and the Rust helper to AEL's pins."""
    files = [root / "checks" / name for name in ("blackbox.py", "native.py")]
    files += [root / "tests/support/mod.rs", root / "tests/contract.rs"]
    files += sorted(p for p in (root / "fixtures").rglob("*") if p.is_file())
    return "".join(
        f"{hashlib.sha256(p.read_bytes()).hexdigest()}  {p.relative_to(root).as_posix()}\n"
        for p in files
    )


def stage(root, project, commit, release=None):
    """Only materialize approved inputs. Never copy a local report, Git config or target/."""
    source = REPO / "demos" / project
    contract = ASSURANCE / project
    root.mkdir(parents=True, mode=0o700)
    for directory in (".ael", "checks", "tests/support"):
        (root / directory).mkdir(parents=True)
    for name in ("Cargo.lock", "Cargo.toml"):
        shutil.copyfile(source / name, root / name)
    if release is None:
        copy_tree(source / "src", root / "src")
        copy_tree(source / "milestones", root / "milestones")
        if (source / "tests/fixtures").exists():
            copy_tree(source / "tests/fixtures", root / "tests/fixtures")
        version = {"release": "v0.1.0", "sha": commit}
    else:
        release.materialize(root)
        version = {
            "release": release.row["version"],
            "sha": release.row["sha"],
            "spec": release.row["spec"],
            "archive": release.row["bundle_digest"],
        }
    write(root / "version.json", version)
    copy_tree(REPO / "acceptance/fixtures" / project, root / "fixtures")
    require(read(root / "fixtures/cases.json")["project"] == project, "wrong project fixtures")
    shutil.copyfile(REPO / "acceptance/lib/blackbox.py", root / "checks/blackbox.py")
    shutil.copyfile(ASSURANCE / "native.py", root / "checks/native.py")
    shutil.copyfile(ASSURANCE / "support.rs", root / "tests/support/mod.rs")
    shutil.copyfile(contract / "contract.rs", root / "tests/contract.rs")
    (root / "checks/inputs.sha256").write_text(inputs(root), encoding="utf-8")
    shutil.copyfile(ASSURANCE / "kcl.mod", root / ".ael/kcl.mod")
    shutil.copyfile(contract / "system.k", root / ".ael/system.k")
    (root / ".gitignore").write_text("target/\n.agent-spec/\n.ael/.gen/\n")


def freeze(root):
    # No pin generation here. A changed or missing verifier must stop the run.
    shutil.copyfile(ASSURANCE / root.name / "ael.pins", root / ".ael/ael.pins")
    # agent-spec fingerprints Rust inputs. Include the selected release identity,
    # approved spec and checker digest without editing the original application.
    digest = sha(
        (root / "version.json").read_bytes() + (root / "checks/inputs.sha256").read_bytes()
    )
    (root / "checks/context.rs").write_text(f"// GitFab verification inputs {digest}\n")
    git(root, "init", "-q")
    git(root, "add", "--force", ".")
    git(root, "commit", "-qm", "Isolate GitFab verification inputs")


def verify(cli, root, *args):
    p = subprocess.run(
        [cli, "verify", "--code", root, "--format", "json", *args],
        stdout=subprocess.PIPE,
        check=False,
        timeout=1200,
    )
    require(p.returncode in (0, 1), f"{root.name} verification stopped ({p.returncode})")
    return json.loads(p.stdout), p.returncode == 0


def published_project(page, project):
    # v2.0.0 only loads explicit AEL inputs for the primary --code root in
    # publish mode. Compose the redacted project objects, never raw reports.
    matches = SNAPSHOT.findall(page)
    require(len(matches) == 1, "unexpected agent-spec HTML format")
    data = json.loads(matches[0][1])
    require(data["schema"] == 1 and len(data["projects"]) == 1, "unexpected snapshot")
    view = data["projects"][0]
    require(
        view["name"] == project
        and not view["issues"]
        and not view["ael_issues"]
        and not view.get("architecture_error")
        and len(view["ael_reports"]) == 1,
        f"{project} dashboard source error",
    )
    report = view["ael_reports"][0]
    require(report["context_match"] is True, f"{project} AEL evidence is stale")
    require(not report["diagnostics"], "publish mode did not redact diagnostics")
    for item in report["assurance"]["observations"]:
        require(not ({"artifact", "reviewer"} & item["record"].keys()), "private AEL details")
    for group in view["groups"]:
        require(not group.get("references"), "unredacted reference")
        require(not any(i.get("detail") for i in group["items"]), "unredacted task")
    return data


def evaluate(cli, ael, root, release=None):
    args = []
    ok = True
    if release is None:
        milestone, ok = verify(cli, root, "behavior")
        require(milestone["items"], f"{root.name} empty milestone")
    else:
        args = ["--tasks", "delivery.json"]
    result, passed = verify(cli, root, "--ael", ael)
    if not result.get("assurance"):
        for diagnostic in result.get("diagnostics", []):
            print(diagnostic["message"], file=sys.stderr)
        raise ValueError(f"{root.name} AEL did not evaluate the contract")
    require(result == read(root / REPORT), "cached report differs from this evaluation")
    assurance = result["assurance"]
    coverage = assurance["coverage"]
    require(coverage["claims"] == 1 and coverage["scopes"] > 0, "empty assurance plan")
    if passed:
        require(
            coverage["supported_scopes"] == coverage["scopes"]
            and not coverage["critical_gaps"]
            and not coverage["stale_records"],
            "incomplete assurance coverage",
        )
    require(
        inputs(root) == (root / "checks/inputs.sha256").read_text()
        and not git(root, "status", "--porcelain", "--untracked-files=all"),
        f"{root.name} inputs changed during verification",
    )
    page = subprocess.check_output(
        [
            cli,
            "status",
            "--code",
            root,
            "--dashboard",
            "--lang",
            "zh",
            "--publish",
            "--ael-report",
            REPORT,
            *args,
            "--output",
            "-",
        ],
        timeout=120,
    ).decode()
    data = published_project(page, root.name)
    view = data["projects"][0]
    require(len(view["groups"]) == 1, "missing or extra dashboard task group")
    require(
        view["ael_reports"][0]["assurance"]["revision"] == assurance["revision"],
        "mismatched AEL revision",
    )
    if release is None:
        items = view["groups"][0]["items"]
        require(
            len(items) == len(milestone["items"])
            and ok == all(item["verdict"] == "pass" for item in items),
            "milestone evidence changed before publication",
        )
    return page, data, ok and passed


def compose(pages, commit, label, *, dirty=False):
    require(len(pages) == len(PROJECTS), "expected five projects")
    data = {"schema": 1, "updated_at": max(row[1]["updated_at"] for row in pages)}
    data["projects"] = [row[1]["projects"][0] for row in pages]
    require(tuple(p["name"] for p in data["projects"]) == PROJECTS, "wrong project order")
    value = json.dumps(data, ensure_ascii=False, separators=(",", ":")).replace("<", "\\u003c")
    shell = pages[0][0]
    html = SNAPSHOT.sub(lambda m: m[1] + value + m[3], shell, count=1)
    require(re.fullmatch("[0-9a-f]{40}", commit), "invalid revision")
    require(label in ("参考实现", "已验签首批", "已验签回退批次"), "unknown batch")
    banner = (ASSURANCE / "banner.html").read_text(encoding="utf-8")
    revision = commit[:8] + (" · 本地变更" if dirty else "")
    banner = banner.replace("{short}", revision).replace("{batch}", label)
    return html.replace(
        "<title>agent-spec</title>", "<title>GitFab · agent-spec</title>", 1
    ).replace("<body>", "<body>\n" + banner, 1)


def executable(value):
    path = shutil.which(value)
    require(path is not None, f"missing executable: {value}")
    return Path(path).resolve()


def build(args):
    cli, ael = executable(args.agent_spec), executable(args.ael)
    version = subprocess.check_output([cli, "--version"], text=True).strip()
    require(version == "agent-spec 2.0.0", f"expected agent-spec 2.0.0, got {version}")
    subprocess.run([ael, "assurance", "--evidence-schema"], stdout=subprocess.DEVNULL, check=True)
    commit = git(REPO, "rev-parse", "HEAD")
    dirty = bool(
        git(
            REPO,
            "status",
            "--porcelain",
            "--",
            "demos",
            "acceptance/assurance",
            "acceptance/fixtures",
            "acceptance/lib",
            "scripts",
        )
    )
    out = args.output.resolve()
    out.mkdir(parents=True, mode=0o700)
    releases = {}
    label = "参考实现"
    if args.trusted_suite:
        # Avoid passing forge credentials to any subprocess of a private replay.
        for name in list(os.environ):
            if name.endswith(("_TOKEN", "_SECRET", "_API_KEY", "_PASSWORD")):
                os.environ.pop(name)
        from agent_spec_release import load_releases

        releases = load_releases(args.trusted_suite, args.keys, args.bin_dir, args.rollback)
        label = "已验签回退批次" if args.rollback else "已验签首批"
    pages = []
    for project in PROJECTS:
        print(f"{project} · {label}", flush=True)
        root = out / "work" / project
        release = releases.get(project)
        stage(root, project, commit, release)
        freeze(root)
        page, data, passed = evaluate(cli, ael, root, release)
        pages.append((page, data, passed))
        view = data["projects"][0]
        c = view["ael_reports"][0]["assurance"]["coverage"]
        print(
            f"  AEL {c['supported_scopes']}/{c['scopes']} · {'PASS' if passed else 'FAIL'}",
            flush=True,
        )
    result = all(row[2] for row in pages)
    html = compose(pages, commit, label, dirty=dirty)
    # Retain the scoped conclusions and source fingerprints separately from the
    # HTML. Raw logs and the content-addressed AEL evidence stay in work/.
    receipt = {
        "schema": "gitfab.agent-spec.v1",
        "gitfab_commit": commit,
        "dirty": dirty,
        "batch": label,
        "agent_spec": version,
        "passed": result,
        "index_sha256": sha(html.encode()),
        "projects": [row[1]["projects"][0] for row in pages],
    }
    write(out / "receipt.json", receipt)
    site = out / ("private" if releases else "site")
    site.mkdir()
    (site / "index.html").write_text(html, encoding="utf-8")
    (out / "verification").write_text("passed\n" if result else "failed\n")
    print(site / "index.html")
    return 0 if result else 1


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True, help="new output directory")
    parser.add_argument("--agent-spec", default=os.getenv("AGENT_SPEC_BIN", "agent-spec"))
    parser.add_argument("--ael", default=os.getenv("AEL_BIN", "ael"))
    parser.add_argument(
        "--trusted-suite", type=Path, help="verify, compile and test trusted signed releases"
    )
    parser.add_argument("--keys", type=Path, help="independent trusted public key directory")
    parser.add_argument("--bin-dir", type=Path, default=REPO / "target/debug")
    parser.add_argument("--rollback", action="store_true", help="test releases later rolled back")
    args = parser.parse_args()
    if bool(args.trusted_suite) != bool(args.keys) or (args.rollback and not args.trusted_suite):
        parser.error("signed mode requires --trusted-suite and --keys together")
    os.environ["AEL_NO_DAEMON"] = "1"
    for name in ("AEL_BASE", "GIT_DIR", "GIT_INDEX_FILE", "GIT_WORK_TREE"):
        os.environ.pop(name, None)
    return build(args)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (
        OSError,
        ValueError,
        KeyError,
        TypeError,
        RuntimeError,
        subprocess.SubprocessError,
    ) as error:
        print(f"GitFab: {error}", file=sys.stderr)
        sys.exit(2)
