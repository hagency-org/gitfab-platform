use super::*;
use gitfab_events::canonical::sha256;
use serde_json::json;

const REPO: &str = "team/app";
const HEAD: &str = "gitfab/change";
const PR: &str = "https://gitcode.com/team/app/merge_requests/7";

fn receipt() -> Value {
    json!({
        "schema":"gitfab.project-ci.v1", "project":"DEMO-02", "repo":REPO,
        "sha":"a".repeat(40), "tree":"b".repeat(40), "verified":true, "exit_code":0,
        "platform":"linux/amd64", "agent_spec":"2.0.0", "log_digest":sha256(b"initial"),
        "detail":"已测试"
    })
}

fn build() -> Build {
    Build {
        agent: None,
        sha: "a".repeat(40),
        report_digest: sha256(b"report"),
        tests_passed: true,
        pr: PR.into(),
        checks: "none".into(),
        platform_review: "none".into(),
        branch: HEAD.into(),
        commit_url: String::new(),
        report: String::new(),
    }
}

fn proof(ci: &Value, phase: &str, review: &str) -> Value {
    json!({
        "schema":"gitfab.gitcode-linux.v1", "repo":REPO, "number":7,
        "base":"main", "head":HEAD, "head_sha":"a".repeat(40),
        "receipt_digest":receipt_digest(ci).unwrap(),
        "phase":phase, "review":review, "tree":"b".repeat(40)
    })
}

fn check(record: &Value) -> GitCodeCheck {
    let check: GitCodeCheck = serde_json::from_value(record.clone()).unwrap();
    assert_eq!(json!(check), *record);
    check
}

fn independent_review_uses_only_the_open_candidate_and_current_review() {
    let ci = receipt();
    let original = proof(&ci, "open", "none");
    let open = check(&original);
    assert!(open.is_linux());
    assert!(open.review_matches("none"));
    assert!(!open.review_matches("approved"));
    open.reviewed(REPO, "main", &build()).unwrap();
    open.bind_receipt(&ci).unwrap();
    let mut failed = build();
    failed.tests_passed = false;
    assert!(open.reviewed(REPO, "main", &failed).is_err());
    for (key, bad) in [
        ("schema", json!("gitfab.gitcode-check.v1")),
        ("number", json!(0)),
        ("number", json!(8)),
        ("repo", json!("other/app")),
        ("base", json!("trunk")),
        ("head", json!("other")),
        ("head_sha", json!("c".repeat(40))),
        ("tree", json!("bad-tree")),
        ("phase", json!("merged")),
        ("review", json!("approved")),
        ("receipt_digest", json!("bad-digest")),
    ] {
        let mut changed = original.clone();
        changed[key] = bad;
        assert!(
            check(&changed).reviewed(REPO, "main", &build()).is_err(),
            "{key}"
        );
    }
    for key in original.as_object().unwrap().keys() {
        let mut missing = original.clone();
        missing.as_object_mut().unwrap().remove(key);
        assert!(
            serde_json::from_value::<GitCodeCheck>(missing).is_err(),
            "{key}"
        );
    }
    for (key, value) in [
        ("pipeline_status", Value::Null),
        ("run", json!({})),
        ("review", json!("pending")),
        ("phase", json!("closed")),
        ("review", json!("rejected")),
    ] {
        let mut mixed = original.clone();
        mixed[key] = value;
        assert!(
            serde_json::from_value::<GitCodeCheck>(mixed).is_err(),
            "{key}"
        );
    }
}

fn recomputing_a_digest_cannot_validate_a_failed_or_unrelated_receipt() {
    let ci = receipt();
    for (key, bad) in [
        ("schema", json!("other")),
        ("repo", json!("team/other")),
        ("verified", json!(false)),
        ("verified", json!(1)),
        ("exit_code", json!(1)),
        ("exit_code", json!("0")),
        ("platform", json!("linux/arm64")),
        ("agent_spec", json!("1.0.0")),
        ("sha", json!("c".repeat(40))),
        ("tree", json!("c".repeat(40))),
    ] {
        let mut altered = ci.clone();
        altered[key] = bad;
        let rebound = check(&proof(&altered, "open", "none"));
        assert!(rebound.bind_receipt(&altered).is_err(), "{key}");
        altered.as_object_mut().unwrap().remove(key);
        let missing = check(&proof(&altered, "open", "none"));
        assert!(missing.bind_receipt(&altered).is_err(), "missing {key}");
    }
    let mut repeated = ci.clone();
    repeated["log_digest"] = json!(sha256(b"new run of the same commit"));
    let old = check(&proof(&ci, "open", "none"));
    let replaced = proof(&repeated, "merged", "approved");
    assert!(old.bind_receipt(&repeated).is_err());
    assert!(old.released(&replaced, 7, &ci).is_err());
    assert!(old.released(&replaced, 7, &repeated).is_err());
}

fn merge_preserves_the_reviewed_pr_tree_and_approval() {
    let ci = receipt();
    let open = check(&proof(&ci, "open", "none"));
    let approved = check(&proof(&ci, "open", "approved"));
    let merged = proof(&ci, "merged", "approved");
    let no_review = proof(&ci, "merged", "none");
    let mut build = build();
    build.platform_review = "approved".into();
    approved.reviewed(REPO, "main", &build).unwrap();
    approved.released(&merged, 7, &ci).unwrap();
    open.released(&merged, 7, &ci).unwrap();
    open.released(&no_review, 7, &ci).unwrap();
    assert!(approved.released(&no_review, 7, &ci).is_err());
    assert!(open.released(&merged, 8, &ci).is_err());
    assert!(check(&merged).released(&merged, 7, &ci).is_err());
    for (key, bad) in [
        ("schema", json!("other")),
        ("repo", json!("other/app")),
        ("number", json!(8)),
        ("head", json!("other")),
        ("base", json!("other")),
        ("head_sha", json!("d".repeat(40))),
        ("tree", json!("e".repeat(40))),
        ("receipt_digest", json!(sha256(b"other"))),
        ("phase", json!("open")),
        ("review", json!("blocked")),
        ("pipeline_status", json!("passed")),
    ] {
        let mut altered = merged.clone();
        altered[key] = bad;
        assert!(open.released(&altered, 7, &ci).is_err(), "{key}");
    }
}

fn native_and_independent_evidence_cannot_be_interchanged() {
    let ci = receipt();
    let workflow = json!({
        "schema":"gitfab.gitcode-check.v1", "repo":REPO, "number":7, "base":"main",
        "receipt_digest":receipt_digest(&ci).unwrap(), "pipeline_status":"passed",
        "run":{"workflow_id":"flow","workflow_run_id":"run-3","run_number":3,"event":"MR",
               "file_path":".gitcode/workflows/delivery.yml","status":"COMPLETED",
               "head_sha":ci["sha"],"head_branch":HEAD}
    });
    let native = check(&workflow);
    assert!(!native.is_linux());
    assert!(native.review_matches("none") && native.review_matches("approved"));
    native.reviewed(REPO, "main", &build()).unwrap();
    native.released(&workflow, 7, &ci).unwrap();
    let linux = check(&proof(&ci, "open", "none"));
    assert!(linux.released(&workflow, 7, &ci).is_err());
    assert!(
        native
            .released(&proof(&ci, "merged", "none"), 7, &ci)
            .is_err()
    );
    let observed = json!({"pr":7,"head":HEAD,"pipeline_status":"passed"});
    let rows = std::slice::from_ref(&workflow["run"]);
    native.observed(&observed, &ci, rows).unwrap();
    assert!(linux.observed(&observed, &ci, rows).is_err());
    assert!(native.observed_linux(&observed, &ci).is_err());
}

fn observation_requires_the_matching_pr_without_a_hosted_result() {
    let ci = receipt();
    let mut obs = json!({
        "id":"DEMO-02", "platform":"gitcode", "slug":REPO, "pr":7, "url":PR,
        "head":HEAD, "target":"main", "head_confirmed":true, "sha":ci["sha"],
        "state":"open", "merged":false, "platform_review":"none",
        "ci":[], "pipeline_status":null, "same_sha":true
    });
    let current = proof(&ci, "open", "none");
    let open = check(&current);
    obs["gitcode_check"] = current;
    open.observed_linux(&obs, &ci).unwrap();
    for (key, bad) in [
        ("id", json!("DEMO-04")),
        ("platform", json!("github")),
        ("slug", json!("other/app")),
        (
            "url",
            json!("https://gitcode.com/team/app/merge_requests/8"),
        ),
        ("pr", json!(8)),
        ("target", json!("trunk")),
        ("head", json!("other")),
        ("sha", json!("d".repeat(40))),
        ("head_confirmed", json!(false)),
        ("same_sha", json!(false)),
        ("state", json!("closed")),
        ("merged", json!(true)),
        ("platform_review", json!("approved")),
        ("pipeline_status", json!("passed")),
        ("ci", json!([{"status":"COMPLETED"}])),
        ("gitcode_check", proof(&ci, "open", "approved")),
        ("external", json!([["gitfab/linux-project", "success"]])),
        ("github_check", json!({})),
    ] {
        let mut changed = obs.clone();
        changed[key] = bad;
        assert!(open.observed_linux(&changed, &ci).is_err(), "{key}");
        if !matches!(key, "github_check" | "external") {
            changed.as_object_mut().unwrap().remove(key);
            assert!(open.observed_linux(&changed, &ci).is_err(), "missing {key}");
        }
    }
    obs["state"] = json!("merged");
    obs["merged"] = json!(true);
    obs["platform_review"] = json!("approved");
    obs["gitcode_check"] = proof(&ci, "merged", "approved");
    assert!(open.observed_linux(&obs, &ci).is_err());
    check(&obs["gitcode_check"])
        .observed_linux(&obs, &ci)
        .unwrap();
}

fn linux_record_requires_named_fields_and_text_statuses() {
    let original = proof(&receipt(), "open", "none");
    let duplicate = original
        .to_string()
        .replacen('{', r#"{"phase":"merged","#, 1);
    assert!(serde_json::from_str::<GitCodeCheck>(&duplicate).is_err());
    let positional = json!([
        original["schema"],
        REPO,
        7,
        "main",
        HEAD,
        original["head_sha"],
        original["receipt_digest"],
        "open",
        "none",
        original["tree"]
    ]);
    assert!(serde_json::from_value::<GitCodeCheck>(positional).is_err());
    for (field, changed) in [
        ("phase", json!({"open":null})),
        ("review", json!({"none":null})),
    ] {
        let mut wrong = original.clone();
        wrong[field] = changed;
        assert!(
            serde_json::from_value::<GitCodeCheck>(wrong).is_err(),
            "{field}"
        );
    }
}

// @spec: gitcode-linux/archive
#[test]
fn reviewed_and_merged_proofs_require_the_exact_verified_receipt() {
    independent_review_uses_only_the_open_candidate_and_current_review();
    recomputing_a_digest_cannot_validate_a_failed_or_unrelated_receipt();
    merge_preserves_the_reviewed_pr_tree_and_approval();
    native_and_independent_evidence_cannot_be_interchanged();
    observation_requires_the_matching_pr_without_a_hosted_result();
    linux_record_requires_named_fields_and_text_statuses();
}
