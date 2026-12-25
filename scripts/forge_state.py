"""Bind an upserted pull request to the commit observed through the read APIs."""

import time


def observe_pull(forge, pull, branch, commit, *, pause=time.sleep, independent=False):
    # A forge can serve the old ref in the listing returned before a PATCH. Never
    # replay the write. Both detail reads must identify this PR and this commit.
    number = pull["number"]
    for delay in (0, 1, 2, 4, 8):
        if delay:
            pause(delay)
        if independent:
            # No provider CI. Check the pushed ref as well as the PR detail.
            if forge("branch", branch)["sha"] != commit:
                continue
            state = "none"
        else:
            checks = forge("checks", number, allow_failure=True)
            if checks["number"] != number:
                raise ValueError("unexpected PR in checks")
            if checks["headSha"] != commit:
                continue
            state = checks["checks"]
        review = forge("review", number, allow_failure=True)
        if review["number"] != number:
            raise ValueError("unexpected PR in review")
        if review["headSha"] != commit:
            continue
        if not independent and pull["headSha"] != commit and forge("branch", branch)["sha"] != commit:
            continue
        return {**pull, "headSha": commit}, state, review["review"]
    raise ValueError("PR head mismatch")


def production_ready(checks, platform_review):
    return checks == "success" and platform_review in {"approved", "none"}


def checked_merge(forge, git, project, pull, commit, branch, receipt):
    """Require the reviewed commit in the target's history with an identical tree.

    Keep tagging the actual tested commit, even when a hosting provider uses a
    separate merge commit. Squashes and rebases need fresh tests and review.
    """
    import re

    def expect(value, reason):
        if not value:
            raise ValueError(reason)

    number = pull["number"]
    target = project["branch"]
    repo = project["repo"].lower()
    record = forge("integration", number)
    expect(
        record.get("number") == number and record.get("merged") is True
        and record.get("headSha") == pull.get("headSha") == receipt["sha"] == commit
        and record.get("base") == target and record.get("head") == branch
        and (record.get("sourceRepo") or "").lower() == repo
        and (record.get("targetRepo") or "").lower() == repo,
        "a merged PR in the selected project is required",
    )
    tip = forge("branch", target)["sha"]
    expect(re.fullmatch("[0-9a-f]{40}", tip) and record.get("mergeSha") in (None, "", tip),
           "default branch moved after merge")
    git("fetch", "--no-tags", "origin", "refs/heads/" + target)
    expect(git("rev-parse", "FETCH_HEAD").decode().strip() == tip, "API and Git disagree on merge")
    # A non-zero exit from git is a hard stop, including a non-ancestor.
    git("merge-base", "--is-ancestor", project["baseline"], commit)
    git("merge-base", "--is-ancestor", commit, tip)
    tree = git("rev-parse", commit + "^{tree}").decode().strip()
    expect(tree == receipt["tree"] == git("rev-parse", tip + "^{tree}").decode().strip(),
           "merged tree is different from the tested tree")
    expect(forge("branch", target)["sha"] == tip, "default branch moved during verification")
    return {**record, "targetSha": tip, "tree": tree}
