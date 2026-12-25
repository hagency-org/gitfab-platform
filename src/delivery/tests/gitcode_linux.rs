use super::{Bundle, Value, fs, json, sha256};

fn sample() -> Bundle {
    let b = Bundle::make();
    b.update("DEMO-01/receipt.json", |receipt| {
        receipt["git_backend"] = json!("gitcode");
        *receipt = b.runner.sign(receipt, "runner.pub").unwrap();
    });
    let ci: Value =
        serde_json::from_slice(&fs::read(b.folder().join("DEMO-01/ci.json")).unwrap()).unwrap();
    b.update("index.json", |index| {
        let row = &mut index["projects"][0];
        row["project"]["backend"] = json!("gitcode");
        row["project"]["production"]["schema"] = json!("gitfab.project.gitcode-linux.v1");
        let obs = &mut row["observation"];
        obs["platform"] = json!("gitcode");
        obs["url"] = json!("https://gitcode.com/example/repo-1/merge_requests/7");
        obs["head"] = json!("test");
        obs["same_sha"] = json!(true);
        obs["pipeline_status"] = Value::Null;
        obs["platform_review"] = json!("none");
        obs["gitcode_check"] = json!({
            "schema":"gitfab.gitcode-linux.v1", "repo":ci["repo"], "number":7, "base":"main",
            "head":"test","head_sha":ci["sha"],"phase":"open","review":"none","tree":ci["tree"],
            "receipt_digest":crate::production::checks::receipt_digest(&ci).unwrap()
        });
    });
    b
}

// @spec: gitcode-linux/board
#[test]
fn independent_linux_evidence_never_becomes_a_native_run_or_a_release() {
    let b = sample();
    let initial = b.load().unwrap().view;
    let row = &initial["projects"][0];
    let c = &row["candidate"];
    assert_eq!(c["pr"], 7);
    assert_eq!(c["state"], "open");
    assert_eq!(c["gitcodeLinux"], json!({"review":"none","verified":true}));
    assert_eq!(c["native"], "missing");
    assert!(c["workflow"].is_null() && c["external"].is_null());
    assert!(c["checkReceipt"].is_string() && row["newTask"].is_null());
    assert!(
        initial["projects"][1]["candidate"]
            .get("gitcodeLinux")
            .is_none()
    );
    b.update("index.json", |index| {
        let obs = &mut index["projects"][0]["observation"];
        obs["merged"] = json!(true);
        obs["state"] = json!("merged");
        obs["platform_review"] = json!("approved");
        obs["gitcode_check"]["phase"] = json!("merged");
        obs["gitcode_check"]["review"] = json!("approved");
    });
    let merged = b.load().unwrap().view;
    let updated = &merged["projects"][0];
    assert_eq!(updated["candidate"]["state"], "merged");
    assert_eq!(updated["candidate"]["gitcodeLinux"]["review"], "approved");
    assert_eq!(updated["candidate"]["checkReceipt"], c["checkReceipt"]);
    assert_eq!(updated["candidate"]["native"], "missing");
    assert!(updated["newTask"].is_null());
    b.update("DEMO-01/ci.json", |ci| {
        ci["log_digest"] = json!(sha256(b"different Linux run"));
    });
    assert!(b.load().is_err());
}

#[test]
fn blocked_observations_show_the_actual_review_without_verified_evidence() {
    let b = sample();
    for (state, review) in [
        ("open", "pending"),
        ("open", "changes_requested"),
        ("closed", "none"),
    ] {
        b.update("index.json", |index| {
            let obs = &mut index["projects"][0]["observation"];
            obs.as_object_mut().unwrap().remove("gitcode_check");
            obs["platform_review"] = json!(review);
            obs["state"] = json!(state);
        });
        let view = b.load().unwrap().view;
        let c = &view["projects"][0]["candidate"];
        assert_eq!(c["state"], state);
        assert_eq!(c["gitcodeLinux"], json!({"review":review,"verified":false}));
        assert_eq!(c["native"], "missing");
        assert!(c["checkReceipt"].is_null() && c["workflow"].is_null());
    }
}

#[test]
fn reject_missing_mixed_and_substituted_evidence_even_with_a_new_manifest_signature() {
    let b = sample();
    let original: Value =
        serde_json::from_slice(&fs::read(b.folder().join("index.json")).unwrap()).unwrap();
    let row = &original["projects"][0];
    for (path, wrong) in [
        ("/head", json!("other")),
        ("/ci", json!([{"status":"COMPLETED"}])),
        ("/same_sha", json!(false)),
        ("/merged", json!(true)),
        ("/state", json!("closed")),
        ("/platform_review", json!("changes_requested")),
        ("/platform_review", json!("unknown")),
        ("/pipeline_status", json!("passed")),
        ("/gitcode_check/phase", json!("merged")),
        ("/gitcode_check/review", json!("approved")),
        ("/gitcode_check/tree", json!("f".repeat(40))),
        ("/gitcode_check/number", json!(8)),
        ("/gitcode_check/head_sha", json!("c".repeat(40))),
        ("/gitcode_check/repo", json!("example/repo-2")),
        ("/gitcode_check/receipt_digest", json!(sha256(b"wrong"))),
        ("/gitcode_check/schema", json!("gitfab.gitcode-check.v1")),
    ] {
        b.update("index.json", |index| {
            let current = &mut index["projects"][0];
            *current = row.clone();
            *current["observation"].pointer_mut(path).unwrap() = wrong;
        });
        assert!(b.load().is_err(), "{path}");
    }
    for key in ["ci", "pipeline_status", "platform_review", "gitcode_check"] {
        b.update("index.json", |index| {
            let current = &mut index["projects"][0];
            *current = row.clone();
            current["observation"].as_object_mut().unwrap().remove(key);
        });
        assert!(b.load().is_err(), "{key}");
    }
    b.update("index.json", |index| {
        index["projects"][0] = row.clone();
        let current = &mut index["projects"][0];
        current["project"]["production"]["schema"] = json!("gitfab.project.v1");
        current["observation"]
            .as_object_mut()
            .unwrap()
            .remove("platform_review");
    });
    assert!(b.load().is_err());
    b.update("index.json", |index| {
        index["projects"][0] = row.clone();
        index["projects"][1]["project"]["production"]["schema"] =
            json!("gitfab.project.gitcode-linux.v1");
    });
    assert!(b.load().is_err());
}
