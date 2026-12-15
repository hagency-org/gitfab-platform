"""Keep rejected, unpublished rehearsal attempts and their signed event streams separate from releases."""

import hashlib
import json
import re


def need(ok, message):
    if not ok:
        raise RuntimeError(message)


def digest(blob):
    return "sha256:" + hashlib.sha256(blob).hexdigest()


def read(path):
    return json.loads(path.read_bytes())


def proof(rows, item, tests, reviews, report):
    """Require two reworks, distinct commits, a final refusal, and no publishing stage."""
    ident = item["run"]
    project = item["project"]
    tasks = [v for v in rows if v["schema_version"] == "gitfab.task.v1"]
    need(all(r["schema_version"] != "gitfab.release.v1" for r in rows), "unexpected release")
    need(
        all(
            t["task_id"] == t["run_id"] == ident
            and t["project_id"] == project
            and t["signature"]
            and t["phase"] not in ("release", "deploy")
            for t in tasks
        ),
        "wrong rejected task",
    )
    verdicts = [r for r in tasks if r["phase"] == "review" and r["status"] != "running"]
    results = [r for r in tasks if r["phase"] == "execute" and r["status"] != "running"]
    need(
        len(verdicts) == len(results) == len(tests) == len(reviews) == 3
        and [t["status"] for t in verdicts] == ["failed", "failed", "manual_intervention"]
        and tasks[-1] == verdicts[-1]
        and len({r["commit_sha"] for r in results}) == 3,
        "unexpected intervention sequence",
    )
    need(
        not report["ok"]
        and report["mode"] == "rehearsal"
        and report["command"] == "run-project"
        and report["acceptance_run_id"] == item["report"]
        and report["project_id"] == project
        and report["failure_stage"] == "wait_for_completion"
        and len(report["projects"]) == 1,
        "missing original failure",
    )
    earlier = report["projects"][0]
    need(
        earlier["run"] == ident
        and earlier["stage"] == "manual"
        and earlier["final_sha"] == verdicts[-1]["commit_sha"],
        "unexpected earlier attempt",
    )
    for i, (run, event, test, review) in enumerate(zip(results, verdicts, tests, reviews)):
        result = json.loads(test)
        decision = json.loads(review)
        need(
            run["status"] == "failed"
            and run["round"] == event["round"] == result["round"] == i
            and run["commit_sha"] == event["commit_sha"] == result["sha"] == decision["sha"]
            and not result["passed"]
            and result["cases_digest"] == earlier["fixtures_sha256"]
            and result["spec_digest"] == decision["spec_digest"] == event["spec_ref"]
            and decision["verdict"] == "reject"
            and decision["report_digest"] == digest(test)
            and rows.index(run) < rows.index(event)
            and (i == 0 or rows.index(verdicts[i - 1]) < rows.index(run)),
            "test or verdict does not belong to this attempt",
        )
    return dict(
        project=project,
        run=ident,
        attempts=len(results),
        automatic_reworks=len(results) - 1,
        outcome="manual_intervention",
        events=len(rows),
        signed=sum(bool(r.get("signature")) for r in rows),
    )


def capture_rejections(source, home, obs, items):
    record = []
    for item in items:
        ident = item["run"]
        need(
            re.fullmatch("gf-[a-f0-9]{20}", ident) and re.fullmatch("ac-[a-f0-9-]{36}", item["report"]),
            "bad stopped task id",
        )
        folder = obs / "rejected" / ident
        folder.mkdir(parents=True)

        def copy(path):
            need(path.is_file() and not path.is_symlink(), "missing intervention material")
            blob = path.read_bytes()
            (folder / path.name).write_bytes(blob)
            return blob

        events = copy(home / "memory" / ident / "events.jsonl")
        need(
            digest(events) == item["events_digest"],
            "journal changed after the operator selected the task",
        )
        report = copy(source / "reports" / (item["report"] + ".json"))
        artifacts = home / "artifacts" / ident
        for i in range(3):
            for name in ("tests", "review"):
                copy(artifacts / f"{name}-{i}.json")
        occurrence = False
        if item["project"] == "DEMO-05":
            # Save only the diagnosis, never a full local build log.
            error = b"couldn't read " + bytes([96]) + b"src/../tests/fixtures/valid.jsonl" + bytes([96])
            logs = list((home / "logs").glob(ident + "-*.log"))
            occurrence = len(logs) == 3 and all(error in f.read_bytes() for f in logs)
        record.append({**item, "report_digest": digest(report), "missing_ledger_sample": occurrence})
    (obs / "rejected.json").write_text(
        json.dumps(record, sort_keys=True, indent=2) + "\n", encoding="utf8"
    )


def verify_rejections(obs, success, verify):
    records = read(obs / "rejected.json")
    unique = set()
    results = []
    for item in records:
        ident = item["run"]
        need(
            re.fullmatch("gf-[a-f0-9]{20}", ident)
            and re.fullmatch("ac-[a-f0-9-]{36}", item["report"])
            and ident not in unique
            and ident not in success,
            "unexpected repeated identifier",
        )
        unique.add(ident)
        folder = obs / "rejected" / ident
        file = folder / "events.jsonl"
        report = folder / (item["report"] + ".json")
        need(
            digest(file.read_bytes()) == item["events_digest"]
            and digest(report.read_bytes()) == item["report_digest"],
            "wrong intervention material",
        )
        verified = verify(file)
        events = [json.loads(line) for line in file.read_bytes().splitlines()]
        tests = [(folder / f"tests-{i}.json").read_bytes() for i in range(3)]
        reviews = [(folder / f"review-{i}.json").read_bytes() for i in range(3)]
        outcome = proof(events, item, tests, reviews, read(report))
        need(
            verified["ok"]
            and verified["signed"] == outcome["signed"]
            and verified["events"] == outcome["events"],
            "intervention evidence could not be verified",
        )
        results.append({**outcome, "missing_ledger_sample": item["missing_ledger_sample"]})
    return results
