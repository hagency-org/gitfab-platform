use super::*;
use crate::delivery::tests::Bundle;
use std::{fs, process::Command};

// @spec: timing/tag
#[test]
fn check_exact_tag_around_a_single_publish_operation() {
    let output = Command::new("python3")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["-B", "tests/test_tag_timing.py"])
        .output()
        .unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stderr).contains("Ran 3 tests"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn row(action: &str, n: i64) -> Value {
    json!({"action":action,
        "timestamp":DateTime::from_timestamp_millis(1_700_000_000_000+n).unwrap().to_rfc3339()})
}

// @spec: timing/interval
#[test]
fn from_the_first_request_until_the_first_health_receipt_uses_one_clock() {
    let events = [
        row("release", 0),
        row("interrupted", 8500),
        row("release", 9000),
        row("release_issued", 35000),
        row("deploy", 36_000),
        row("deployed", 49_000),
        row("rollback_verified", 95_000),
        row("restored", 140_000),
    ];
    let probe = json!({"schema":"gitfab.tag-probe.v1","tag":"v1.2.3","sha":"abcdef","before":"absent","after":"matching"});
    let measure = |events: &[Value], probe: &Value| workflow(events, probe, "v1.2.3", "abcdef");
    let value = measure(&events, &probe);
    assert_eq!(value["upperMs"], 49000);
    assert_eq!(value["issuedToReceiptMs"], 14000);
    assert_eq!(value["status"], "bounded");
    for k in ["tag", "sha", "schema", "after", "before"] {
        let mut other = probe.clone();
        other[k] = json!("different");
        assert!(measure(&events, &other)["upperMs"].is_null());
    }
    let mut existing = probe.clone();
    existing["before"] = json!("matching");
    assert_eq!(measure(&events, &existing)["status"], "reused");
    assert!(measure(&events, &existing)["upperMs"].is_null());
    assert_eq!(measure(&events, &Value::Null)["status"], "missing");
    let mut invalid = events.clone();
    invalid[2] = row("release", 5000);
    assert_eq!(measure(&invalid, &probe)["status"], "clock");
    invalid.swap(0, 3);
    assert_eq!(measure(&invalid, &probe)["status"], "order");
    assert_eq!(measure(&events[..5], &probe)["status"], "incomplete");
}

// @spec: timing/matrix
#[test]
fn use_first_draft_and_the_actual_confirmation_of_the_revised_spec() {
    let events = [
        row("task_created", 50),
        row("spec_denied", 100),
        row("spec_revised", 110),
        row("spec_approved", 800),
    ];
    let anchor = json!({"root":{"event_id":"$a","origin_server_ts":1200},
        "approval":{"event_id":"$b","origin_server_ts":81000},"request_event_id":"$updated","events":[
        {"event_id":"$draft","revision":1,"action":"task_created","origin_server_ts":2000},
        {"event_id":"$deny","revision":2,"action":"spec_denied","origin_server_ts":5000},
        {"event_id":"$updated","revision":3,"action":"spec_revised","origin_server_ts":5100},
        {"event_id":"$plan","revision":4,"action":"spec_approved","origin_server_ts":81350}
    ]});
    let get = |a: &Value| matrix(&events, a, "$a", "$b");
    let window = get(&anchor).unwrap();
    assert_eq!(window["draftMs"], 800);
    assert_eq!(window["modulesMs"], 350);
    for (pointer, bad) in [
        ("/events/3/revision", json!(3)),
        ("/events/0/action", json!("unverified")),
        ("/events/1/origin_server_ts", json!(1500)),
        ("/root/event_id", json!("$other")),
        ("/approval/event_id", json!("$other")),
        ("/approval/origin_server_ts", json!(90000)),
        ("/request_event_id", json!("$draft")),
        ("/events/2", Value::Null),
    ] {
        let mut changed = anchor.clone();
        *changed.pointer_mut(pointer).unwrap() = bad;
        assert!(get(&changed).is_none(), "{pointer}");
    }
}

// @spec: timing/cohort
#[test]
fn one_project_one_sample_never_substitute_the_old_running_instances() {
    let mut b = Bundle::make().load().unwrap();
    let empty = timings(&b).unwrap();
    assert_eq!(empty["accepted"], 0);
    assert!(empty["p95UpperMs"].is_null());
    for (i, duration) in [500, 1000, 430_000, 15000, 7300].into_iter().enumerate() {
        assert!(timings(&b).unwrap()["p95UpperMs"].is_null());
        b.view["projects"][i]["newTask"] = json!({"run":format!("task-{i}"),"state":"released",
            "timing":{"delivery":{"upperMs":duration,"status":"bounded"}}});
    }
    let expected = timings(&b).unwrap();
    assert_eq!(expected["p95UpperMs"], 430_000);
    assert_eq!(expected["bounded"], 5);
    for state in ["rolled_back", "restored"] {
        b.view["projects"][2]["newTask"]["state"] = json!(state);
        assert_eq!(timings(&b).unwrap(), expected);
    }
    b.view["projects"][2]["newTask"]["timing"]["delivery"]["status"] = json!("reused");
    assert!(timings(&b).unwrap()["p95UpperMs"].is_null());
    b.view["projects"][2]["newTask"]["run"] = json!("task-1");
    assert!(timings(&b).is_err());
}

// @spec: timing/report
#[test]
fn private_offline_report_reopens_the_same_signed_snapshot_without_addresses() {
    let b = Bundle::make();
    let mut board = b.load().unwrap();
    let home = b.place.path();
    fs::create_dir(home.join("config")).unwrap();
    for key in ["workshop.pub", "runner.pub"] {
        fs::copy(home.join(key), home.join("config").join(key)).unwrap();
    }
    attach(&mut board).unwrap();
    let result = timings_report(home).unwrap();
    assert_eq!(result, board.view["timing"]);
    assert_eq!(result["projects"].as_array().unwrap().len(), 5);
    let text = result.to_string();
    for s in [
        "@",
        "http",
        "example.org",
        "worker",
        "signature",
        "user",
        "token",
        "sha256:",
    ] {
        assert!(!text.contains(s));
    }
    fs::write(b.folder().join("index.json"), b"{}").unwrap();
    assert!(timings_report(home).is_err());
}
