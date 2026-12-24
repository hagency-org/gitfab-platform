//! Public service boundary tests. No network, Docker, remote repository, or user credentials needed.
use gitfab_events::sign::Key;
use gitfab_platform::{
    Config, Hagency, Mode, Project, bridge, domain::*, now_ms, store::Store, worker,
};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    sync::{Arc, Barrier},
    thread,
};
use tempfile::TempDir;

const OWNER: &str = "@owner:localhost";
const ROOM: &str = "!lab:localhost";
const BOT: &str = "@gitfab:localhost";

fn config() -> Config {
    Config {
        mode: Mode::Rehearsal,
        owner: OWNER.into(),
        projects: vec![Project {
            id: "DEMO-01".into(),
            title: "服务".into(),
            repo: "lab/demo".into(),
            backend: "gitcode".into(),
            branch: "main".into(),
            baseline: "1".repeat(40),
            prd_digest: hash("a"),
            tests_digest: hash("b"),
            production: None,
            port: 18101,
        }],
        hagency: Some(Hagency {
            base: "http://127.0.0.1:8098".into(),
            space: None,
            review_room: None,
            room: ROOM.into(),
            project: "prj_demo".into(),
            coordinator: BOT.into(),
            token_file: "coordinator.token".into(),
            reader_token_file: "owner.token".into(),
            agents: None,
            ui_only: false,
        }),
        bind_port: 17866,
        public_url: "http://127.0.0.1:17866".into(),
        registry: None,
        platform: None,
        implementer: None,
        reviewer: None,
        timeout_secs: 5,
    }
}
fn input() -> Intake {
    Intake {
        matrix: false,
        room: "workbench".into(),
        project: "DEMO-01".into(),
        request: "实现健康检查".into(),
        sender: OWNER.into(),
        root: "web-1".into(),
    }
}
fn hash(char: &str) -> String {
    format!("sha256:{}", char.repeat(64))
}
fn lab() -> (TempDir, Store) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("keys");
    fs::create_dir(&dir).unwrap();
    fs::write(
        tmp.path().join("config.json"),
        serde_json::to_string(&config()).unwrap(),
    )
    .unwrap();
    for id in ["workshop", "runner"] {
        let key = Key::generate(id).unwrap();
        let f = dir.join(format!("{id}.key"));
        fs::write(&f, key.seed_base64()).unwrap();
        fs::set_permissions(f, fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(dir.join(format!("{id}.pub")), key.public_base64()).unwrap();
    }
    let store = Store::open(tmp.path()).unwrap();
    (tmp, store)
}
fn approval(run: &Run, approve: bool) -> Action {
    Action::Human(Human::Decide {
        approve,
        revision: run.spec.revision,
        spec_digest: run.spec.digest.clone(),
    })
}
fn apply(store: &Store, run: &Run, act: Action) -> Run {
    let actor = if matches!(act, Action::Human(_)) {
        OWNER
    } else {
        "supervisor"
    };
    store
        .apply(
            &run.id,
            run.version,
            actor,
            &format!("r-{}-{}", run.id, run.version),
            act,
        )
        .unwrap()
}
fn build(round: u8) -> Build {
    Build {
        agent: None,
        sha: (round + 2).to_string().repeat(40),
        report_digest: hash("c"),
        tests_passed: true,
        branch: "gitfab/test".into(),
        pr: "https://example.org/pr".into(),
        checks: "none".into(),
        platform_review: "none".into(),
        commit_url: "https://example.org/commit".into(),
        report: "https://example.org/test".into(),
    }
}
fn reviewed(run: &Run, verdict: Decision) -> Review {
    let b = run.build.as_ref().unwrap();
    Review {
        integration: None,
        gitcode_check: None,
        agent: None,
        checks: None,
        platform_review: None,
        verdict,
        sha: b.sha.clone(),
        report_digest: b.report_digest.clone(),
        spec_digest: run.spec.digest.clone(),
        reason: "reviewed change".into(),
    }
}
fn queued(store: &Store) -> Run {
    let r = store.submit(input()).unwrap();
    apply(store, &r, approval(&r, true))
}
fn reviewing(store: &Store, b: Build) -> Run {
    let r = apply(store, &queued(store), Action::Start(Job::Execute));
    let r = apply(store, &r, Action::Built(b));
    apply(store, &r, Action::Start(Job::Review))
}

#[test]
fn owner_revision_and_deadline_are_binding() {
    let now = now_ms();
    let mut run = Run::new(&config(), input(), now).unwrap();
    let old = approval(&run, true);
    assert!(
        run.advance(&Action::Start(Job::Execute), "supervisor", "run", now)
            .is_err()
    );
    assert!(
        run.advance(&old, "@other:localhost", "wrong-user", now)
            .is_err()
    );
    assert!(
        run.advance(&old, OWNER, "late", run.spec.expires_ms)
            .is_err()
    );
    run.advance(&approval(&run, false), OWNER, "denied", now)
        .unwrap();
    assert_eq!(run.stage, Stage::NeedsRevision);
    assert!(run.advance(&old, OWNER, "old", now).is_err());
    run.advance(
        &Action::Human(Human::Revise {
            body: "Add /version".into(),
        }),
        OWNER,
        "edit",
        now,
    )
    .unwrap();
    assert_eq!(run.spec.revision, 2);
    assert!(run.advance(&old, OWNER, "rev1", now).is_err());
    run.advance(&approval(&run, true), OWNER, "approved-v2", now)
        .unwrap();
    assert_eq!(run.stage, Stage::Queued);
    assert_eq!(run.spec.approval_event.as_deref(), Some("approved-v2"));
    assert_ne!(run.modules, [] as [std::string::String; 0]);
}

#[test]
fn concurrent_duplicates_and_conflicting_retries() {
    let (_tmp, store) = lab();
    let threads = 8;
    let barrier = Arc::new(Barrier::new(threads));
    let results = (0..threads)
        .map(|_| {
            let store = store.clone();
            let b = barrier.clone();
            thread::spawn(move || {
                b.wait();
                store.submit(input()).unwrap().id
            })
        })
        .collect::<Vec<_>>();
    let ids = results
        .into_iter()
        .map(|t| t.join().unwrap())
        .collect::<Vec<_>>();
    assert!(ids.iter().all(|id| id == &ids[0]));
    let original = store.run(&ids[0]).unwrap();
    assert_eq!(store.runs().unwrap().len(), 1);
    assert!(
        store
            .submit(Intake {
                request: "different".into(),
                ..input()
            })
            .is_err()
    );
    for _ in 0..2 {
        let r = store
            .apply(&original.id, 1, OWNER, "same-op", approval(&original, true))
            .unwrap();
        assert_eq!(r.version, 2);
    }
    assert!(
        store
            .apply(
                &original.id,
                1,
                OWNER,
                "same-op",
                approval(&original, false)
            )
            .is_err()
    );
    assert!(
        store
            .apply(&original.id, 1, OWNER, "stale", approval(&original, true))
            .is_err()
    );
    assert_eq!(store.snapshot(&original.id).unwrap().events.len(), 2);
}

#[test]
fn reviewer_allows_two_reworks_then_stops() {
    let (_tmp, store) = lab();
    let mut r = queued(&store);
    for round in 0..=2 {
        assert_eq!(r.round, round);
        assert_eq!(r.stage, Stage::Queued);
        r = apply(&store, &r, Action::Start(Job::Execute));
        r = apply(&store, &r, Action::Built(build(round)));
        r = apply(&store, &r, Action::Start(Job::Review));
        r = apply(&store, &r, Action::Reviewed(reviewed(&r, Decision::Reject)));
    }
    assert_eq!(r.stage, Stage::Manual);
    assert_eq!(r.retry, None);
    assert!(
        store
            .apply(
                &r.id,
                r.version,
                OWNER,
                "recover",
                Action::Human(Human::Recover {
                    note: "try again".into()
                })
            )
            .is_err()
    );
    assert!(worker::work_one(&store).unwrap().is_none());
    r = apply(
        &store,
        &r,
        Action::Human(Human::Fail {
            note: "human intervention".into(),
        }),
    );
    assert_eq!(r.stage, Stage::Failed);
    assert_eq!(store.verify(&r.id).unwrap().0["token_total"], 23);
}

#[test]
fn bad_review_or_failing_checks_cannot_publish() {
    let mut cases = vec![];
    for flag in [
        "pending",
        "failure",
        "rework",
        "failed_tests",
        "wrong_commit",
        "wrong_spec",
        "wrong_report",
    ] {
        let mut b = build(0);
        match flag {
            "pending" | "failure" => b.checks = flag.into(),
            "rework" => b.platform_review = "changes_requested".into(),
            "failed_tests" => b.tests_passed = false,
            _ => {}
        }
        cases.push((b, flag));
    }
    for (b, flag) in cases {
        let (_tmp, store) = lab();
        let r = reviewing(&store, b);
        let mut v = reviewed(&r, Decision::Approve);
        match flag {
            "wrong_commit" => v.sha = "9".repeat(40),
            "wrong_spec" => v.spec_digest = hash("4"),
            "wrong_report" => v.report_digest = hash("5"),
            _ => {}
        }
        assert!(
            store
                .apply(
                    &r.id,
                    r.version,
                    "agent/review",
                    "bad-review",
                    Action::Reviewed(v)
                )
                .is_err(),
            "{flag}"
        );
        assert_eq!(store.run(&r.id).unwrap().stage, Stage::Reviewing);
    }
}

#[test]
fn restart_requires_explicit_recovery_and_preserves_operation() {
    let (tmp, store) = lab();
    let r = reviewing(&store, build(0));
    let r = apply(
        &store,
        &r,
        Action::Reviewed(reviewed(&r, Decision::Approve)),
    );
    let r = apply(&store, &r, Action::Start(Job::Release));
    drop(store);
    let store = Store::open(tmp.path()).unwrap();
    worker::reconcile(&store).unwrap();
    let pending = store.run(&r.id).unwrap();
    assert_eq!(pending.stage, Stage::Manual);
    assert_eq!(pending.retry, Some(Job::Release));
    worker::reconcile(&store).unwrap();
    assert_eq!(store.run(&r.id).unwrap().version, pending.version);
    assert!(worker::work_one(&store).unwrap().is_none());
    let resumed = apply(
        &store,
        &pending,
        Action::Human(Human::Recover {
            note: "no published tag".into(),
        }),
    );
    assert_eq!(resumed.stage, Stage::ReleaseReady);
    assert_eq!(resumed.build.unwrap().sha, build(0).sha);
}

fn request() -> Value {
    json!({"type":"m.room.message","sender":OWNER,"event_id":"$root","content":{
        "msgtype":"m.text","m.mentions":{"user_ids":[BOT]},"body":"@gitfab:localhost DEMO-01 请执行验收"
    }})
}

fn answer(r: &Run, source: &str) -> Value {
    json!({"type":"m.room.message","sender":OWNER,"event_id":"$approve","content":{
        "msgtype":"m.text","body":"[Approval: approve]","org.octos.target_user_id":BOT,
        "m.relates_to":{"m.in_reply_to":{"event_id":source}},
        "org.octos.approval_response":{"decision":"approve","source_event_id":source,
            "request_id":r.request_id(),"tool_args_digest":r.spec.digest}
    }})
}

#[test]
fn only_designated_original_room_mention_is_a_request() {
    let (_tmp, store) = lab();
    assert!(!bridge::process(&store, "!other:localhost", &request()).unwrap());
    let mut invalid = vec![];
    let mut other_room = request();
    other_room["room_id"] = json!("!other:localhost");
    invalid.push(other_room);
    let mut replaced = request();
    replaced["unsigned"] = json!({"m.relations":{"m.replace":{"event_id":"$edit"}}});
    invalid.push(replaced);
    for sender in [BOT, "@visitor:localhost"] {
        let mut e = request();
        e["sender"] = json!(sender);
        invalid.push(e);
    }
    for mentions in [
        json!([BOT, "@second:localhost"]),
        json!(["@other:localhost"]),
    ] {
        let mut e = request();
        e["content"]["m.mentions"]["user_ids"] = mentions;
        invalid.push(e);
    }
    for relation in [
        json!({"rel_type":"m.replace"}),
        json!({"m.in_reply_to":{"event_id":"$old"}}),
    ] {
        let mut e = request();
        e["content"]["m.relates_to"] = relation;
        invalid.push(e);
    }
    for text in [
        "hello",
        "@gitfab 未配置",
        "@gitfab DEMO-01",
        "@gitfab DEMO-01 ghp_abcdefgh",
    ] {
        let mut e = request();
        e["content"]["body"] = json!(text);
        invalid.push(e);
    }
    for e in invalid {
        assert!(!bridge::process(&store, ROOM, &e).unwrap());
    }
    assert!(store.runs().unwrap().is_empty());
    for _ in 0..3 {
        assert!(bridge::process(&store, ROOM, &request()).unwrap());
    }
    // Some clients supply an empty m.mentions list when an exact MXID is typed as text.
    let mut literal = request();
    literal["content"]["m.mentions"]["user_ids"] = json!([]);
    assert!(bridge::process(&store, ROOM, &literal).unwrap());
    literal["content"]["body"] = json!("someone DEMO-01 提交");
    assert!(!bridge::process(&store, ROOM, &literal).unwrap());
    assert_eq!(store.runs().unwrap().len(), 1);
    let p = store.next_delivery().unwrap().unwrap();
    assert_eq!(p.run.version, 1);
    let card = bridge::card(&p.run, "tsk_demo", "example").unwrap();
    assert_eq!(card["m.relates_to"]["event_id"], "$root");
    assert_eq!(
        card["org.octos.approval_request"]["authorized_approvers"],
        json!([OWNER])
    );
    assert_eq!(
        card["org.octos.approval_request"]["tool_args_digest"],
        p.run.spec.digest
    );
    assert_eq!(card["m.mentions"]["user_ids"], json!([]));
}

#[test]
fn approval_and_outbox_require_independent_readback() {
    let (_tmp, store) = lab();
    bridge::process(&store, ROOM, &request()).unwrap();
    let p = store.next_delivery().unwrap().unwrap();
    let r = &p.run;
    let reply = answer(r, "$card");
    assert!(!bridge::process(&store, ROOM, &reply).unwrap());
    store.bind_board(&r.id, "tsk_original").unwrap();
    assert!(store.bind_board(&r.id, "tsk_duplicate").is_err());
    store.delivered(p.seq, "$card", "cmt_1").unwrap();
    for key in [
        "tool_args_digest",
        "source_event_id",
        "request_id",
        "decision",
    ] {
        let mut invalid = reply.clone();
        invalid["content"]["org.octos.approval_response"][key] = json!("other");
        assert!(!bridge::process(&store, ROOM, &invalid).unwrap());
    }
    let mut invalid = reply.clone();
    invalid["sender"] = json!("@intruder:localhost");
    assert!(!bridge::process(&store, ROOM, &invalid).unwrap());
    assert!(bridge::process(&store, ROOM, &reply).unwrap());
    assert!(!bridge::process(&store, ROOM, &reply).unwrap());
    let r = store.run(&r.id).unwrap();
    assert_eq!(r.stage, Stage::Queued);
    assert!(store.pending(&r.id).unwrap());
    assert!(
        store
            .apply(
                &r.id,
                r.version,
                "supervisor",
                "too-soon",
                Action::Start(Job::Execute)
            )
            .is_err()
    );
    let p = store.next_delivery().unwrap().unwrap();
    assert_eq!(p.board_id.as_deref(), Some("tsk_original"));
    store.delivery_error(&p, "test error").unwrap();
    assert_eq!(
        store.snapshot(&r.id).unwrap().last_error.as_deref(),
        Some("test error")
    );
    assert!(store.next_delivery().unwrap().is_none());
    store
        .conn()
        .unwrap()
        .execute("UPDATE delivery SET due=0", [])
        .unwrap();
    let retry = store.next_delivery().unwrap().unwrap();
    assert_eq!(retry.seq, p.seq);
    assert_eq!(retry.attempts, 1);
    store.delivered(retry.seq, "$sent", "cmt_2").unwrap();
    assert!(!store.pending(&r.id).unwrap());
    assert_eq!(
        apply(&store, &r, Action::Start(Job::Execute)).stage,
        Stage::Executing
    );
}

#[test]
fn git_and_sql_are_immutable_and_searchable() {
    let (_tmp, store) = lab();
    let r = queued(&store);
    store.remember_new().unwrap();
    let rows = store
        .search(&r.id, Some("plan"), Some(&r.spec.digest), Some(OWNER))
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["event"]["action"], "spec_approved");
    assert_eq!(store.view_at(&r.id, 1).unwrap().stage, Stage::AwaitingSpec);
    let conn = store.conn().unwrap();
    assert!(conn.execute("DELETE FROM history", []).is_err());
    assert!(conn.execute("UPDATE history SET payload='{}'", []).is_err());
    drop(conn);
    let f = store.home.join("memory").join(&r.id).join("events.jsonl");
    let original = fs::read_to_string(&f).unwrap();
    for bad in [
        original[..100].to_string(),
        original.replace("\"token_delta\":1", "\"token_delta\":2"),
    ] {
        fs::write(&f, bad).unwrap();
        assert!(store.search(&r.id, None, None, None).is_err());
        assert!(store.sync_git(&r.id).is_err());
    }
    fs::write(f, original).unwrap();
    assert!(store.sync_git(&r.id).is_ok());
    store
        .conn()
        .unwrap()
        .execute(
            "UPDATE runs SET snapshot=replace(snapshot,'实现健康检查','已篡改')",
            [],
        )
        .unwrap();
    assert!(store.verify(&r.id).is_err());
    assert!(worker::reconcile(&store).is_err());
}

#[test]
fn live_mode_cannot_be_a_local_fixture_or_reuse_one_adapter() {
    let (tmp, _store) = lab();
    let mut cfg = config();
    cfg.mode = Mode::Live;
    assert!(Run::new(&cfg, input(), now_ms()).is_err());
    assert!(cfg.validate().is_err());
    cfg.reviewer = Some(tmp.path().join("config.json"));
    cfg.implementer = cfg.reviewer.clone();
    cfg.registry = Some("127.0.0.1:5100/project".into());
    assert!(cfg.validate().is_err());
    for url in [
        "http://example.org",
        "https://x:password@example.org",
        "https://example.org/private",
        "file://localhost/",
        "http://localhost:8010/?key=test",
    ] {
        assert!(gitfab_platform::validate_url(url).is_err());
    }
}

fn rolled_back() -> (TempDir, Store, Run) {
    let (temp_dir, store) = lab();
    let r = reviewing(&store, build(0));
    let r = apply(
        &store,
        &r,
        Action::Reviewed(reviewed(&r, Decision::Approve)),
    );
    let mut r = apply(&store, &r, Action::Start(Job::Release));
    let mut release = Release {
        files: std::collections::BTreeMap::default(),
        tag: "v1.0.0".into(),
        sha: "0".repeat(40),
        archive_digest: hash("d"),
        url: "https://example.org/release".into(),
    };
    assert!(
        r.advance(
            &Action::Released(release.clone()),
            "publisher",
            "release",
            now_ms()
        )
        .is_err()
    );
    release.sha = build(0).sha;
    let r = apply(&store, &r, Action::Released(release));
    let r = apply(&store, &r, Action::Start(Job::Deploy));
    let mut d = Deployment {
        tag: "v1.0.0".into(),
        sha: build(0).sha,
        image: hash("1"),
        image_ref: format!("registry/demo@{}", hash("2")),
        sbom_digest: hash("3"),
        receipt_id: "demo".into(),
        healthy: false,
        previous: Some("v0.1.0".into()),
    };
    assert!(
        store
            .apply(
                &r.id,
                r.version,
                "runner",
                "fail",
                Action::Deployed(d.clone())
            )
            .is_err()
    );
    d.healthy = true;
    let r = apply(&store, &r, Action::Deployed(d.clone()));
    let r = apply(&store, &r, Action::Reported);
    let r = apply(&store, &r, Action::Human(Human::Rollback));
    let r = apply(&store, &r, Action::Start(Job::Rollback));
    assert!(
        store
            .apply(
                &r.id,
                r.version,
                "runner",
                "wrong",
                Action::Reverted(d.clone())
            )
            .is_err()
    );
    d.tag = "v0.1.0".into();
    d.sha = "3".repeat(40);
    d.receipt_id = "back".into();
    d.previous = Some("v1.0.0".into());
    d.image = hash("7");
    let r = apply(&store, &r, Action::Reverted(d));
    (temp_dir, store, r)
}

#[test]
fn stale_release_and_unhealthy_rollback_cannot_complete() {
    let (_tmp, store, r) = rolled_back();
    assert_eq!(r.stage, Stage::RolledBack);
    assert_eq!(store.verify(&r.id).unwrap().0["token_total"], 12);
}

// @spec: restore/decision
#[test]
fn restore_requires_current_owner_and_approved_artifacts() {
    let (_tmp, store, mut r) = rolled_back();
    for (actor, op) in [("@coworker:t", Human::Restore), (OWNER, Human::Rollback)] {
        assert!(
            r.advance(&Action::Human(op), actor, "denied", now_ms())
                .is_err()
        );
    }
    let v = r.version;
    let r = apply(&store, &r, Action::Human(Human::Restore));
    assert_eq!(r.stage, Stage::RestoreReady);
    assert!(
        store
            .apply(
                &r.id,
                v,
                OWNER,
                "replay-restore",
                Action::Human(Human::Restore)
            )
            .is_err()
    );
    let r = apply(&store, &r, Action::Start(Job::Restore));
    let halted = apply(
        &store,
        &r,
        Action::Interrupted {
            reason: "worker unavailable".into(),
        },
    );
    let r = apply(
        &store,
        &halted,
        Action::Human(Human::Recover {
            note: "verified prior receipt".into(),
        }),
    );
    let mut r = apply(&store, &r, Action::Start(Job::Restore));
    let d = r.deployment.clone().unwrap();
    let valid = Deployment {
        receipt_id: "new".into(),
        ..d.clone()
    };
    for wrong in [
        d,
        Deployment {
            healthy: false,
            ..valid.clone()
        },
        Deployment {
            previous: None,
            ..valid.clone()
        },
        Deployment {
            receipt_id: "back".into(),
            ..valid.clone()
        },
        Deployment {
            image: hash("5"),
            ..valid.clone()
        },
        Deployment {
            image_ref: "other".into(),
            ..valid.clone()
        },
        Deployment {
            tag: "v2.0.0".into(),
            ..valid.clone()
        },
        Deployment {
            sbom_digest: hash("4"),
            ..valid.clone()
        },
        Deployment {
            sha: "4".repeat(40),
            ..valid.clone()
        },
    ] {
        assert!(
            r.advance(&Action::Restored(wrong), "runner", "bad", now_ms())
                .is_err()
        );
    }
    let r = apply(&store, &r, Action::Restored(valid));
    let mut r = apply(&store, &r, Action::Reported);
    assert!(
        r.advance(&Action::Human(Human::Restore), OWNER, "skip", now_ms())
            .is_err()
    );
    assert!(
        r.advance(&Action::Human(Human::Rollback), OWNER, "repeat", now_ms())
            .is_err()
    );
    assert_eq!(r.stage, Stage::Complete);
    store.verify(&r.id).unwrap();
}

// @spec: restore/display
#[test]
fn restoration_is_reported_in_the_original_thread() {
    let (_tmp, store, r) = rolled_back();
    assert_eq!(r.current_deployment().unwrap().tag, "v0.1.0");
    let r = apply(&store, &r, Action::Human(Human::Restore));
    let r = apply(&store, &r, Action::Start(Job::Restore));
    assert_eq!(r.current_deployment().unwrap().tag, "v0.1.0");
    let d = Deployment {
        receipt_id: "new".into(),
        ..r.deployment.clone().unwrap()
    };
    let r = apply(&store, &r, Action::Restored(d));
    assert_eq!(r.stage, Stage::Reporting);
    assert_eq!(r.current_deployment().unwrap().receipt_id, "new");
    let r = apply(&store, &r, Action::Reported);
    let message = bridge::card(&r, "tsk_1", "ok").unwrap();
    assert_eq!(message["io.gitfab.task.v1"]["active_receipt"], "new");
    assert_eq!(message["m.relates_to"]["event_id"], r.input.root);
    assert_eq!(r.rollback.unwrap().receipt_id, "back");
    assert_eq!(r.deployment.unwrap().receipt_id, "demo");
}

#[test]
fn worksheet_is_separate_versioned_and_idempotent() {
    use gitfab_platform::checklist::{Annotation, save, snapshot};
    let (_tmp, store) = lab();
    let empty = snapshot(&store).unwrap();
    assert_eq!(empty["items"].as_array().unwrap().len(), 60);
    assert_eq!(empty["fields"].as_array().unwrap().len(), 10);
    assert!(empty["edits"].as_object().unwrap().is_empty());
    let mut op = Annotation {
        item: "DEMO-01-2".into(),
        version: 0,
        result: "待核验".into(),
        note: "需要现场核对".into(),
        key: uuid::Uuid::new_v4().to_string(),
    };
    assert_eq!(save(&store, &op).unwrap()["version"], 1);
    assert_eq!(save(&store, &op).unwrap()["replayed"], true);
    op.result = "受阻".into();
    assert!(save(&store, &op).is_err());
    op.key = uuid::Uuid::new_v4().to_string();
    assert!(save(&store, &op).is_err());
    op.version = 1;
    assert_eq!(save(&store, &op).unwrap()["version"], 2);
    assert!(
        store
            .conn()
            .unwrap()
            .execute("DELETE FROM checklist_log", [])
            .is_err()
    );
    let current = snapshot(&store).unwrap();
    assert_eq!(current["edits"]["DEMO-01-2"][0]["result"], "受阻");
    assert_eq!(current["edits"]["DEMO-01-2"][1]["result"], "待核验");
    op.item = "DEMO-06-2".into();
    assert!(save(&store, &op).is_err());
    op.item = "DEMO-03-7".into();
    op.result = "unrecognized".into();
    assert!(save(&store, &op).is_err());
    op.item = "info-0".into();
    op.result.clear();
    op.key = uuid::Uuid::new_v4().to_string();
    op.version = 0;
    op.note = "Bearer experimental".into();
    assert!(save(&store, &op).is_err());
    op.note = "本地验收批次".into();
    assert!(save(&store, &op).is_ok());
    assert!(store.runs().unwrap().is_empty());
}

#[test]
fn supervisor_and_dashboard_share_one_wal_connection() {
    let (_tmp, store) = lab();
    let r = queued(&store);
    let group = Arc::new(Barrier::new(9));
    let workers = (0..8)
        .map(|i| {
            let id = r.id.clone();
            let gate = group.clone();
            let store = store.clone();
            thread::spawn(move || {
                gate.wait();
                for _ in 0..60 {
                    if i == 0 {
                        store.remember_new().unwrap();
                        assert!(!store.pending(&id).unwrap());
                    } else {
                        assert_eq!(store.runs().unwrap().len(), 1);
                        assert_eq!(store.snapshot(&id).unwrap().events.len(), 2);
                    }
                }
            })
        })
        .collect::<Vec<_>>();
    group.wait();
    for worker in workers {
        worker.join().unwrap();
    }
    let (_, events, context) = store.verify(&r.id).unwrap();
    assert!(store.git_matches(&r.id, &events, &context).unwrap());
}

// @spec: monitoring/replay
#[test]
fn replay_uses_only_the_verified_selected_version() {
    let (_tmp, store) = lab();
    let first = store.submit(input()).unwrap();
    let second = apply(&store, &first, approval(&first, true));
    let third = apply(&store, &second, Action::Start(Job::Execute));
    let mut selected = store.snapshot(&third.id).unwrap();
    let latest = store.monitoring(&selected).unwrap();
    assert_eq!(latest["tokens"], third.tokens);
    assert_eq!(latest["verified"], true);
    assert!(latest["timing"]["releaseMs"].is_null());
    selected.run = store.view_at(&third.id, first.version).unwrap();
    assert!(store.monitoring(&selected).is_err());
    selected.events.truncate(first.version as usize);
    let replay = store.monitoring(&selected).unwrap();
    assert_eq!(replay["tokens"], first.tokens);
    assert_ne!(replay["ledger"], latest["ledger"]);
    assert!(replay["timing"]["confirmedMs"].is_null());
    assert_eq!(replay["timing"]["elapsedMs"], 0);
    selected.events[0]["delta"] = serde_json::json!(55);
    assert!(store.monitoring(&selected).is_err());
}

// @spec: coordination/journal
#[test]
fn independent_connections_can_project_distinct_runs_at_once() {
    let (tmp, store) = lab();
    let mut runs = Vec::new();
    for i in 0..6 {
        let mut request = input();
        request.root = format!("request-{i}");
        runs.push(store.submit(request).unwrap());
    }
    let gate = Arc::new(Barrier::new(runs.len()));
    let writers: Vec<_> = runs
        .iter()
        .map(|r| {
            let side = Store::open(tmp.path()).unwrap();
            let gate = gate.clone();
            let id = r.id.clone();
            thread::spawn(move || {
                gate.wait();
                side.sync_git(&id).unwrap();
                side.sync_git(&id).unwrap();
            })
        })
        .collect();
    for w in writers {
        w.join().unwrap();
    }
    store.remember_new().unwrap();
    for r in &runs {
        let (_, events, context) = store.verify(&r.id).unwrap();
        assert!(store.git_matches(&r.id, &events, &context).unwrap());
    }
    let count = std::process::Command::new("git")
        .args(["rev-list", "--count", "HEAD"])
        .current_dir(tmp.path().join("memory"))
        .output()
        .unwrap();
    assert_eq!(String::from_utf8(count.stdout).unwrap().trim(), "6");
    let path = tmp
        .path()
        .join("memory")
        .join(&runs[0].id)
        .join("events.jsonl");
    fs::write(&path, "").unwrap();
    assert!(store.sync_git(&runs[0].id).is_err());
}

fn decisions_after_rework() -> (TempDir, Store, Run, Run) {
    let (temp, store) = lab();
    let reviewing = reviewing(&store, build(0));
    let rework = apply(
        &store,
        &reviewing,
        Action::Reviewed(reviewed(&reviewing, Decision::Reject)),
    );
    let started = apply(&store, &rework, Action::Start(Job::Execute));
    let r = apply(&store, &started, Action::Built(build(1)));
    store.sync_git(&r.id).unwrap();
    (temp, store, rework, r)
}

// @spec: coordination/memory
#[test]
fn replay_private_decisions_with_a_pinned_scope_and_commit() {
    use gitfab_platform::store::decisions::{Filter, Pin, replay};
    let (temp, store, rework, r) = decisions_after_rework();
    let file = temp
        .path()
        .join("memory")
        .join(&r.id)
        .join("decisions.jsonl");
    let text = fs::read_to_string(&file).unwrap();
    let key = fs::read_to_string(temp.path().join("keys/workshop.pub")).unwrap();
    let filter = Filter {
        commit: Some(build(1).sha),
        module: Some("execute".into()),
        contributor: Some("supervisor".into()),
        spec: Some(r.spec.digest.clone()),
        through: None,
    };
    let local = store.decisions(&r.id, &filter).unwrap();
    let pin: Pin = serde_json::from_value(local["pin"].clone()).unwrap();
    assert_eq!(pin.task, r.id);
    assert_eq!(pin.project, r.project.id);
    let rows = local["records"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["why"]["request"], r.input.request);
    assert_eq!(
        rows[0]["why"]["approval"]["event"],
        r.spec.approval_event.unwrap()
    );
    assert_eq!(rows[0]["why"]["feedback"]["reason"], "reviewed change");
    assert_eq!(rows[0]["why"]["feedback"]["commit"], build(0).sha);
    assert_eq!(rows[0]["tool"]["report_digest"], build(1).report_digest);
    let isolated = tempfile::tempdir().unwrap();
    let copy = isolated.path().join("decisions.jsonl");
    fs::copy(&file, &copy).unwrap();
    assert_eq!(replay(&copy, &key, &pin, &filter).unwrap(), local);
    let earlier = Filter {
        through: Some(rework.version),
        ..filter.clone()
    };
    assert_eq!(
        replay(&copy, &key, &pin, &earlier).unwrap()["records"],
        json!([])
    );
    let future = Filter {
        through: Some(r.version + 1),
        ..filter.clone()
    };
    assert!(replay(&copy, &key, &pin, &future).is_err());
    assert!(
        replay(
            &copy,
            &key,
            &Pin {
                scope: hash("4"),
                ..pin.clone()
            },
            &filter
        )
        .is_err()
    );
    assert!(
        replay(
            &copy,
            &key,
            &Pin {
                project: "DEMO-05".into(),
                ..pin.clone()
            },
            &filter
        )
        .is_err()
    );
    assert!(
        replay(
            &copy,
            &Key::generate("workshop").unwrap().public_base64(),
            &pin,
            &filter
        )
        .is_err()
    );
    for changed in [
        text.replace("reviewed change", "looks fine"),
        text.lines()
            .skip(1)
            .map(|s| format!("{s}\n"))
            .collect::<Vec<_>>()
            .concat(),
        format!("{}\n", text.lines().next().unwrap()),
        format!("{text}{text}"),
    ] {
        fs::write(&copy, changed).unwrap();
        assert!(replay(&copy, &key, &pin, &filter).is_err());
    }
    fs::write(&file, text.replace("reviewed change", "looks fine")).unwrap();
    assert!(store.decisions(&r.id, &filter).is_err());
    assert!(store.sync_git(&r.id).is_err());
}

// @spec: coordination/readonly
#[test]
fn inspect_signed_journal_without_a_signing_key_or_any_service_lock() {
    use std::process::Command;
    let (home, store, _, run) = decisions_after_rework();
    let values = store.search(&run.id, None, None, None).unwrap();
    drop(store);
    for id in ["runner", "workshop"] {
        fs::remove_file(home.path().join(format!("keys/{id}.key"))).unwrap();
    }
    let inspect = |cmd: &str, filters: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_gitfab-platform"))
            .arg("--home")
            .arg(home.path())
            .arg(cmd)
            .arg(&run.id)
            .args(filters)
            .output()
            .unwrap()
    };
    let verified = inspect("verify", &[]);
    assert!(
        verified.status.success(),
        "{}",
        String::from_utf8_lossy(&verified.stderr)
    );
    for name in ["module", "spec", "contributor"] {
        let field = values[0]["event"][name].as_str().unwrap();
        let got = inspect("search", &[&format!("--{name}"), field]);
        assert!(
            got.status.success(),
            "{}",
            String::from_utf8_lossy(&got.stderr)
        );
        let rows: Vec<Value> = serde_json::from_slice(&got.stdout).unwrap();
        assert!(rows.contains(&values[0]));
        assert!(rows.iter().all(|row| row["event"][name] == field));
    }
    assert!(!home.path().join("service.lock").exists());
    assert!(!inspect("memory", &["--index"]).status.success());
    let events = home
        .path()
        .join("memory")
        .join(&run.id)
        .join("events.jsonl");
    fs::write(&events, "{}\n").unwrap();
    assert!(!inspect("search", &[]).status.success());
    let pk = home.path().join("keys/workshop.pub");
    fs::write(pk, Key::generate("workshop").unwrap().public_base64()).unwrap();
    assert!(!inspect("verify", &[]).status.success());
    fs::remove_file(home.path().join("workshop.sqlite")).unwrap();
    assert!(!inspect("verify", &[]).status.success());
    assert!(!home.path().join("workshop.sqlite").exists());
}
