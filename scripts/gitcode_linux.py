"""Bind an independently verified Linux receipt to a stable, read-only GitCode PR."""

import json
from datetime import datetime

import delivery_checks
from production import DIGEST, SHA, SLUG, require

SCHEMA = "gitfab.gitcode-linux.v1"


def _ref(value):
    return (
        isinstance(value, str)
        and value not in ("", "@")
        and not value.endswith(".")
        and ".." not in value
        and "@{" not in value
        and not any(c <= " " or c in "~^:?*[\\\x7f" for c in value)
        and all(part and not part.startswith(".") and not part.endswith(".lock")
                for part in value.split("/"))
    )


def _candidate(repo, number, base, head, head_sha, tree, receipt_digest):
    require(
        isinstance(repo, str) and SLUG.fullmatch(repo)
        and type(number) is int and 0 < number < 2**63
        and _ref(base) and _ref(head) and base != head
        and isinstance(head_sha, str) and SHA.fullmatch(head_sha)
        and isinstance(tree, str) and SHA.fullmatch(tree)
        and isinstance(receipt_digest, str) and DIGEST.fullmatch(receipt_digest),
        "invalid GitCode Linux candidate",
    )
    return {
        "schema": SCHEMA, "repo": repo, "number": number, "base": base,
        "head": head, "head_sha": head_sha, "tree": tree, "receipt_digest": receipt_digest,
    }


def _phase(row, candidate, merged):
    require(
        type(row.get("number")) is int and row["number"] == candidate["number"],
        "wrong GitCode pull request",
    )
    for end in ("head", "base"):
        ref = row.get(end)
        require(
            isinstance(ref, dict) and ref.get("ref") == candidate[end]
            and isinstance(ref.get("repo"), dict)
            and ref["repo"].get("full_name") == candidate["repo"],
            "wrong GitCode repository or branch",
        )
    require(row["head"].get("sha") == candidate["head_sha"], "wrong GitCode PR head")
    state = row.get("state")
    done = state == "merged"
    stamp = row.get("merged_at")
    require(
        state in ("open", "merged") and (merged is None or merged is done)
        and row.get("merged", done) is done and "merged_at" in row
        and ((done and isinstance(stamp, str) and "T" in stamp)
             or (not done and stamp in (None, ""))),
        "inconsistent GitCode PR status",
    )
    if done:
        try:
            datetime.fromisoformat(stamp)
        except ValueError:
            raise ValueError("invalid GitCode merge timestamp") from None
    return state


def _rejected(row):
    return (
        any(row.get(k) is True for k in ("reject", "rejected", "changes_requested"))
        or any(str(row.get(field)).lower() in ("reject", "rejected", "changes_requested")
               for field in ("state", "status", "review_status", "approval_status"))
    )


def _accepted(person):
    return (
        person.get("accept") is True and person.get("passed", True) is True
        and all(str(person.get(k)).lower() not in ("pending", "failed", "failure", "error")
                for k in ("state", "status"))
    )


def _mergeable(row, gates, phase):
    # The merge button and eligibility to merge an open PR no longer apply
    # after merge. Outstanding reviews, tests and conflicts still matter.
    if phase == "open" and not (
        row.get("mergeable") is True and row.get("can_merge_check") is True
        and gates.get("state") is True and gates.get("status_without_user_auth", True) is True
    ):
        return False
    for key, value in gates.items():
        if phase == "merged" and key == "mr_state_passed":
            continue
        if key.endswith("_passed") and value is not True:
            return False
    return True


def _conditions(row, phase):
    people = row.get("assignees")
    formal = row.get("approval_reviewers")
    testers = row.get("testers")
    count = row.get("assignees_number")
    gates = row.get("mergeable_state")
    if not isinstance(gates, dict):
        gates = {}
    tasks = gates.get("check_tasks_num", row.get("check_tasks_num"))
    outer_tasks = row.get("check_tasks_num", tasks)
    require(
        all(isinstance(group, list) and all(isinstance(person, dict) for person in group)
            for group in (people, formal, testers))
        and all(type(person.get("accept")) is bool for person in people)
        and type(count) is int and count >= 0
        and type(tasks) is int and tasks >= 0
        and type(outer_tasks) is int and outer_tasks == tasks
        and all(isinstance(key, str) for key in gates),
        "incomplete GitCode review or check metadata",
    )
    if any(_rejected(item) for item in (row, gates, *people, *formal, *testers)):
        return "changes_requested", False

    reviewers = people + formal
    review = "approved" if reviewers else "none"
    if (
        count != len(people) or not all(map(_accepted, reviewers))
        or row.get("review_status") not in (None, "", "approved")
        or row.get("approval_status") not in (None, "", "approved")
    ):
        review = "pending"

    ready = (
        review != "pending" and all(map(_accepted, testers)) and tasks == 0
        and row.get("pipeline_status") in (None, "", "passed", "success")
        and row.get("test_status") in (None, "", "passed", "success")
        and not any(row.get(k) for k in ("draft", "work_in_progress", "conflict", "has_conflicts"))
        and _mergeable(row, gates, phase)
    )
    return review, ready


def snapshot(project, number, branch, commit, receipt, *, merged, fetch):
    """Recheck a receipt already validated by the caller against its tree and full pin."""
    require(
        isinstance(project, dict) and project.get("backend") == "gitcode"
        and isinstance(project.get("production"), dict)
        and project["production"].get("schema") == "gitfab.project.gitcode-linux.v1"
        and isinstance(project.get("id"), str) and project["id"]
        and (merged is None or type(merged) is bool) and callable(fetch),
        "expected a GitCode Linux project and a read-only PR lookup",
    )
    slug, target = project.get("repo"), project.get("branch")
    require(
        isinstance(receipt, dict) and receipt.get("verified") is True
        and type(receipt.get("exit_code")) is int and receipt["exit_code"] == 0
        and receipt.get("repo") == slug and receipt.get("project") == project["id"]
        and receipt.get("sha") == commit and receipt.get("platform") == "linux/amd64"
        and receipt.get("agent_spec") == "2.0.0",
        "not a successful GitCode Linux receipt for the requested commit",
    )
    try:
        digest = delivery_checks.receipt_digest(receipt)
    except TypeError:
        raise ValueError("invalid Linux receipt") from None
    candidate = _candidate(slug, number, target, branch, commit, receipt.get("tree"), digest)

    def read():
        row = fetch("gitcode", slug, f"/pulls/{number}")
        require(isinstance(row, dict), "invalid GitCode PR")
        # Snapshot the entire response before the second read. Plain dict
        # equality conflates booleans with 0/1 and misses in-place mutations.
        try:
            return row, json.dumps(row, sort_keys=True, allow_nan=False)
        except TypeError:
            raise ValueError("invalid GitCode PR") from None

    _, first = read()
    row, second = read()
    require(first == second, "GitCode PR changed during observation")
    phase = _phase(row, candidate, merged)
    review, ready = _conditions(row, phase)
    result = {
        "id": project["id"], "platform": "gitcode", "slug": slug, "pr": number,
        "target": target, "url": f"https://gitcode.com/{slug}/merge_requests/{number}",
        "head_confirmed": True, "sha": commit, "head": branch,
        "state": phase, "merged": phase == "merged", "platform_review": review,
        "same_sha": True, "pipeline_status": None, "ci": [],
        "last_read": datetime.now().astimezone().isoformat(timespec="seconds"),
    }
    if ready:
        result["gitcode_check"] = dict(candidate, phase=phase, review=review)
    return result


def verify_dispatch(project, build, review):
    """Bind the dispatch to the open PR already checked against the signed test report."""
    proof = review.get("gitcode_check")
    require(isinstance(proof, dict), "missing independent GitCode review proof")
    slug = project["repo"]
    number = proof.get("number")
    expected = _candidate(
        slug, number, project["branch"], build.get("branch"), build["sha"],
        proof.get("tree"), proof.get("receipt_digest"),
    )
    require(
        build.get("pr") == f"https://gitcode.com/{slug}/merge_requests/{number}"
        and build["platform_review"] in ("none", "approved")
        and proof == dict(expected, phase="open", review=build["platform_review"]),
        "wrong independent GitCode review proof",
    )


def verify_progress(before, after):
    """The reviewed, open PR must now be merged with its original Linux receipt."""
    require(isinstance(before, dict) and isinstance(after, dict), "missing GitCode Linux check")
    candidate = _candidate(
        before.get("repo"), before.get("number"), before.get("base"), before.get("head"),
        before.get("head_sha"), before.get("tree"), before.get("receipt_digest"),
    )
    first, last = before.get("review"), after.get("review")
    require(
        first in ("none", "approved") and last in (first, "approved")
        and before == dict(candidate, phase="open", review=first)
        and type(after.get("number")) is int
        and after == dict(candidate, phase="merged", review=last),
        "GitCode Linux candidate changed or review regressed",
    )
