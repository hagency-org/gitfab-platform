use super::*;

const POLICY: &str = "gitfab.project.gitcode-linux.v1";

// @spec: gitcode-linux/policy
#[test]
fn independent_checks_are_selected_before_approval_for_gitcode_only() {
    let mut profile = profile();
    let project = &mut profile.projects[0];
    project.production.as_mut().unwrap().schema = POLICY.into();
    assert!(
        profile.validate().is_err(),
        "GitHub cannot use a GitCode policy"
    );
    profile.projects[0].backend = "gitcode".into();
    profile.validate().unwrap();
    profile.projects[0].production.as_mut().unwrap().schema = "unknown".into();
    assert!(profile.validate().is_err());

    let (r, _) = candidate_with_policy("gitcode", Some("!review:team.example"), POLICY);
    assert!(r.spec.body.contains("独立 Linux 节点"));
    assert!(
        !candidate_for("gitcode")
            .0
            .spec
            .body
            .contains("独立 Linux 节点")
    );
    r.check_production_approval(OWNER, "$approved").unwrap();
    let mut changed = r;
    changed.project.production.as_mut().unwrap().schema = "gitfab.project.v1".into();
    assert!(
        changed
            .check_production_approval(OWNER, "$approved")
            .is_err()
    );
}

#[test]
fn independent_check_still_requires_approved_spec_review_and_identical_merge() {
    let (mut r, review) = candidate_with_policy("gitcode", Some("!review:team.example"), POLICY);
    let tests = tests(&r);
    let b = r.build.as_ref().unwrap().clone();
    let proof = json!({
        "schema":"gitfab.gitcode-linux.v1","repo":"team/demo","number":1,
        "base":"main","head":b.branch,"head_sha":b.sha,"tree":tests["project_ci"]["tree"],
        "receipt_digest":checks::receipt_digest(&tests["project_ci"]).unwrap(),
        "phase":"open","review":"none"
    });
    let mut v = json!(review);
    v["checks"] = json!("none");
    v["gitcode_check"] = proof.clone();
    let accept = |r: &mut Run, row: Value| {
        let action = Action::Reviewed(serde_json::from_value(row).unwrap());
        r.advance(&action, "supervisor", "review", 150)
    };
    for (key, bad) in [
        ("gitcode_check", Value::Null),
        ("agent", Value::Null),
        ("checks", json!("success")),
        ("checks", json!("pending")),
        ("platform_review", json!("pending")),
        ("platform_review", json!("approved")),
        ("platform_review", json!("changes_requested")),
    ] {
        let mut altered = v.clone();
        altered[key] = bad;
        assert!(accept(&mut r.clone(), altered).is_err(), "accepted {key}");
    }
    let (mut native, original) = candidate_for("gitcode");
    let mut wrong = json!(original);
    wrong["gitcode_check"] = proof.clone();
    assert!(accept(&mut native, wrong).is_err());
    accept(&mut r, v).unwrap();
    assert_eq!(r.stage, Stage::Manual);
    let pr = json!({"number":1,"headSha":b.sha,"url":b.pr});
    let mut link = json!({
        "number":1,"headSha":b.sha,"head":b.branch,"base":"main","merged":true,
        "sourceRepo":"team/demo","targetRepo":"team/demo","mergeSha":"4".repeat(40),
        "targetSha":"4".repeat(40),"tree":tests["project_ci"]["tree"],
        "source_digest":tests["project_ci"]["source_digest"],"project":r.project.id,
        "baseline":r.project.baseline,"spec_digest":r.spec.digest,"report_digest":b.report_digest,
        "checks":"none","review":"none","gitcode_check":proof
    });
    assert!(r.check_integration(&pr, &link, &tests).is_err());
    link["gitcode_check"]["phase"] = json!("merged");
    r.check_integration(&pr, &link, &tests).unwrap();
    for (pointer, bad) in [
        ("/review", json!("approved")),
        ("/checks", json!("success")),
        ("/tree", json!("6".repeat(40))),
        ("/merged", json!(false)),
        ("/gitcode_check/receipt_digest", json!(sha256(b"other"))),
        ("/gitcode_check/number", json!(2)),
        ("/gitcode_check/phase", json!("open")),
    ] {
        let mut altered = link.clone();
        *altered.pointer_mut(pointer).unwrap() = bad;
        assert!(
            r.check_integration(&pr, &altered, &tests).is_err(),
            "released {pointer}"
        );
    }
}
