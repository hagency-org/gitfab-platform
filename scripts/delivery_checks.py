"""Check a project receipt before reporting it on its own GitHub commit.

Keep forge credentials outside the isolated runner. Each GitCode project pins
its verification policy. The controller does not infer approval from a CI status.
"""

import json
import os
import re
import subprocess
import urllib.error
import urllib.request
from pathlib import Path

from setup import sha

from production import DIGEST, SHA, SLUG, git, require, validate_report

CONTEXT = "gitfab/linux-project"


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args):
        return None


def validate(receipt, project, commit, tree, spec, image):
    pin = project["production"]
    require(
        SHA.fullmatch(commit)
        and SHA.fullmatch(tree)
        and DIGEST.fullmatch(image)
        and (
            spec is not None
            and DIGEST.fullmatch(spec)
            or spec is None
            and project["baseline"] == commit
        )
        and receipt["schema"] == "gitfab.project-ci.v1"
        and receipt["platform"] == "linux/amd64"
        and receipt["agent_spec"] == "2.0.0"
        and receipt["project"] == project["id"]
        and receipt["repo"] == project["repo"]
        and receipt["sha"] == commit
        and receipt["tree"] == tree
        and (spec is None or DIGEST.fullmatch(receipt.get("source_digest", "")))
        and receipt["baseline"] == project["baseline"]
        and receipt["spec_digest"] == spec
        and receipt["protected_digest"] == pin["protected_digest"]
        and receipt["proposal_digest"] == pin["proposal_digest"]
        and receipt["image"] == image
        and DIGEST.fullmatch(receipt["log_digest"]),
        "unexpected project CI binding",
    )
    if receipt["verified"] is False and type(receipt["exit_code"]) is int and receipt["exit_code"] != 0:
        return "failure"
    require(
        receipt["verified"] is True
        and type(receipt["exit_code"]) is int
        and receipt["exit_code"] == 0
        and set(receipt["reports"]) == set(pin["suites"])
        and "delivery" in pin["suites"],
        "incomplete CI result",
    )
    for name, conditions in pin["suites"].items():
        validate_report(receipt["reports"][name], name, conditions)
    if spec is not None:
        from increment_gate import validate as validate_increment

        validate_increment(receipt, project)
    return "success"


def token(backend="github"):
    require(backend in ("github", "gitcode"), "invalid provider")
    if backend == "github" and os.environ.get("GITFAB_GITHUB_AUTH") == "gh":
        raw = subprocess.run(
            ["gh", "auth", "token", "--hostname", "github.com"],
            capture_output=True,
            timeout=10,
            check=True,
        ).stdout.decode()
    else:
        path = Path(
            os.environ.get(f"GITFAB_{backend.upper()}_TOKEN_FILE", Path.home() / f".config/gitfab/{backend}-token")
        )
        require(
            path.is_file()
            and not path.is_symlink()
            and path.stat().st_uid == os.getuid()
            and path.stat().st_mode & 0o077 == 0
            and path.stat().st_size < 4096,
            "unsafe forge credential",
        )
        raw = path.read_text()
    value = raw.strip()
    require(value and not re.search(r"\s", value), "invalid forge credential")
    return value


def github(repo, tail, data=None):
    require(
        SLUG.fullmatch(repo) and tail.startswith("/") and ".." not in tail, "invalid status endpoint"
    )
    request = urllib.request.Request(
        "https://api.github.com/repos/" + repo + tail,
        data=None if data is None else json.dumps(data).encode(),
        headers={
            "Accept": "application/vnd.github+json",
            "Content-Type": "application/json",
            "User-Agent": "GitFab-Project-CI",
            "Authorization": "Bearer " + token(),
        },
    )
    try:
        with urllib.request.build_opener(NoRedirect()).open(request, timeout=25) as response:
            payload = response.read(2_000_001)
        require(len(payload) <= 2_000_000, "unexpected GitHub response size")
        return json.loads(payload)
    except urllib.error.HTTPError as exc:
        raise ValueError(f"GitHub status request returned {exc.code}") from None


def _pull(project, number, commit, call):
    require(project["backend"] == "github" and type(number) is int and number > 0, "invalid GitHub PR")
    require(SHA.fullmatch(commit), "invalid commit")
    repo = project["repo"]
    pull = call(repo, f"/pulls/{number}")
    require(
        type(pull["number"]) is int
        and pull["number"] == number
        and pull["head"]["sha"] == commit
        and pull["head"]["repo"]["full_name"].lower() == repo.lower()
        and pull["base"]["ref"] == project["branch"]
        and pull["base"]["repo"]["full_name"].lower() == repo.lower(),
        "unexpected pull request target or commit",
    )
    return pull


def receipt_digest(receipt):
    # The public status has used sorted, ASCII-escaped JSON from its first version.
    return sha(json.dumps(receipt, separators=(",", ":"), sort_keys=True, allow_nan=False).encode())


def _status(receipt, state):
    digest = receipt_digest(receipt)
    return digest, {
        "context": CONTEXT,
        "state": state,
        "description": f"Linux x86_64 / Cargo + agent-spec 2.0.0 / receipt {digest}",
    }


def latest_status(repo, commit, call):
    entries = call(repo, f"/commits/{commit}/statuses?per_page=100")
    require(isinstance(entries, list) and len(entries) <= 100, "invalid commit statuses")
    # GitHub returns newest first. Never search past a newer conflicting result.
    for entry in entries:
        require(isinstance(entry, dict) and isinstance(entry.get("context"), str), "invalid check context")
        if entry["context"].casefold() == CONTEXT:
            return entry
    return {}


def _matches(entry, status):
    return all(entry.get(k) == v for k, v in status.items())


def publish(code, project, number, commit, spec, image, receipt, *, call=github):
    require(SHA.fullmatch(commit), "invalid commit")
    tree = git(code, "rev-parse", commit + "^{tree}").decode().strip()
    state = validate(receipt, project, commit, tree, spec, image)
    repo = project["repo"]
    pull = _pull(project, number, commit, call)
    require(pull["state"] == "open" and not pull.get("merged"), "closed pull request")
    _, status = _status(receipt, state)
    if not _matches(latest_status(repo, commit, call), status):
        require(_matches(call(repo, f"/statuses/{commit}", status), status), "status write not acknowledged")
        require(_matches(latest_status(repo, commit, call), status), "GitHub status has not propagated")
    return status


def confirm(project, number, branch, commit, receipt, *, merged, call=github):
    """Read back an already validated receipt. Never write or replace a status."""
    repo = project["repo"]
    require(
        type(merged) is bool
        and isinstance(branch, str) and branch
        and receipt.get("repo") == repo
        and receipt.get("sha") == commit
        and receipt.get("project") == project["id"]
        and receipt.get("verified") is True
        and type(receipt.get("exit_code")) is int and receipt["exit_code"] == 0,
        "not a successful receipt for this project",
    )
    pull = _pull(project, number, commit, call)
    require(
        pull["state"] == ("closed" if merged else "open")
        and pull.get("merged") is merged
        and pull["head"]["ref"] == branch,
        "unexpected GitHub branch or merge state",
    )
    current = latest_status(repo, commit, call)
    return proof(repo, number, commit, receipt, current)


def proof(repo, number, commit, receipt, current):
    """Project one observed check into the private record, discarding actor details."""
    digest, status = _status(receipt, "success")
    require(
        _matches(current, status) and type(current.get("id")) is int and current["id"] > 0,
        "latest GitHub check does not match this Linux receipt",
    )
    return {
        "schema": "gitfab.github-check.v1",
        "repo": repo,
        "number": number,
        "sha": commit,
        "state": "success",
        "context": CONTEXT,
        "status_id": current["id"],
        "receipt_digest": digest,
    }
