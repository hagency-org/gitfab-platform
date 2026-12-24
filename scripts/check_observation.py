"""Read a PR and its checks. The board and the GitCode release worker share one read path."""

import argparse
import json
import os
import re
import subprocess
import urllib.error
import urllib.request
from datetime import datetime
from pathlib import Path

import delivery_checks as checks

import production
from production import SLUG, require

DELIVERY = ".gitcode/workflows/delivery.yml"
IDENTIFIER = re.compile(r"[A-Za-z0-9_-]{1,128}")


def read(backend, repo, tail):
    require(
        SLUG.fullmatch(repo) and tail.startswith("/") and ".." not in tail,
        "invalid endpoint",
    )
    if backend == "github":
        return checks.github(repo, tail)
    require(backend == "gitcode", "invalid forge")
    version = 8 if tail.startswith("/actions/") else 5
    request = urllib.request.Request(
        f"https://api.gitcode.com/api/v{version}/repos/{repo}{tail}",
        headers={
            "Accept": "application/json",
            "Authorization": "Bearer " + checks.token(backend),
        },
    )
    with urllib.request.build_opener(checks.NoRedirect()).open(
        request, timeout=25
    ) as response:
        payload = response.read(8_000_001)
    require(len(payload) <= 8_000_000, "unexpected GitCode response size")
    return json.loads(payload)


def runs(data, sha, backend, branch):
    records = data["workflow_runs"]
    require(
        type(data["total_count"]) is int
        and isinstance(records, list)
        and len(records) == data["total_count"] <= 100,
        "incomplete workflow results",
    )
    result = []
    for row in records:
        require(production.SHA.fullmatch(row["head_sha"]), "missing workflow commit")
        if row["head_sha"] != sha:
            continue
        item = {"head_sha": sha, "status": row["status"]}
        if backend == "github":
            item["conclusion"] = row.get("conclusion")
        else:
            # A push, a manual dispatch or another workflow cannot stand in for a PR run.
            expected = {"event": "MR", "file_path": DELIVERY, "head_branch": branch}
            if any(k in row and row[k] != v for k, v in expected.items()):
                continue
            ids = ("workflow_id", "workflow_run_id")
            seq = row.get("run_number")
            if (
                expected.keys() <= row.keys()
                and all(
                    isinstance(row.get(k), str) and IDENTIFIER.fullmatch(row[k])
                    for k in ids
                )
                and type(seq) is int
                and 0 < seq < 2**63
            ):
                item.update(expected, run_number=seq, **{key: row[key] for key in ids})
            # Keep the status for diagnostics when a record is incomplete. It cannot pass.
        for key in ("status", "conclusion"):
            if key == "status" or item.get(key) is not None:
                require(
                    re.fullmatch("[a-zA-Z_]{1,32}", item[key]),
                    "unexpected workflow state",
                )
        result.append(item)
    return result


def latest_delivery(rows):
    """Select an unambiguous latest MR run. Never rely on API ordering."""
    if (
        not rows
        or any("run_number" not in row for row in rows)
        or len({r["workflow_id"] for r in rows}) != 1
        or len({r["workflow_run_id"] for r in rows}) != len(rows)
        or len({r["run_number"] for r in rows}) != len(rows)
    ):
        return None
    return max(rows, key=lambda row: row["run_number"])


def gitcode_proof(observation, receipt):
    if observation["pipeline_status"] not in {"success", "passed"}:
        return None
    current = latest_delivery(observation["ci"])
    if current is None or current["status"] != "COMPLETED":
        return None
    return {
        "schema": "gitfab.gitcode-check.v1",
        "repo": observation["slug"],
        "number": observation["pr"],
        "base": observation["target"],
        "pipeline_status": observation["pipeline_status"],
        "run": current,
        "receipt_digest": checks.receipt_digest(receipt),
    }


def snapshot(
    project, number, branch, receipt, fetch, *, commit=None, target="main", diagnose_gitcode=False
):
    backend = project["backend"]
    slug = project["repo"]
    if commit is None:
        commit = project["baseline"]
    require(
        backend in {"github", "gitcode"} and SLUG.fullmatch(slug), "invalid project"
    )
    require(not diagnose_gitcode or backend == "gitcode", "expected a GitCode project")
    require(
        type(number) is int
        and number > 0
        and branch
        and target
        and branch != target
        and production.SHA.fullmatch(commit),
        "invalid PR",
    )
    if production.linux_policy(project):
        import gitcode_linux

        require(not diagnose_gitcode, "workflow diagnosis does not apply to independent checks")
        return gitcode_linux.snapshot(
            {**project, "branch": target}, number, branch, commit, receipt, merged=None, fetch=fetch
        )

    def get(repo, tail):
        require(repo == slug, "wrong forge repository")
        return fetch(backend, slug, tail)

    def identity():
        row = get(slug, f"/pulls/{number}")
        require(
            type(row["number"]) is int
            and row["number"] == number
            and row["head"]["sha"] == commit
            and row["head"]["ref"] == branch
            and row["base"]["ref"] == target
            and all(
                row[end]["repo"]["full_name"].lower() == slug.lower()
                for end in ("head", "base")
            ),
            "pull request does not match the pinned branch and commit",
        )
        state = row["state"]
        require(state in {"open", "merged", "closed"}, "unknown pull request state")
        merged = row["merged"] if backend == "github" else state == "merged"
        require(
            type(merged) is bool
            and bool(row.get("merged_at")) == merged
            and (not merged or state != "open"),
            "inconsistent PR status",
        )
        return state, merged

    state, merged = identity()
    path = "pull" if backend == "github" else "merge_requests"
    result = {
        "id": project["id"],
        "platform": backend,
        "slug": slug,
        "pr": number,
        "target": target,
        "url": f"https://{backend}.com/{slug}/{path}/{number}",
        "head_confirmed": True,
        "sha": commit,
        "state": state,
        "merged": merged,
    }
    if backend == "github":
        query = "head_sha=" + commit
        current = checks.latest_status(slug, commit, get)
        result["external"] = []
        if current:
            value = current.get("state")
            require(
                value in ("success", "failure", "error", "pending"),
                "unknown GitHub check state",
            )
            result["external"].append([checks.CONTEXT, value])
            if value == "success":
                try:
                    result["github_check"] = checks.proof(
                        slug, number, commit, receipt, current
                    )
                except ValueError:
                    # The board displays the mismatch without accepting the external check.
                    pass
    else:
        query = "pull_request_id=" + str(number)
        listing = get(slug, "/pulls?state=all&per_page=100")
        match = [
            row
            for row in listing
            if type(row["number"]) is int and row["number"] == number
        ]
        require(
            len(match) == 1 and match[0]["head"]["sha"] == commit,
            "stale GitCode PR listing",
        )
        pipeline = match[0].get("pipeline_status")
        require(
            pipeline in ("", None) or re.fullmatch("[a-zA-Z_]{1,32}", pipeline),
            "unexpected pipeline status",
        )
        result.update(same_sha=True, pipeline_status=pipeline)

    records = get(slug, f"/actions/runs?{query}&per_page=100")
    result["ci"] = runs(records, commit, backend, branch)
    if diagnose_gitcode:
        workflows = get(slug, "/actions/workflows?per_page=100")
    require(identity() == (state, merged), "pull request changed during observation")
    if backend == "gitcode":
        result["head"] = branch
        proof = gitcode_proof(result, receipt)
        if proof:
            result["gitcode_check"] = proof
    result["last_read"] = datetime.now().astimezone().isoformat(timespec="seconds")
    if diagnose_gitcode:
        from gitcode_diagnosis import explain

        return explain(
            result, workflows, records["workflow_runs"], latest_delivery(result["ci"]), DELIVERY
        )
    return result


def gitcode_confirm(project, number, branch, commit, receipt, *, merged, fetch=read):
    """Confirm live GitCode evidence for a previously validated Linux receipt."""
    require(
        project["backend"] == "gitcode"
        and not production.linux_policy(project)
        and type(merged) is bool
        and receipt["repo"] == project["repo"]
        and receipt["project"] == project["id"]
        and receipt["sha"] == commit
        and receipt["verified"] is True
        and type(receipt["exit_code"]) is int
        and receipt["exit_code"] == 0,
        "not a successful GitCode project receipt",
    )
    result = snapshot(
        project, number, branch, receipt, fetch, commit=commit, target=project["branch"]
    )
    require(
        result["state"] == ("merged" if merged else "open")
        and result["merged"] is merged,
        "GitCode PR is not in the required state",
    )
    return result.get("gitcode_check")


def verify_progress(before, after):
    """Permit a successful rerun, never a regression or a changed run with the same number."""
    require(before and after, "missing GitCode delivery run")
    first, last = before["run"], after["run"]
    # The caller obtained 'after' directly from the verified PR. Check every
    # immutable field of the stored review against that fresh projection.
    comparable = dict(
        first, run_number=last["run_number"], workflow_run_id=last["workflow_run_id"]
    )
    require(
        before["pipeline_status"] in {"success", "passed"}
        and after["pipeline_status"] in {"success", "passed"}
        and dict(before, run=comparable, pipeline_status=after["pipeline_status"])
        == after
        and (
            first == last
            or (
                first["run_number"] < last["run_number"]
                and first["workflow_run_id"] != last["workflow_run_id"]
            )
        ),
        "GitCode delivery run changed or regressed",
    )


def observe(code, project, number, branch, receipt, image, *, fetch=read, diagnose_gitcode=False):
    commit = project["baseline"]
    files = production.snapshot(code, commit)
    production.verify(files, project)
    require(
        receipt["source_digest"] == production.fingerprint(files, protected_only=False),
        "wrong source fingerprint",
    )
    tree = production.git(code, "rev-parse", commit + "^{tree}").decode().strip()
    require(
        checks.validate(receipt, project, commit, tree, None, image) == "success",
        "baseline checks failed",
    )
    return snapshot(
        project, number, branch, receipt, fetch, diagnose_gitcode=diagnose_gitcode
    )


def main():
    os.umask(0o077)
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("code", type=Path)
    ap.add_argument("--project", type=Path, required=True)
    ap.add_argument("--receipt", type=Path, required=True)
    ap.add_argument("--pr", type=int, required=True)
    ap.add_argument("--head", required=True, help="Exact PR source branch")
    ap.add_argument(
        "--diagnose-gitcode",
        action="store_true",
        help="Return only a read-only GitCode diagnostic, never delivery evidence",
    )
    ap.add_argument(
        "--image", required=True, help="Independently pinned Linux tool image digest"
    )
    args = ap.parse_args()
    result = observe(
        args.code,
        json.loads(args.project.read_bytes()),
        args.pr,
        args.head,
        json.loads(args.receipt.read_bytes()),
        args.image,
        diagnose_gitcode=args.diagnose_gitcode,
    )
    print(json.dumps(result, ensure_ascii=False))


if __name__ == "__main__":
    try:
        main()
    except urllib.error.HTTPError as exc:
        raise SystemExit(f"Forge observation stopped (HTTP {exc.code})") from None
    except (
        ValueError,
        KeyError,
        TypeError,
        OSError,
        AttributeError,
        subprocess.SubprocessError,
    ):
        raise SystemExit(
            "Could not verify the candidate PR, local receipt or current platform status"
        ) from None
