use super::*;
use crate::bridge::recovery::intent;

const REVIEW: &str = "!review:team.example";

fn candidate_tests(case: &str) {
    let output = std::process::Command::new("python3")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["-B", "tests/test_candidate_review.py", case])
        .output()
        .unwrap();
    let diag = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success() && !diag.contains("Ran 0 tests"),
        "{diag}"
    );
}

// @spec: review-room/edit_scope
#[test]
fn keep_scaffold_read_only_and_report_edit_conflicts_separately() {
    candidate_tests("EditScope");
}

// @spec: review-room/browser
#[test]
fn browser_evidence_has_to_match_the_exact_linux_candidate_and_signature() {
    candidate_tests("BrowserReceipt");
}

fn split() -> (Run, Review) {
    candidate_via("github", Some(REVIEW))
}

// @spec: review-room/witness
#[test]
fn a_real_approval_has_to_match_the_reviewed_attempt_and_its_reply() {
    use crate::bridge::agents::{prompt, verify_review_answer};
    let (attempt, review) = split();
    let binding = json!({"sha":review.sha, "spec_digest":review.spec_digest,
        "report_digest":review.report_digest,"checks":review.checks,
        "platform_review":review.platform_review});
    let sent = prompt(
        &attempt,
        "review",
        &json!({"spec":attempt.spec,"binding":binding}),
    )
    .unwrap();
    let answer = json!({"ticket":sent["io.gitfab.assignment.v1"],
        "result":{"verdict":"approve","reason":review.reason,"binding":binding}});
    let reply = |payload: &Value| {
        json!({"msgtype":"m.text","body":payload.to_string(),
        "m.relates_to":{"rel_type":"m.thread","event_id":"$req-reviewer",
        "m.in_reply_to":{"event_id":"$req-reviewer"}}})
    };
    let mut r = attempt.clone();
    r.advance(&Action::Reviewed(review), "worker", "yes", 151)
        .unwrap();
    let ok = reply(&answer);
    verify_review_answer(&r, &attempt, &sent, &ok).unwrap();
    for (pointer, value) in [
        ("/result/verdict", json!("reject")),
        ("/result/reason", json!("not the recorded reason")),
        ("/result/binding/sha", json!("a".repeat(40))),
        ("/result/binding/spec_digest", json!(sha256(b"unrelated"))),
        ("/result/binding/report_digest", json!(sha256(b"stale"))),
        ("/result/binding/checks", json!("failure")),
        (
            "/result/binding/platform_review",
            json!("changes_requested"),
        ),
        ("/ticket/attempt", json!(attempt.version - 1)),
    ] {
        let mut other = answer.clone();
        *other.pointer_mut(pointer).unwrap() = value;
        assert!(
            verify_review_answer(&r, &attempt, &sent, &reply(&other)).is_err(),
            "{pointer}"
        );
    }
    let mut wrong = ok.clone();
    wrong["m.relates_to"]["m.in_reply_to"]["event_id"] = json!("$someone-else");
    assert!(verify_review_answer(&r, &attempt, &sent, &wrong).is_err());
    let mut other = sent.clone();
    other["io.gitfab.assignment.v1"]["task_id"] = json!("gf-someone-else");
    let mut matched = answer;
    matched["ticket"] = other["io.gitfab.assignment.v1"].clone();
    assert!(verify_review_answer(&r, &attempt, &other, &reply(&matched)).is_err());
    assert!(verify_review_answer(&r, &r, &sent, &ok).is_err());
}

// @spec: review-room/scope
#[test]
fn only_space_profiles_can_select_a_dedicated_room() {
    let mut c = profile();
    c.hagency.as_mut().unwrap().review_room = Some(REVIEW.into());
    c.validate().unwrap();
    let space = c.hagency.as_ref().unwrap().space.clone().unwrap();
    for invalid in ["", "!", "#review:e", "GitFab Review", "!room\n:x", &space] {
        c.hagency.as_mut().unwrap().review_room = Some(invalid.into());
        assert!(c.validate().is_err(), "{invalid}");
    }
    let (mut single, i) = scoped();
    single.hagency.as_mut().unwrap().review_room = Some(REVIEW.into());
    assert!(single.validate().is_err());
    single.hagency.as_mut().unwrap().review_room = Some(ROOM.into());
    assert!(Run::new(&single, i, 1).is_err());
}

// @spec: review-room/binding
#[test]
fn changing_the_room_invalidates_the_order_and_the_human_approval() {
    let (mut r, review) = split();
    let team = r.order.as_ref().unwrap().agents.clone();
    r.check_order(Some(&team), Some(REVIEW)).unwrap();
    assert!(r.check_order(Some(&team), None).is_err());
    assert!(
        r.check_order(Some(&team), Some("!another:team.example"))
            .is_err()
    );
    assert_ne!(candidate().0.spec.digest, r.spec.digest);
    assert!(!r.spec.body.contains(REVIEW));
    let mut wrong = review.clone();
    wrong.agent.as_mut().unwrap().room.as_mut().unwrap().room = ROOM.into();
    assert!(
        r.advance(&Action::Reviewed(wrong), "supervisor", "wrong", 150)
            .is_err()
    );
    assert!(r.review.is_none());
    assert_eq!(r.stage, Stage::Reviewing);
    r.order.as_mut().unwrap().review_room = None;
    assert!(r.check_order(Some(&team), None).is_err());
}

// @spec: review-room/gate
#[test]
fn a_return_requires_another_build_and_independent_approval_before_release() {
    let (mut r, old) = split();
    let mut rejected = old.clone();
    rejected.verdict = Decision::Reject;
    rejected.reason = "边界条件未处理".into();
    let start = |job| Action::Start(job);
    r.advance(&Action::Reviewed(rejected), "worker", "reject", 150)
        .unwrap();
    assert_eq!((r.stage, r.round), (Stage::Queued, 1));
    assert!(r.release.is_none());
    assert!(
        r.advance(&start(Job::Release), "worker", "early", 151)
            .is_err()
    );
    r.advance(&start(Job::Execute), "worker", "fix", 152)
        .unwrap();
    let mut next = r.build.clone().unwrap();
    next.sha = "7".repeat(40);
    next.report_digest = sha256(b"fresh report");
    next.agent = Some(Box::new(call(&r, "implementer")));
    r.advance(&Action::Built(next.clone()), "worker", "rebuild", 153)
        .unwrap();
    r.advance(&start(Job::Review), "worker", "check", 154)
        .unwrap();
    assert!(
        r.advance(&Action::Reviewed(old.clone()), "worker", "replay", 155)
            .is_err()
    );
    let mut fresh = old;
    fresh.sha = next.sha;
    fresh.report_digest = next.report_digest;
    assert!(
        r.advance(
            &Action::Reviewed(fresh.clone()),
            "worker",
            "wrong_round",
            156
        )
        .is_err()
    );
    fresh.agent = Some(call(&r, "reviewer"));
    r.advance(&Action::Reviewed(fresh), "worker", "checked", 157)
        .unwrap();
    assert_eq!((r.stage, r.retry), (Stage::Manual, Some(Job::Release)));
    assert!(
        r.advance(&start(Job::Release), "worker", "unmerged", 158)
            .is_err()
    );
    let resume = Action::Human(Human::Recover {
        note: "核对合入版本".into(),
    });
    assert!(r.advance(&resume, OWNER, "web-local", 159).is_err());
    assert!(r.advance(&resume, BOT, "$other", 159).is_err());
    r.advance(&resume, OWNER, "$resumed", 160).unwrap();
    assert!(r.advance(&resume, OWNER, "$resumed", 161).is_err());
    r.advance(&start(Job::Release), "worker", "one", 162)
        .unwrap();
    assert!(
        r.advance(&start(Job::Release), "worker", "two", 163)
            .is_err()
    );
    assert!(r.release.is_none());
}

// @spec: review-room/proof
#[test]
fn both_signed_role_receipts_must_match_the_pinned_route() {
    let (mut r, review) = split();
    r.advance(&Action::Reviewed(review), "worker", "yes", 151)
        .unwrap();
    let bytes = serde_json::to_vec(&r).unwrap();
    let mut saved: Run = serde_json::from_slice(&bytes).unwrap();
    saved.confirm_build().unwrap();
    let change = |call: &mut ModelCall, channel: &str| {
        call.room.as_mut().unwrap().room = channel.to_owned();
    };
    change(saved.review.as_mut().unwrap().agent.as_mut().unwrap(), ROOM);
    assert!(saved.confirm_build().is_err());
    change(
        saved.review.as_mut().unwrap().agent.as_mut().unwrap(),
        REVIEW,
    );
    change(
        saved.build.as_mut().unwrap().agent.as_mut().unwrap(),
        REVIEW,
    );
    assert!(saved.confirm_build().is_err());
    let (mut one, review) = candidate();
    one.advance(&Action::Reviewed(review), "worker", "yes", 151)
        .unwrap();
    one.confirm_build().unwrap();
    assert!(
        serde_json::to_value(one).unwrap()["order"]
            .get("review_room")
            .is_none()
    );
}

// @spec: review-room/resume
#[test]
fn only_the_current_origin_card_can_resume_its_own_step() {
    for (verb, pending) in [("恢复发布", false), ("恢复审查", true)] {
        let (mut r, mut verdict) = split();
        if pending {
            verdict.agent = None;
            verdict.checks = Some("pending".into());
            verdict.verdict = Decision::Blocked;
        }
        r.advance(&Action::Reviewed(verdict), "worker", "checked", 151)
            .unwrap();
        let body = format!("{verb} {} v{}", r.id, r.version);
        let reply = json!({"body":body,"m.relates_to":{"rel_type":"m.thread","event_id":r.input.root,
            "m.in_reply_to":{"event_id":"$card"}}});
        let action = intent(&r, &r, ROOM, &reply).unwrap();
        assert!(matches!(action, Human::Recover { .. }));
        assert!(intent(&r, &r, REVIEW, &reply).is_none());
        for bad in ["同意", "恢复发布", "恢复审查", &format!("{body}x")] {
            let mut v = reply.clone();
            v["body"] = json!(bad);
            assert!(intent(&r, &r, ROOM, &v).is_none());
        }
        let mut stale = r.clone();
        stale.version += 1;
        assert!(intent(&r, &stale, ROOM, &reply).is_none());
        let mut wrong = reply.clone();
        wrong["m.relates_to"]["event_id"] = json!("$other");
        assert!(intent(&r, &r, ROOM, &wrong).is_none());
        let mut none = r.clone();
        none.retry = None;
        assert!(intent(&none, &none, ROOM, &reply).is_none());
        let card = r.clone();
        r.advance(&Action::Human(action), OWNER, "$resume", 152)
            .unwrap();
        assert!(intent(&card, &r, ROOM, &reply).is_none());
        assert_eq!(
            r.stage,
            if pending {
                Stage::ReviewReady
            } else {
                Stage::ReleaseReady
            }
        );
    }
}
