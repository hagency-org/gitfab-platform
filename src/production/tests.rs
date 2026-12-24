use super::*;
use crate::domain::{Action, Decision, Human, Intake, Job, ModelCall, Stage};
use serde_json::json;
use std::process::Command;

const OWNER: &str = "@member:team.example";
const BOT: &str = "@coordinator:team.example";
const ROOM: &str = "!work:team.example";

fn profile() -> Config {
    let proposal = "# DEMO-01 · 核对运行版本\n\n保留旧接口。\n";
    let mut h: Value =
        serde_json::from_str(include_str!("../../config/space.example.json")).unwrap();
    h["hagency"]["coordinator"] = json!(BOT);
    h["hagency"]["ui_only"] = json!(false);
    h["owner"] = json!(OWNER);
    h["mode"] = json!("live");
    h["platform"] = json!("linux/amd64");
    h["registry"] = json!("127.0.0.1:15001/test");
    h["projects"] = json!([{
        "id":"DEMO-01","title":"版本核对","backend":"github","repo":"team/demo",
        "branch":"main","baseline":"1".repeat(40),"port":19001,
        "prd_digest":sha256(b"prd"),"tests_digest":sha256(b"suite"),
        "production":{
            "schema":"gitfab.project.v1","proposal":proposal,"proposal_digest":sha256(proposal.as_bytes()),
            "protected_digest":sha256(b"protected"),"suites":{"delivery":["probe"]}
        }
    }]);
    let c: Config = serde_json::from_value(h).unwrap();
    c.validate().unwrap();
    c
}

fn scoped() -> (Config, Intake) {
    let mut c = profile();
    let h = c.hagency.as_mut().unwrap();
    h.space = None;
    h.room = ROOM.into();
    (
        c,
        Intake {
            matrix: true,
            room: ROOM.into(),
            project: "DEMO-01".into(),
            sender: OWNER.into(),
            request: "核对批准版本".into(),
            root: "$request".into(),
        },
    )
}

fn request() -> Run {
    let (c, i) = scoped();
    Run::new(&c, i, 100).unwrap()
}

fn decision(r: &Run) -> Action {
    Action::Human(Human::Decide {
        approve: true,
        revision: r.spec.revision,
        spec_digest: r.spec.digest.clone(),
    })
}

fn call(r: &Run, role: &str) -> ModelCall {
    serde_json::from_value(json!({
        "role":role,"model":"hagency/managed","requested_model":"hagency/managed",
        "prompt_digest":sha256(b"request"),"response_digest":sha256(b"reply"),
        "room":{"mxid":r.order.as_ref().unwrap().agents.actor(role).unwrap(),"room":r.order.as_ref().unwrap().destination(ROOM, role),
                "task_id":r.id,"spec_digest":r.spec.digest,"round":r.round,
                "request_event":format!("$req-{role}"),"reply_event":format!("$reply-{role}")}
    }))
    .unwrap()
}

fn candidate() -> (Run, Review) {
    candidate_for("github")
}

fn candidate_for(backend: &str) -> (Run, Review) {
    candidate_via(backend, None)
}

fn candidate_via(backend: &str, review_room: Option<&str>) -> (Run, Review) {
    candidate_with_policy(backend, review_room, "gitfab.project.v1")
}

fn candidate_with_policy(backend: &str, review_room: Option<&str>, schema: &str) -> (Run, Review) {
    review_candidate(backend, review_room, schema, "DEMO-01")
}

fn review_candidate(
    backend: &str,
    review_room: Option<&str>,
    schema: &str,
    project: &str,
) -> (Run, Review) {
    let (mut c, mut i) = scoped();
    i.project = project.into();
    c.projects[0].id = project.into();
    let policy = c.projects[0].production.as_mut().unwrap();
    policy.proposal = policy.proposal.replace("DEMO-01", project);
    policy.proposal_digest = sha256(policy.proposal.as_bytes());
    c.hagency.as_mut().unwrap().review_room = review_room.map(str::to_owned);
    c.projects[0].backend = backend.into();
    c.projects[0].production.as_mut().unwrap().schema = schema.into();
    let mut r = Run::new(&c, i, 100).unwrap();
    r.advance(&decision(&r), OWNER, "$approved", 110).unwrap();
    r.advance(&Action::Start(Job::Execute), "supervisor", "job-1", 120)
        .unwrap();
    let build = Build {
        agent: Some(Box::new(call(&r, "implementer"))),
        sha: "2".repeat(40),
        report_digest: sha256(b"report"),
        tests_passed: true,
        pr: if backend == "gitcode" {
            "https://gitcode.com/team/demo/merge_requests/1".into()
        } else {
            "https://example.org/pull/1".into()
        },
        checks: "pending".into(),
        platform_review: "none".into(),
        branch: format!("gitfab/{}", r.id),
        commit_url: "https://example.org/commit".into(),
        report: "local-test".into(),
    };
    let review = Review {
        integration: None,
        gitcode_check: None,
        agent: Some(call(&r, "reviewer")),
        checks: Some("success".into()),
        platform_review: Some("none".into()),
        verdict: Decision::Approve,
        reason: "符合规格".into(),
        sha: build.sha.clone(),
        report_digest: build.report_digest.clone(),
        spec_digest: r.spec.digest.clone(),
    };
    r.advance(&Action::Built(build), "supervisor", "job-2", 130)
        .unwrap();
    r.advance(&Action::Start(Job::Review), "supervisor", "job-3", 140)
        .unwrap();
    (r, review)
}

fn tests(r: &Run) -> Value {
    let pin = r.project.production.as_ref().unwrap();
    let gate = increments::definition(&r.project.id).unwrap();
    let row = |after: bool| {
        json!({
        "project":r.project.id,"gate":gate.digest,"image":sha256(b"image"),
        "sha":if after{&r.build.as_ref().unwrap().sha}else{&r.project.baseline},
        "source":if after{sha256(b"tree")}else{sha256(b"old")},"log_digest":sha256(b"run"),
        "exit_code":i32::from(!after),"verdict":if after{"passed"}else{"missing"},
        "items":[
            {"key":"behavior","source":"tests/increment.rs","verdict":if after{"pass"}else{"fail"},"test":"compare_complete_sha"},
            {"key":"limits","source":"tests/increment.rs","verdict":if after{"pass"}else{"fail"},"test":"reject_malformed_sha"}
        ]})
    };
    json!({"project_ci":{
        "increment":{"schema":"gitfab.increment.v1","before":row(false),"after":row(true),"spec":r.spec.digest},
        "schema":"gitfab.project-ci.v1","project":r.project.id,"repo":r.project.repo,
        "sha": r.build.as_ref().unwrap().sha, "tree":"3".repeat(40),"source_digest":sha256(b"tree"),
        "baseline":r.project.baseline,"spec_digest":r.spec.digest,"proposal_digest":pin.proposal_digest,
        "protected_digest":pin.protected_digest,"image":sha256(b"image"),"log_digest":sha256(b"log"),
        "agent_spec":"2.0.0","platform":"linux/amd64","exit_code":0,"verified":true,
        "reports":{"delivery":{"id":"delivery","state":"verified","passed":1,"reviewed":0,
            "items":[{"key":"probe","verdict":"pass","source":"tests/delivery.rs","test":"health"}]}}
    }})
}

fn python(class: &str) {
    let output = Command::new("python3")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["-B", "tests/test_production.py", class])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!String::from_utf8_lossy(&output.stderr).contains("Ran 0 tests"));
}

// @spec: production/toolchain
#[test]
fn check_final_runtime_before_the_pinned_runner_is_used() {
    python("RunnerTools");
}

// @spec: production/baseline
#[test]
fn production_pins_and_committed_sources() {
    python("Baseline");
    let mut c = profile();
    let p = c.projects[0].production.as_mut().unwrap();
    p.suites.get_mut("delivery").unwrap().push("probe".into());
    assert!(c.validate().is_err());
    let mut c = profile();
    c.projects[0]
        .production
        .as_mut()
        .unwrap()
        .proposal
        .push('x');
    assert!(c.validate().is_err());
}

// @spec: production/approval
#[test]
fn production_approval_binds_version_sender_and_project() {
    let mut r = request();
    let first = decision(&r);
    assert!(r.advance(&first, BOT, "$auto", 110).is_err());
    assert!(r.advance(&first, OWNER, "$request", 110).is_err());
    assert!(r.advance(&first, OWNER, "cli", 110).is_err());
    assert!(
        r.advance(&Action::Start(Job::Execute), "supervisor", "job", 110)
            .is_err()
    );
    r.advance(
        &Action::Human(Human::Revise {
            body: "增加错误路径".into(),
        }),
        OWNER,
        "$edit",
        120,
    )
    .unwrap();
    assert!(r.advance(&first, OWNER, "$approve", 130).is_err());
    let current = decision(&r);
    let mut stale = r.clone();
    stale.project.baseline = "9".repeat(40);
    assert!(stale.advance(&current, OWNER, "$approve", 130).is_err());
    r.advance(&current, OWNER, "$approve", 130).unwrap();
    assert_eq!(r.stage, Stage::Queued);
    assert_eq!(r.spec.approval_event.as_deref(), Some("$approve"));
}

// @spec: production/evidence
#[test]
fn production_ci_binds_exact_tested_source() {
    python("Evidence");
    let (r, _) = candidate();
    let build = r.build.as_ref().unwrap();
    let mut report = tests(&r);
    r.check_project_ci(build, &report).unwrap();
    for key in [
        "project",
        "baseline",
        "sha",
        "spec_digest",
        "proposal_digest",
        "protected_digest",
        "verified",
        "source_digest",
        "agent_spec",
        "reports",
    ] {
        let mut other = report.clone();
        other["project_ci"][key] = Value::Null;
        assert!(r.check_project_ci(build, &other).is_err(), "accepted {key}");
    }
    report["project_ci"]["reports"]["delivery"]["items"][0]["verdict"] = json!("skip");
    assert!(r.check_project_ci(build, &report).is_err());
    let mut files = BTreeMap::from([
        ("src/main.rs".to_owned(), sha256(b"reviewed")),
        ("specs/next.md".to_owned(), sha256(b"approved")),
    ]);
    let mut pin = r.project.production.unwrap();
    pin.proposal_digest = sha256(b"approved");
    let first = format!("specs/next.md\0{}\n", pin.proposal_digest);
    pin.protected_digest = sha256(first.as_bytes());
    let expected = json!({"source_digest":sha256(format!("{first}src/main.rs\0{}\n",sha256(b"reviewed")).as_bytes())});
    pin.check_source(&files, &expected).unwrap();
    files.insert("src/main.rs".into(), sha256(b"changed"));
    assert!(pin.check_source(&files, &expected).is_err());
}

// @spec: production/checks
#[test]
fn production_requires_checks_and_an_independent_reviewer() {
    python("Checks");
    let (mut r, review) = candidate();
    for state in ["none", "pending", "failure", "neutral", "skipped"] {
        let mut bad = review.clone();
        bad.checks = Some(state.into());
        assert!(
            r.advance(&Action::Reviewed(bad), "supervisor", "review", 150)
                .is_err()
        );
    }
    let mut bad = review.clone();
    bad.agent.as_mut().unwrap().room.as_mut().unwrap().mxid =
        r.order.as_ref().unwrap().agents.implementer.clone();
    assert!(
        r.advance(&Action::Reviewed(bad), "supervisor", "review", 150)
            .is_err()
    );
    let mut delayed = review.clone();
    delayed.checks = Some("none".into());
    delayed.agent = None;
    delayed.verdict = Decision::Blocked;
    r.advance(&Action::Reviewed(delayed), "supervisor", "wait", 150)
        .unwrap();
    assert_eq!(r.retry, Some(Job::Review));
    assert!(
        r.advance(&Action::Start(Job::Release), "supervisor", "premature", 160)
            .is_err()
    );
    r.advance(
        &Action::Human(Human::Recover {
            note: "检查已完成".into(),
        }),
        OWNER,
        "$retry",
        170,
    )
    .unwrap();
    assert_eq!(r.stage, Stage::ReviewReady);
}

// @spec: production/release
#[test]
fn production_needs_a_matching_merge_after_review() {
    python("Merge");
    let (mut r, review) = candidate();
    r.advance(&Action::Reviewed(review), "supervisor", "review", 150)
        .unwrap();
    assert_eq!(r.stage, Stage::Manual);
    assert_eq!(r.retry, Some(Job::Release));
    assert!(
        r.advance(&Action::Start(Job::Release), "supervisor", "premature", 160)
            .is_err()
    );
    r.advance(
        &Action::Human(Human::Recover {
            note: "已合入".into(),
        }),
        OWNER,
        "$resume",
        170,
    )
    .unwrap();
    r.advance(&Action::Start(Job::Release), "supervisor", "release", 180)
        .unwrap();
    let build = r.build.as_ref().unwrap();
    let tests = tests(&r);
    let pr = json!({"number":1,"headSha":build.sha,"url":build.pr});
    let link = json!({
        "number":1,"headSha":build.sha,"head":build.branch,"base":"main","merged":true,
        "sourceRepo":"team/demo","targetRepo":"team/demo","mergeSha":"4".repeat(40),
        "targetSha":"4".repeat(40),"tree":tests["project_ci"]["tree"],
        "source_digest":tests["project_ci"]["source_digest"],"project":r.project.id,
        "baseline":r.project.baseline,"spec_digest":r.spec.digest,"report_digest":build.report_digest,
        "checks":"success","review":"none",
        "github_check": {"schema":"gitfab.github-check.v1","number":1,"state":"success",
            "repo":"team/demo","sha":build.sha,"context":"gitfab/linux-project","status_id":42,
            "receipt_digest":checks::receipt_digest(&tests["project_ci"]).unwrap()}
    });
    r.check_integration(&pr, &link, &tests).unwrap();
    for key in [
        "number",
        "headSha",
        "head",
        "base",
        "merged",
        "sourceRepo",
        "targetRepo",
        "targetSha",
        "tree",
        "source_digest",
        "project",
        "baseline",
        "spec_digest",
        "report_digest",
        "checks",
        "github_check",
        "review",
    ] {
        let mut bad = link.clone();
        bad[key] = Value::Null;
        assert!(
            r.check_integration(&pr, &bad, &tests).is_err(),
            "allowed changed {key}"
        );
    }
}

// @spec: production/isolation
#[test]
fn production_is_not_a_rehearsal_or_a_ui_task() {
    let mut c = profile();
    c.mode = Mode::Rehearsal;
    assert!(c.validate().is_err());
    let mut c = profile();
    c.hagency.as_mut().unwrap().ui_only = true;
    assert!(c.validate().is_err());
    let mut c = profile();
    c.hagency.as_mut().unwrap().base = "https://127.0.0.1".into();
    assert!(c.validate().is_err());
    let mut c = profile();
    c.hagency.as_mut().unwrap().coordinator = OWNER.into();
    assert!(c.validate().is_err());
    let (mut c, mut i) = scoped();
    assert!(c.validate().is_err());
    i.request = "UI 首页".into();
    assert!(Run::new(&c, i.clone(), 100).is_err());
    i.request = "版本核对".into();
    c.hagency.as_mut().unwrap().agents = None;
    assert!(Run::new(&c, i, 100).is_err());
}

fn check_change(case: &str) {
    let out = Command::new("python3")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["-B", "tests/test_increments.py", case])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && !err.contains("Ran 0 tests"),
        "{err}"
    );
}

// @spec: increments/entry
#[test]
fn project_route_is_distinct_from_legacy_ui() {
    let out = Command::new("node")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .arg("tests/increment_entry.cjs")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let (c, mut intent) = scoped();
    intent.request = "UI 旧提案".into();
    assert!(Run::new(&c, intent.clone(), 1).is_err());
    intent.request = "请按项目提案实现以下需求。核对运行版本。".into();
    let r = Run::new(&c, intent, 1).unwrap();
    assert!(!r.ui_order());
    assert!(r.spec.body.contains("核对运行版本。"));
}

// @spec: increments/contract
#[test]
fn protected_test_is_visible_and_pinned_in_the_approved_spec() {
    let mut hashes = BTreeSet::new();
    for i in 1..=5 {
        let id = format!("DEMO-0{i}");
        let gate = increments::definition(&id).unwrap();
        let reference = Command::new("python3")
            .current_dir(format!("{}/scripts", env!("CARGO_MANIFEST_DIR")))
            .args([
                "-B",
                "-c",
                "import increment_gate,sys;print(increment_gate.digest(sys.argv[1]))",
                &id,
            ])
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8(reference.stdout).unwrap().trim(),
            gate.digest
        );
        assert!(hashes.insert(gate.digest));
    }
    let mut r = request();
    let gate = increments::definition("DEMO-01").unwrap();
    assert!(r.spec.body.contains(&gate.criteria().unwrap()));
    r.spec.body = r
        .spec
        .body
        .replace(&gate.digest, &sha256(b"different test"));
    r.spec.digest = digest(&(&r.id, &r.project, r.spec.revision, &r.spec.body)).unwrap();
    assert!(r.check_production_approval(OWNER, "$confirmation").is_err());
}

// @spec: increments/startup
#[test]
fn isolate_startup_and_keep_the_services_concurrent() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("probe");
    let compile = Command::new("rustc")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .env("PROBE_EXE", &bin)
        .args(["--edition=2024", "tests/support/http_startup.rs", "-o"])
        .arg(&bin)
        .output()
        .unwrap();
    assert!(
        compile.status.success(),
        "{}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let output = Command::new(&bin).current_dir(dir.path()).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

// @spec: increments/before
#[test]
fn distinguish_missing_behavior_from_a_broken_build() {
    check_change("Control");
}

// @spec: increments/after
#[test]
fn do_not_release_an_unchanged_or_partially_tested_project() {
    check_change("Change");
    let (r, _) = candidate();
    let build = r.build.as_ref().unwrap();
    let evidence = tests(&r);
    r.check_project_ci(build, &evidence).unwrap();
    for phase in ["before", "after"] {
        for name in [
            "gate",
            "sha",
            "verdict",
            "exit_code",
            "image",
            "items",
            "source",
            "project",
        ] {
            let mut edited = evidence.clone();
            edited["project_ci"]["increment"][phase][name] = json!("bad");
            assert!(
                r.check_project_ci(build, &edited).is_err(),
                "accepted {phase} {name}"
            );
        }
    }
}

// @spec: increments/archive
#[test]
fn only_replay_source_from_a_checked_production_archive() {
    check_change("Archive");
}

fn originals() -> (
    crate::domain::Deployment,
    crate::domain::Deployment,
    crate::domain::Deployment,
) {
    use crate::domain::Deployment;
    let first = Deployment {
        receipt_id: "primary".into(),
        tag: "v2".into(),
        sha: "2".repeat(40),
        healthy: true,
        image: sha256(b"image"),
        image_ref: "local/target".into(),
        sbom_digest: sha256(b"inventory"),
        previous: Some("v1".into()),
    };
    let back = Deployment {
        receipt_id: "back".into(),
        tag: "v1".into(),
        sha: "1".repeat(40),
        healthy: true,
        image: sha256(b"prior"),
        image_ref: "local/prior".into(),
        sbom_digest: sha256(b"history"),
        previous: Some("v2".into()),
    };
    let restored = Deployment {
        receipt_id: "return".into(),
        ..first.clone()
    };
    (first, back, restored)
}

// @spec: restore/evidence
#[test]
fn recovery_verifies_all_three_signed_receipts_and_links() {
    use crate::domain::Deployment;
    use gitfab_events::sign::{Key, Keyring};
    let mut run = request();
    let key = Key::generate("runner").unwrap();
    let mut ring = Keyring::default();
    ring.insert("runner", &key.public_base64()).unwrap();
    let sign = |value: &Value| key.sign(value, "runner.pub").unwrap();
    let (first, back, restored) = originals();
    let issue = |d: &Deployment, hop: Value| {
        sign(&json!({
            "schema_version":"gitfab.release.v1","release_id":d.receipt_id,"repo_ref":run.project.repo,
            "task_id":run.id,"git_backend":"github","artifact_digest":d.image,"image_ref":d.image_ref,
            "deployed_at":"2026-12-01T00:00:00Z","project_id":run.project.id,"commit_sha":d.sha,
            "image_digest":d.image,"tag":d.tag,"sbom_ref":"sbom/s.spdx.json","runner_id":"worker",
            "sbom_digest":d.sbom_digest,"healthcheck":{"git_sha":d.sha,"version":d.tag,"result":"passed","exit_code":0},
            "rollback":hop
        }))
    };
    let docs = BTreeMap::from([
        (
            "receipt.json",
            issue(
                &first,
                json!({"result":"available","target_release_id":"seed"}),
            ),
        ),
        (
            "rollback-receipt.json",
            issue(
                &back,
                json!({"result":"passed","exit_code":0,"target_release_id":"seed","from_release_id":"primary"}),
            ),
        ),
        (
            "restore-receipt.json",
            issue(
                &restored,
                json!({"result":"passed","exit_code":0,"target_release_id":"primary","from_release_id":"back"}),
            ),
        ),
    ]);
    run.deployment = Some(first);
    run.rollback = Some(back);
    let check = |items: &BTreeMap<&str, Value>| {
        crate::receipt::verify(&run, Job::Restore, &restored, &ring, |name| {
            items.get(name).cloned().context("missing receipt")
        })
    };
    check(&docs).unwrap();
    for name in docs.keys().copied() {
        let mut bad = docs.clone();
        bad.remove(name);
        assert!(check(&bad).is_err());
        let mut bad = docs.clone();
        bad.get_mut(name).unwrap()["runner_id"] = json!("unsigned");
        assert!(check(&bad).is_err());
        for field in [
            "repo_ref",
            "project_id",
            "tag",
            "image_ref",
            "commit_sha",
            "sbom_digest",
        ] {
            let mut record = docs[name].clone();
            record[field] = json!("other");
            bad.insert(name, sign(&record));
            assert!(check(&bad).is_err());
        }
        if name != "receipt.json" {
            for field in [
                "from_release_id",
                "target_release_id",
                "result",
                "exit_code",
            ] {
                let mut record = docs[name].clone();
                record["rollback"][field] = json!("other");
                bad.insert(name, sign(&record));
                assert!(check(&bad).is_err());
            }
        }
    }
}

// @spec: restore/thread
#[test]
fn production_switch_is_a_direct_reply_to_current_delivery() {
    use crate::{bridge::recovery::intent, domain::Deployment};
    let mut card = request();
    card.stage = Stage::Reporting;
    let d = Deployment {
        receipt_id: "release".into(),
        tag: "v2".into(),
        sha: "2".repeat(40),
        healthy: true,
        image: sha256(b"image"),
        image_ref: "local/target".into(),
        sbom_digest: sha256(b"inventory"),
        previous: Some("v1".into()),
    };
    card.deployment = Some(d);
    let mut run = card.clone();
    run.stage = Stage::Complete;
    run.version += 1;
    let body = format!("确认回退 {} v{}", run.id, run.version);
    let answer = json!({"body":body,"m.relates_to":{"rel_type":"m.thread","event_id":card.input.root,
        "m.in_reply_to":{"event_id":"$card"}}});
    assert!(matches!(
        intent(&card, &run, ROOM, &answer),
        Some(Human::Rollback)
    ));
    assert!(intent(&card, &run, "!other:example", &answer).is_none());
    let mut other = run.clone();
    other.version += 1;
    assert!(intent(&card, &other, ROOM, &answer).is_none());
    for text in [
        format!("不要{body}"),
        format!("{body} 吗"),
        "确认回退".into(),
    ] {
        let mut bad = answer.clone();
        bad["body"] = json!(text);
        assert!(intent(&card, &run, ROOM, &bad).is_none());
    }
    let mut bad = answer.clone();
    bad["m.relates_to"]["event_id"] = json!("$another");
    assert!(intent(&card, &run, ROOM, &bad).is_none());
    assert!(
        run.advance(&Action::Human(Human::Rollback), OWNER, "web-uuid", 100)
            .is_err()
    );
    assert!(
        run.advance(&Action::Human(Human::Rollback), OWNER, "$request", 100)
            .is_err()
    );
    assert!(
        run.advance(
            &Action::Human(Human::Rollback),
            "@another:t",
            "$command",
            100
        )
        .is_err()
    );
    assert!(
        run.advance(&Action::Human(Human::Rollback), OWNER, "$command", 100)
            .is_ok()
    );
    run.rollback = Some(Deployment {
        receipt_id: "back".into(),
        tag: "v1".into(),
        previous: Some("v2".into()),
        ..run.deployment.clone().unwrap()
    });
    run.stage = Stage::RolledBack;
    let mut reply = answer.clone();
    reply["body"] = json!(format!(
        "> <@bot:t> previous\n\n确认重新上线 {} v{}",
        run.id, run.version
    ));
    assert!(matches!(
        intent(&run, &run, ROOM, &reply),
        Some(Human::Restore)
    ));
    assert!(intent(&card, &run, ROOM, &reply).is_none());
}

fn in_progress() -> Run {
    let mut r = request();
    r.advance(&decision(&r), OWNER, "$approved", 110).unwrap();
    r.advance(&Action::Start(Job::Execute), "supervisor", "job-1", 120)
        .unwrap();
    r
}

fn python_packet(r: &Run) -> Value {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = Command::new("python3")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["-B","-c",r#"
import json,sys,tempfile
from pathlib import Path
sys.path.insert(0,"scripts")
import increment,room_jobs
import courier
from unittest.mock import patch
run=json.load(sys.stdin)
with tempfile.TemporaryDirectory() as name:
    root=Path(name)
    (root/'PRD.md').write_bytes(b'prd')
    context=increment.context(root,run,{'src/main.rs':'fn main() { println!("中文"); }'})
    with patch.dict('os.environ',GITFAB_OFFICE_TRANSPORT='/never-execute'),patch.object(courier,'room_agent') as send:
        send.return_value={"agent":{},"result":{}}
        room_jobs.rpc(None,None,run,{},increment.IMPLEMENT,context)
        print(json.dumps(send.call_args.args[0]))
"#]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&serde_json::to_vec(r).unwrap())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    serde_json::from_slice(&out.stdout).unwrap()
}

// @spec: dispatch/context
#[test]
fn python_implementation_packet_matches_the_real_matrix_contract() {
    use crate::bridge::agents::prompt;
    let r = in_progress();
    let input = python_packet(&r);
    let text = input["instructions"].as_str().unwrap();
    let data = &input["context"];
    let event = prompt(&r, text, data).unwrap();
    assert_eq!(
        event["io.gitfab.assignment.v1"]["spec_digest"],
        r.spec.digest
    );
    assert_eq!(
        event["m.mentions"]["user_ids"],
        json!([r.order.as_ref().unwrap().agents.implementer])
    );
    for (key, bad) in [
        ("project", json!(r.project.id)),
        ("round", json!(1)),
        ("spec", json!({"digest":r.spec.digest})),
    ] {
        let mut changed = data.clone();
        changed[key] = bad;
        assert!(prompt(&r, text, &changed).is_err());
    }
    let mut changed = data.clone();
    changed["project"]["baseline"] = json!("2".repeat(40));
    assert!(prompt(&r, text, &changed).is_err());
    let mut bad = r.clone();
    bad.spec.approved_by = Some(BOT.to_owned());
    assert!(prompt(&bad, text, data).is_err());
    assert!(prompt(&request(), text, data).is_err());
}

// @spec: dispatch/preview
#[test]
fn preview_cannot_create_approval_or_change_the_project() {
    let p = request().project;
    let mut args = json!({"project":p,"request":"核对版本","instructions":"implement",
        "current":{"src/main.rs":"fn main() {}"},"scaffold":{"Cargo.toml":"[package]"},"prd":"prd"});
    let draft = |v: &Value| preview(&serde_json::to_vec(v).unwrap());
    let response = draft(&args).unwrap();
    assert_eq!(response["mode"], "preview");
    assert_eq!(response["baseline"], p.baseline);
    let body = response["body"].as_str().unwrap();
    assert!(body.contains(&increments::definition(&p.id).unwrap().digest));
    assert!(body.contains(&p.production.as_ref().unwrap().protected_digest));
    assert!(body.contains("待授权") && body.contains("待接收"));
    assert!(!body.contains(OWNER));
    for key in [
        "id",
        "approval_event",
        "approved_by",
        "spec",
        "ticket",
        "digest",
        "current",
        "prd",
        "request_event",
    ] {
        assert!(response.get(key).is_none());
    }
    for (key, value) in [
        ("prd", "other"),
        ("request", "UI 其他"),
        ("approval_event", "$fake"),
    ] {
        let mut bad = args.clone();
        bad[key] = json!(value);
        assert!(draft(&bad).is_err());
    }
    args["project"]["production"]["proposal"] = json!("different");
    assert!(draft(&args).is_err());
}

// @spec: dispatch/capacity
#[test]
fn validate_request_and_wire_size_after_utf8_and_json_escaping() {
    use crate::bridge::agents::prompt;
    let r = in_progress();
    let mut d = json!({"project":r.project,"round":0,"spec":r.spec,"current":"正常"});
    assert!(prompt(&r, "核对", &d).is_ok());
    d["current"] = json!("字".repeat(16_000));
    assert!(prompt(&r, "核对", &d).is_err());
    d["current"] = json!("\\".repeat(15_000));
    assert!(
        prompt(&r, "核对", &d)
            .unwrap_err()
            .to_string()
            .contains("上限")
    );
    d["current"] = json!("ghp_forbidden");
    assert!(prompt(&r, "核对", &d).is_err());
}

// @spec: modules/contract
#[test]
fn five_plans_are_bound_to_approved_business_tests_and_dependencies() {
    let mut captured = BTreeSet::new();
    for n in 1..=5 {
        let (mut c, mut i) = scoped();
        let id = format!("DEMO-0{n}");
        let p = &mut c.projects[0];
        p.id.clone_from(&id);
        i.project.clone_from(&id);
        let pin = p.production.as_mut().unwrap();
        pin.proposal = pin.proposal.replace("DEMO-01", &id);
        pin.proposal_digest = sha256(pin.proposal.as_bytes());
        let mut r = Run::new(&c, i, 100).unwrap();
        assert!(r.module_plan.is_none());
        r.advance(
            &Action::Human(Human::Decide {
                approve: false,
                revision: 1,
                spec_digest: r.spec.digest.clone(),
            }),
            OWNER,
            "$denied",
            110,
        )
        .unwrap();
        assert!(r.module_plan.is_none());
        r.advance(
            &Action::Human(Human::Revise {
                body: "补充一个边界条件".into(),
            }),
            OWNER,
            "$revision",
            120,
        )
        .unwrap();
        assert!(r.module_plan.is_none());
        r.advance(&decision(&r), OWNER, "$approved", 130).unwrap();
        let plan = r.module_plan.as_ref().unwrap();
        assert_eq!(plan.revision, 2);
        assert_eq!(plan.spec_digest, r.spec.digest);
        assert_eq!(plan.task_id, r.id);
        assert_eq!(plan.items.len(), 5);
        let mut seen = BTreeSet::new();
        for m in &plan.items {
            assert!(m.requires.iter().all(|k| seen.contains(k)));
            assert!(seen.insert(m.key));
            assert!(!m.capability.is_empty() && !m.route.is_empty() && !m.scope.is_empty());
            assert_ne!(m.test, "");
        }
        assert_eq!(plan.items[2].requires.len(), 2);
        for m in &plan.items[..2] {
            assert!(r.spec.body.contains(&m.scope));
            assert!(captured.insert(m.test.clone()));
            assert!(increments::definition(&id).unwrap().text.contains(&m.scope));
        }
        assert_eq!(
            plan.items[0].route,
            r.order.as_ref().unwrap().agents.implementer
        );
        assert_eq!(
            plan.items[3].route,
            r.order.as_ref().unwrap().agents.reviewer
        );
        assert_ne!(plan.items[0].route, plan.items[3].route);
        for k in 0..5 {
            let mut bad = r.clone();
            let p = bad.module_plan.as_mut().unwrap();
            match k {
                0 => p.items[0].test.clear(),
                1 => p.items[3].route.clone_from(&plan.items[0].route),
                2 => p.revision -= 1,
                3 => p.items[2].requires.clear(),
                _ => bad.module_plan = None,
            }
            assert!(
                bad.advance(&Action::Start(Job::Execute), "supervisor", "start", 140)
                    .is_err()
            );
        }
    }
    assert_eq!(captured.len(), 10);
}

// @spec: modules/route
#[test]
fn one_ticket_per_role_and_shared_frozen_plan() {
    use crate::bridge::agents::prompt;
    let r = in_progress();
    let d = json!({"spec":r.spec,"project":r.project,"round":0});
    let event = prompt(&r, "实现", &d).unwrap();
    let it = &event["io.gitfab.assignment.v1"];
    assert_eq!(it["modules"], json!(["behavior", "limits"]));
    let (mut review, v) = candidate();
    let packet = json!({"spec":review.spec,"binding":{"sha":v.sha,"report_digest":v.report_digest,
        "spec_digest":v.spec_digest}});
    let second = prompt(&review, "复核", &packet).unwrap();
    let rt = &second["io.gitfab.assignment.v1"];
    assert_eq!(rt["modules"], json!(["review"]));
    assert_eq!(it["module_plan"], rt["module_plan"]);
    assert_eq!(it["module_plan"], digest(&r.module_plan).unwrap());
    assert_ne!(it["role"], rt["role"]);
    assert!(
        event["body"]
            .as_str()
            .unwrap()
            .contains("compare_complete_sha")
    );
    assert!(
        second["body"]
            .as_str()
            .unwrap()
            .contains("reject_malformed_sha")
    );
    review.round = 1;
    assert!(prompt(&review, "复核", &packet).is_err());
    review.round = 0;
    review.module_plan.as_mut().unwrap().items.swap(0, 1);
    assert!(prompt(&review, "复核", &packet).is_err());
    let mut bad = r.clone();
    bad.module_plan = None;
    assert!(prompt(&bad, "实现", &d).is_err());
    assert!(
        prompt(
            &r,
            "实现",
            &json!({"spec":r.spec,"project":r.project,"round":1})
        )
        .is_err()
    );
}

// @spec: modules/progress
#[test]
fn a_returned_round_must_not_inherit_a_pass_or_issue_a_second_order() {
    let mut r = in_progress();
    let states = |r: &Run| {
        r.module_cards()
            .iter()
            .map(|v| v["state"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        states(&r),
        ["in_progress", "in_progress", "todo", "todo", "todo"]
    );
    r.advance(
        &Action::Interrupted {
            reason: "网络中断".into(),
        },
        "supervisor",
        "stop",
        125,
    )
    .unwrap();
    assert_eq!(
        states(&r),
        ["blocked", "blocked", "blocked", "todo", "todo"]
    );
    r.advance(
        &Action::Human(Human::Fail {
            note: "已核实".into(),
        }),
        OWNER,
        "$end",
        126,
    )
    .unwrap();
    assert_eq!(states(&r), ["blocked"; 5]);
    let (mut r, mut v) = candidate();
    assert_eq!(states(&r), ["done", "done", "done", "in_review", "todo"]);
    let plan = r.module_plan.clone();
    v.verdict = Decision::Reject;
    r.advance(&Action::Reviewed(v), "agent/reviewer", "review-1", 150)
        .unwrap();
    assert_eq!(states(&r), ["todo"; 5]);
    assert_eq!(r.round, 1);
    assert_eq!(r.module_plan, plan);
    assert!(r.module_cards().iter().all(|v| v["round"] == 1));
    r.advance(&Action::Start(Job::Execute), "supervisor", "job-2", 160)
        .unwrap();
    assert_eq!(
        states(&r),
        ["in_progress", "in_progress", "todo", "todo", "todo"]
    );
    let mut failed = r.build.clone().unwrap();
    failed.tests_passed = false;
    failed.agent = Some(Box::new(call(&r, "implementer")));
    r.advance(&Action::Built(failed), "supervisor", "result-2", 170)
        .unwrap();
    assert_eq!(
        states(&r),
        ["blocked", "blocked", "blocked", "todo", "todo"]
    );
    let (mut r, v) = candidate();
    r.advance(&Action::Reviewed(v), "agent/reviewer", "approved", 150)
        .unwrap();
    assert_eq!(states(&r), ["done", "done", "done", "done", "blocked"]);
    for (phase, expected) in [
        (Stage::Releasing, "in_progress"),
        (Stage::Complete, "done"),
        (Stage::RolledBack, "blocked"),
        (Stage::Restoring, "in_progress"),
    ] {
        r.stage = phase;
        assert_eq!(states(&r)[4], expected);
    }
}

mod linux;
mod module_cases;
mod publication;
mod regression;
mod review_room;
mod space_sync;

// @spec: check-binding/history
#[test]
fn gitcode_checks_are_bound_to_review_and_publication() {
    let (mut r, review) = candidate_for("gitcode");
    let tests = tests(&r);
    let original = r.build.as_ref().unwrap().clone();
    let proof = json!({
        "schema":"gitfab.gitcode-check.v1", "repo":"team/demo", "number":1, "base":"main",
        "receipt_digest":checks::receipt_digest(&tests["project_ci"]).unwrap(),
        "pipeline_status":"passed","run":{
            "workflow_id":"flow-3","workflow_run_id":"run-8","run_number":8,
            "head_sha":original.sha,"head_branch":original.branch,
            "file_path":".gitcode/workflows/delivery.yml","status":"COMPLETED","event":"MR"
        }
    });
    let accept = |r: &mut Run, proof: Value| {
        let mut verdict = json!(review);
        verdict["gitcode_check"] = proof;
        let reviewed = Action::Reviewed(serde_json::from_value(verdict).unwrap());
        r.advance(&reviewed, "supervisor", "review", 150)
    };
    assert!(
        accept(&mut r.clone(), Value::Null).is_err(),
        "a PR summary alone reached approval"
    );
    for (pointer, bad) in [
        ("/number", json!(2)),
        ("/repo", json!("some/other")),
        ("/base", json!("other")),
        ("/pipeline_status", json!("failed")),
        ("/run/file_path", json!(".gitcode/workflows/other.yml")),
        ("/run/event", json!("Manual")),
        ("/run/status", json!("RUNNING")),
        ("/run/head_sha", json!("9".repeat(40))),
        ("/run/head_branch", json!("gitfab/other")),
        ("/run/workflow_run_id", json!("")),
        ("/receipt_digest", json!("bad")),
    ] {
        let mut bad_proof = proof.clone();
        *bad_proof.pointer_mut(pointer).unwrap() = bad;
        assert!(
            accept(&mut r.clone(), bad_proof).is_err(),
            "approved {pointer}"
        );
    }
    accept(&mut r, proof.clone()).unwrap();
    let pr = json!({"number":1,"headSha":original.sha,"url":original.pr});
    let link = json!({
        "number":1,"headSha":original.sha,"head":original.branch,"base":"main","merged":true,
        "sourceRepo":"team/demo","targetRepo":"team/demo","mergeSha":"4".repeat(40),
        "targetSha":"4".repeat(40),"tree":tests["project_ci"]["tree"],
        "source_digest":tests["project_ci"]["source_digest"],"project":r.project.id,
        "baseline":r.project.baseline,"spec_digest":r.spec.digest,"report_digest":original.report_digest,
        "checks":"success","review":"none","gitcode_check":proof
    });
    r.check_integration(&pr, &link, &tests).unwrap();
    let mut rerun = link.clone();
    rerun["gitcode_check"]["run"]["run_number"] = json!(9);
    rerun["gitcode_check"]["run"]["workflow_run_id"] = json!("run-9");
    r.check_integration(&pr, &rerun, &tests).unwrap();
    let mut wrong = link.clone();
    wrong["github_check"] = json!({});
    assert!(r.check_integration(&pr, &wrong, &tests).is_err());
    for (pointer, bad) in [
        ("", Value::Null),
        ("/receipt_digest", json!(sha256(b"other"))),
        ("/run/workflow_id", json!("other-workflow")),
        ("/run/workflow_run_id", json!("run-9")),
        ("/run/run_number", json!(7)),
        ("/run/head_sha", json!("a".repeat(40))),
        ("/pipeline_status", json!("pending")),
        ("/run/status", json!("FAILED")),
    ] {
        let mut wrong = link.clone();
        *wrong["gitcode_check"].pointer_mut(pointer).unwrap() = bad;
        assert!(
            r.check_integration(&pr, &wrong, &tests).is_err(),
            "released {pointer}"
        );
    }
}

// @spec: coordination/conflict
#[test]
fn divergent_history_requires_fresh_evidence_and_independent_review() {
    python("Integration");
    let (mut r, mut review) = candidate();
    let stale = review.clone();
    let mut record = json!(review);
    record["integration"] = json!({
        "common":r.project.baseline, "head":review.sha, "target":"3".repeat(40),
        "spec_digest":r.spec.digest, "incoming":[], "conflicts":["src/main.rs"]
    });
    let rejected = |row: Value| {
        let mut run = r.clone();
        let value: Review = serde_json::from_value(row).unwrap();
        assert!(
            run.advance(&Action::Reviewed(value), "supervisor", "bad", 151)
                .is_err()
        );
    };
    rejected(record.clone());
    record["agent"] = Value::Null;
    record["verdict"] = json!("reject");
    for (field, value) in [
        ("target", json!(review.sha)),
        ("spec_digest", json!(sha256(b"stale"))),
        ("head", json!(r.project.baseline)),
        ("conflicts", json!(["Cargo.toml"])),
        ("incoming", json!(["src/main.rs"])),
    ] {
        let mut bad = record.clone();
        bad["integration"][field] = value;
        rejected(bad);
    }
    review = serde_json::from_value(record).unwrap();
    r.advance(&Action::Reviewed(review), "supervisor", "conflict", 152)
        .unwrap();
    assert_eq!(r.stage, Stage::Queued);
    assert_eq!(r.round, 1);
    r.advance(&Action::Start(Job::Execute), "supervisor", "retry", 153)
        .unwrap();
    let mut build = r.build.clone().unwrap();
    build.agent = Some(Box::new(call(&r, "implementer")));
    assert!(
        r.clone()
            .advance(&Action::Built(build.clone()), "supervisor", "stale", 154)
            .is_err()
    );
    build.sha = "4".repeat(40);
    build.report_digest = sha256(b"retested");
    r.advance(&Action::Built(build), "supervisor", "built", 154)
        .unwrap();
    r.advance(&Action::Start(Job::Review), "supervisor", "again", 155)
        .unwrap();
    assert!(
        r.advance(
            &Action::Reviewed(stale),
            "agent/reviewer",
            "old-review",
            156
        )
        .is_err()
    );
}
