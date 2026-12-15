"""Bind an upserted pull request to the commit observed through the read APIs."""

import time


def observe_pull(forge, pull, branch, commit, *, pause=time.sleep):
    # A forge can serve the old ref in the listing returned before a PATCH. Never
    # replay the write. Both detail reads must identify this PR and this commit.
    number = pull["number"]
    for delay in (0, 1, 2, 4, 8):
        if delay:
            pause(delay)
        checks = forge("checks", number, allow_failure=True)
        if checks["number"] != number:
            raise ValueError("unexpected PR in checks")
        if checks["headSha"] != commit:
            continue
        review = forge("review", number, allow_failure=True)
        if review["number"] != number:
            raise ValueError("unexpected PR in review")
        if review["headSha"] != commit:
            continue
        if pull["headSha"] != commit and forge("branch", branch)["sha"] != commit:
            continue
        return {**pull, "headSha": checks["headSha"]}, checks["checks"], review["review"]
    raise ValueError("PR head mismatch")
