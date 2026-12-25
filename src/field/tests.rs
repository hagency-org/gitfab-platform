use super::*;
use std::os::unix::fs::symlink;

// @spec: field-check/selection
#[test]
fn only_the_selected_live_archive_can_proceed() {
    let (id, bytes) = ("DEMO-01", b"snapshot");
    let pin = sha256(bytes);
    let live = json!({"mode":"live","stage":"complete","project":id,"ok":true});
    selection(id, &pin, bytes, &live).unwrap();
    assert!(selection("DEMO-02", &pin, bytes, &live).is_err());
    assert!(selection(id, &pin, b"other", &live).is_err());
    for (k, v) in [
        ("mode", json!("rehearsal")),
        ("stage", json!("rolled_back")),
        ("ok", json!(false)),
    ] {
        let mut changed = live.clone();
        changed[k] = v;
        assert!(selection(id, &pin, bytes, &changed).is_err());
    }
}

// @spec: field-check/fixtures
#[test]
fn copies_only_pinned_regular_local_fixtures() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("approved");
    fs::create_dir_all(source.join("nested")).unwrap();
    fs::write(source.join("cases.json"), "{}").unwrap();
    fs::write(source.join("nested/example"), "原文\n").unwrap();
    let digest = sha256(
        format!(
            "cases.json\0{}\nnested/example\0{}\n",
            sha256(b"{}"),
            sha256("原文\n".as_bytes())
        )
        .as_bytes(),
    );
    let dest = tmp.path().join("good");
    copy_fixtures(&source, &dest, &digest).unwrap();
    fs::write(source.join("nested/example"), "changed").unwrap();
    assert_eq!(
        fs::read_to_string(dest.join("nested/example")).unwrap(),
        "原文\n"
    );
    assert!(copy_fixtures(&source, &tmp.path().join("bad"), &digest).is_err());
    fs::remove_file(source.join("nested/example")).unwrap();
    symlink(dest.join("nested/example"), source.join("nested/example")).unwrap();
    assert!(copy_fixtures(&source, &tmp.path().join("linked"), &digest).is_err());
}

// @spec: field-check/instance
#[test]
fn require_one_local_healthy_instance_at_both_ends() {
    let d = Deployment {
        tag: "v1.0.0".into(),
        sha: "a".repeat(40),
        image: sha256(b"image"),
        image_ref: String::new(),
        sbom_digest: sha256(b"sbom"),
        receipt_id: String::new(),
        previous: None,
        healthy: true,
    };
    let result = format!(
        r#"{} healthy true [{{"HostIp":"127.0.0.1","HostPort":"19001"}}]"#,
        d.image
    );
    matches_instance(&d, 19001, &result).unwrap();
    assert!(matches_instance(&d, 19002, &result).is_err());
    for (a, b) in [
        (d.image.as_str(), "another"),
        ("127.0.0.1", "0.0.0.0"),
        ("healthy", "unhealthy"),
        ("true", "false"),
    ] {
        assert!(matches_instance(&d, 19001, &result.replace(a, b)).is_err());
    }
    let ok = json!({"status":"ok","checks":{"config":"ok"}});
    let version = json!({"version":d.tag,"git_sha":d.sha});
    matches_application(&d, &ok, &version).unwrap();
    assert!(matches_application(&d, &json!({"status":"unhealthy"}), &version).is_err());
    assert!(
        matches_application(&d, &ok, &json!({"version":d.tag,"git_sha":"b".repeat(40)})).is_err()
    );
}

// @spec: field-check/execution
#[test]
fn requires_the_same_sections_and_fresh_success_on_a_stable_instance() {
    let signed = json!({"ok":true,"sections":{"cli":{"passed":3,"failed":[]},"http":{"passed":2,"failed":[]}}});
    let run = |v: &Value| finish(&signed, v, "same", "same");
    run(&signed).unwrap();
    assert!(finish(&signed, &signed, "old", "restarted").is_err());
    assert!(run(&Value::Null).is_err());
    let mut omitted = signed.clone();
    omitted["sections"].as_object_mut().unwrap().remove("cli");
    assert!(run(&omitted).is_err());
    let mut drift = signed.clone();
    drift["sections"]["http"]["passed"] = json!(1);
    assert!(run(&drift).is_err());
    for bad in [
        json!({"ok":true,"sections":{}}),
        json!({"ok":true,"sections":{"http":{"passed":3,"failed":["extra"]}}}),
        json!({"ok":false,"sections":{"http":{"passed":3,"failed":[]}}}),
        json!({"ok":true,"sections":{"cli":{"passed":0,"failed":[]}}}),
    ] {
        assert!(compare(&bad, &bad).is_err());
    }
}
