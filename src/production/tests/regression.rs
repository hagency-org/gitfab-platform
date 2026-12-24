use super::*;
use crate::bridge::recovery::intent;
use gitfab_events::{canonical::canonical, sign::Key};

fn reviewed() -> Run {
    let (mut r, v) = review_candidate(
        "github",
        Some("!review:team.example"),
        "gitfab.project.v1",
        "DEMO-05",
    );
    r.advance(&Action::Reviewed(v), "worker", "yes", 151)
        .unwrap();
    r
}

fn sample(r: &Run, pass: bool) -> Value {
    let b = r.build.as_ref().unwrap();
    let rows = [1280, 390].map(|width| {
        json!({"width":width,"before":[1,1],
        "after":if pass{[0,0]}else{[1,1]},"cleared":true,"errors":u8::from(!pass)})
    });
    json!({"schema":"gitfab.ledger-reimport.v1","revision":r.version,"task":r.id,
        "project":r.project.id,"round":r.round,"spec":r.spec.digest,"sha":b.sha,
        "report":b.report_digest,"image":sha256(&[r.round]),"fixture":sha256(b"ledger"),
        "public_key":sha256(b"independent"),"chromium":"159.0.1.2","samples":rows,
        "probe":sha256(include_bytes!("../../../tests/ledger-reimport.cjs"))})
}
fn signed(key: &Key, receipt: &Value) -> Value {
    let text = canonical(receipt).unwrap();
    let manifest = json!({"schema_version":"gitfab.manifest.v1","algorithm":"sha256",
        "generated_at":"2026-12-24T12:00:00Z","acceptance_run_id":"observation",
        "files":[{"path":"receipt.json","sha256":&sha256(text.as_bytes())[7..],"size":text.len()}]});
    json!({"signer":key.public_base64(),"receipt":receipt,"manifest":key.sign(&manifest,"keys/workshop.pub").unwrap()})
}
fn submit(r: &mut Run, e: &Value) -> Result<()> {
    let op = Action::BrowserCheck(serde_json::from_value(e.clone())?);
    r.advance(
        &op,
        "system/browser",
        &format!("browser/{}", digest(e)?),
        r.updated_ms + 1,
    )?;
    Ok(())
}
fn amend(r: &mut Run) {
    let mut v = r.review.clone().unwrap();
    let mut b = r.build.clone().unwrap();
    let now = r.updated_ms + 1;
    r.advance(&Action::Start(Job::Execute), "worker", "implement", now)
        .unwrap();
    b.agent = Some(Box::new(call(r, "implementer")));
    assert!(
        r.advance(&Action::Built(b.clone()), "worker", "reused", now + 1)
            .is_err()
    );
    b.sha = if r.round == 1 { "3" } else { "4" }.repeat(40);
    b.report_digest = sha256(b.sha.as_bytes());
    let mut wrong = b.clone();
    wrong.pr.push('8');
    assert!(
        r.advance(&Action::Built(wrong), "worker", "other", now + 1)
            .is_err()
    );
    r.advance(&Action::Built(b.clone()), "worker", "rebuilt", now + 1)
        .unwrap();
    r.advance(&Action::Start(Job::Review), "worker", "recheck", now + 2)
        .unwrap();
    assert!(
        r.advance(&Action::Reviewed(v.clone()), "worker", "stale", now + 3)
            .is_err()
    );
    v.sha = b.sha;
    v.report_digest = b.report_digest;
    v.agent = Some(call(r, "reviewer"));
    r.advance(&Action::Reviewed(v), "worker", "reviewed", now + 3)
        .unwrap();
    assert_eq!((r.stage, r.retry), (Stage::Manual, None));
    assert!(r.confirm_build().is_err());
}

// @spec: browser-regression/binding
#[test]
fn signed_evidence_is_bound_to_the_original_revision_and_image() {
    let key = Key::generate("workshop").unwrap();
    let mut r = reviewed();
    let original = sample(&r, false);
    let prior = json!(r);
    for (field, bad) in [
        ("revision", json!(42)),
        ("project", json!("DEMO-03")),
        ("sha", json!("a".repeat(40))),
        ("task", json!("gf-other")),
        ("round", json!(1)),
        ("spec", json!(sha256(b"other"))),
        ("report", json!(sha256(b"other"))),
        ("image", json!("incomplete")),
        ("probe", json!(sha256(b"other"))),
    ] {
        let mut changed = original.clone();
        changed[field] = bad;
        assert!(submit(&mut r, &signed(&key, &changed)).is_err(), "{field}");
    }
    let mut wrong = original.clone();
    wrong["samples"][1]["width"] = json!(1280);
    assert!(submit(&mut r, &signed(&key, &wrong)).is_err());
    let mut bad = signed(&key, &original);
    bad["receipt"]["samples"][1]["after"] = json!([0, 0]);
    assert!(submit(&mut r, &bad).is_err());
    let mut unexpected = signed(&key, &original);
    unexpected["signer"] = json!(Key::generate("workshop").unwrap().public_base64());
    assert!(submit(&mut r, &unexpected).is_err());
    assert_eq!(prior, json!(r));
    let mut e: recheck::Evidence = serde_json::from_value(signed(&key, &original)).unwrap();
    assert!(e.verify_report(b"{}").is_err());
    let report = serde_json::to_vec(&json!({"sha":original["sha"],"round":r.round,"passed":true,
        "execution_mode":"live","platform":"linux/amd64","tested_image":sha256(b"unrelated"),
        "spec_digest":original["spec"]}))
    .unwrap();
    let mut other = original;
    other["report"] = json!(sha256(&report));
    e = serde_json::from_value(signed(&key, &other)).unwrap();
    assert!(e.verify_report(&report).is_err());
}

// @spec: browser-regression/rework
#[test]
fn rework_keeps_one_approval_and_shares_the_two_round_limit() {
    let key = Key::generate("workshop").unwrap();
    let mut r = reviewed();
    let approved = json!(r.spec);
    for round in 0..=2 {
        let check = signed(&key, &sample(&r, false));
        let review = json!(r.review);
        submit(&mut r, &check).unwrap();
        assert_eq!(json!(r.review), review);
        assert_eq!(json!(r.spec), approved);
        assert!(submit(&mut r, &check).is_err());
        assert!(r.release.is_none() && r.retry.is_none());
        if round < 2 {
            assert_eq!((r.stage, r.round), (Stage::Queued, round + 1));
            amend(&mut r);
        }
    }
    assert_eq!((r.stage, r.round), (Stage::Manual, 2));
    let later = signed(&key, &sample(&r, true));
    assert!(submit(&mut r, &later).is_err());
    assert!(
        r.advance(&Action::Start(Job::Execute), "worker", "third", 190)
            .is_err()
    );
    assert!(r.confirm_build().is_err());
}

// @spec: browser-regression/release
#[test]
fn retest_cannot_replace_a_person_or_clear_a_different_failure() {
    let key = Key::generate("workshop").unwrap();
    let mut r = reviewed();
    let old = r.clone();
    let instruction = |run: &Run| {
        json!({"body":format!("恢复发布 {} v{}",run.id,run.version),
        "m.relates_to":{"rel_type":"m.thread","event_id":run.input.root,"m.in_reply_to":{"event_id":"$card"}}})
    };
    let mut test = sample(&r, true);
    assert!(submit(&mut r, &signed(&key, &test)).is_err());
    test["samples"][1]["cleared"] = json!(false);
    submit(&mut r, &signed(&key, &test)).unwrap();
    assert!(intent(&old, &r, ROOM, &instruction(&old)).is_none());
    amend(&mut r);
    assert!(intent(&r, &r, ROOM, &instruction(&r)).is_none());
    let success = sample(&r, true);
    for (field, wrong) in [
        ("fixture", sha256(b"other")),
        ("public_key", sha256(b"other")),
        ("image", sha256(&[0])),
    ] {
        let mut changed = success.clone();
        changed[field] = json!(wrong);
        assert!(submit(&mut r, &signed(&key, &changed)).is_err());
    }
    assert!(
        submit(
            &mut r,
            &signed(&Key::generate("workshop").unwrap(), &success)
        )
        .is_err()
    );
    submit(&mut r, &signed(&key, &success)).unwrap();
    assert_eq!((r.stage, r.retry), (Stage::Manual, Some(Job::Release)));
    assert!(r.confirm_build().is_ok());
    assert!(intent(&old, &r, ROOM, &instruction(&old)).is_none());
    let resume = Action::Human(intent(&r, &r, ROOM, &instruction(&r)).unwrap());
    assert!(r.advance(&resume, BOT, "$no", 180).is_err());
    assert!(r.advance(&resume, OWNER, "web", 180).is_err());
    r.advance(&resume, OWNER, "$ok", 180).unwrap();
    assert_eq!(r.stage, Stage::ReleaseReady);
    assert!(r.release.is_none());
}

// @spec: browser-regression/privacy
#[test]
fn only_a_minimal_receipt_replays_in_the_signed_journal() {
    let key = Key::generate("workshop").unwrap();
    let mut r = reviewed();
    let receipt = sample(&r, false);
    for name in ["jsonl", "account", "secret", "events", "filename"] {
        let mut raw = receipt.clone();
        raw[name] = json!("forbidden");
        assert!(submit(&mut r, &signed(&key, &raw)).is_err());
    }
    let evidence = signed(&key, &receipt);
    let text = serde_json::to_vec(&evidence).unwrap();
    let mut replay = r.clone();
    submit(&mut r, &evidence).unwrap();
    submit(&mut replay, &serde_json::from_slice(&text).unwrap()).unwrap();
    assert_eq!(json!(r), json!(replay));
    assert!(r.browser_hold.is_some());
    assert!(text.len() < 4096);
}
