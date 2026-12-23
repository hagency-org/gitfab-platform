"""Read a candidate PR and its checks. Writes only a bounded summary to stdout."""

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


def runs(data, sha, backend):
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
        for key in ("status", "conclusion"):
            if key == "status" or item.get(key) is not None:
                require(
                    re.fullmatch("[a-zA-Z_]{1,32}", item[key]),
                    "unexpected workflow state",
                )
        result.append(item)
    return result


def snapshot(project, number, branch, receipt, fetch):
    backend = project["backend"]
    slug, commit = project["repo"], project["baseline"]
    require(
        backend in {"github", "gitcode"} and SLUG.fullmatch(slug), "invalid project"
    )
    require(
        type(number) is int and number > 0 and branch and branch != "main", "invalid PR"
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
            and row["base"]["ref"] == "main"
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
        "target": "main",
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
        match = [row for row in listing if row["number"] == number]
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

    result["ci"] = runs(
        get(slug, f"/actions/runs?{query}&per_page=100"), commit, backend
    )
    require(identity() == (state, merged), "pull request changed during observation")
    result["last_read"] = datetime.now().astimezone().isoformat(timespec="seconds")
    return result


def observe(code, project, number, branch, receipt, image, *, fetch=read):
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
    return snapshot(project, number, branch, receipt, fetch)


def main():
    os.umask(0o077)
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("code", type=Path)
    ap.add_argument("--project", type=Path, required=True)
    ap.add_argument("--receipt", type=Path, required=True)
    ap.add_argument("--pr", type=int, required=True)
    ap.add_argument("--head", required=True, help="Exact PR source branch")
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
