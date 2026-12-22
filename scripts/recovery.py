"""Recover only a specific, previously verified release in the same deployment log."""

import http.client
import json

from production import require

IDENTITY = {
    "receipt_id": "release_id",
    "tag": "tag",
    "sha": "commit_sha",
    "image": "image_digest",
    "image_ref": "image_ref",
    "sbom_digest": "sbom_digest",
}


def matches(receipt, deployment):
    return deployment["healthy"] is True and all(
        deployment[k] == receipt[field] for k, field in IDENTITY.items()
    )


def successful_link(current, target, latest):
    change = latest["rollback"]
    return (
        change.get("from_release_id") == current["release_id"]
        and change.get("target_release_id") == target["release_id"]
        and latest["release_id"] not in (current["release_id"], target["release_id"])
        and change["result"] == "passed"
        and change["exit_code"] == 0
        and all(
            latest[field] == target[field]
            for field in [
                *list(IDENTITY.values())[1:],
                "project_id",
                "repo_ref",
                "git_backend",
                "task_id",
                "sbom_ref",
                "artifact_digest",
            ]
        )
    )


def plan(history, original, rolled_back=None):
    """Given a verified healthy receipt log, return the exact switch or an idempotent readback."""
    current = original if rolled_back is None else rolled_back
    require(len(history) >= 2, "no healthy predecessor")
    applied = not matches(history[-1], current)
    at = len(history) - (2 if applied else 1)
    require(at >= 1 and matches(history[at], current), "deployment superseded")
    source, target = history[at], history[at - 1]
    require(
        current["previous"] == target["tag"]
        and source["release_id"] != target["release_id"]
        and all(source[k] == target[k] for k in ("project_id", "repo_ref", "git_backend")),
        "unrelated deployment",
    )
    if rolled_back is None:
        require(
            source["rollback"]["result"] == "available"
            and source["rollback"]["target_release_id"] == target["release_id"],
            "wrong prior deployment",
        )
    else:
        require(
            at >= 2
            and matches(target, original)
            and original["previous"] == source["tag"]
            and successful_link(target, history[at - 2], source)
            and target["rollback"]["target_release_id"] == history[at - 2]["release_id"],
            "not the original release",
        )
    require(
        not applied or successful_link(source, target, history[-1]), "different switch already executed"
    )
    return source, target, applied


def running_image(run, instance, project):
    name = f"gitfab-{instance}-{project.lower()}"
    raw = run(
        "docker",
        "container",
        "inspect",
        "--format",
        '{{index .Config.Labels "io.gitfab.instance"}} {{.Image}} {{.State.Running}}',
        name,
    )
    fields = raw.decode().strip().split()
    require(
        len(fields) == 3 and fields[0] == instance and fields[2] == "true",
        "container identity mismatch",
    )
    return fields[1]


def probe(port, receipt):
    for path in ("/health", "/version"):
        connection = http.client.HTTPConnection("127.0.0.1", int(port), timeout=4)
        try:
            connection.request("GET", path)
            response = connection.getresponse()
            body = response.read(8193)
            require(response.status == 200 and len(body) <= 8192, "unhealthy deployment")
            if path == "/version":
                observed = json.loads(body)
                require(
                    observed["version"] == receipt["tag"]
                    and observed["git_sha"] == receipt["commit_sha"],
                    "active version differs from the last receipt",
                )
        finally:
            connection.close()
