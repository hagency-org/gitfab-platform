use serde_json::{json, Value};
use std::process::Command;
fn run(files: &[&str], code: i32) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_ledger"))
        .env_clear()
        .args(["--keys", "tests/fixtures/keys", "--report", "audit"])
        .args(files.iter().map(|n| format!("tests/fixtures/{n}.jsonl")))
        .output()
        .unwrap();
    if output.status.code() == Some(2)
        && String::from_utf8_lossy(&output.stderr).contains("usage: ledger")
    {
        panic!("GITFAB_BEFORE: no audit mode");
    }
    assert_eq!(output.status.code(), Some(code));
    assert!(!String::from_utf8_lossy(&output.stdout).contains("@"));
    serde_json::from_slice(&output.stdout).unwrap()
}

// @spec: increment/behavior
#[test]
fn redacted_totals_across_dimensions() {
    for (name, events, duplicates) in [("valid", 4, 0), ("duplicate", 5, 1)] {
        let report = run(&[name], 0);
        assert_eq!(
            report,
            json!({"ok":true,"events":events,"duplicates":duplicates,"total":13,
            "dimensions":{"project":{"groups":1,"total":13},"module":{"groups":2,"total":13},
            "spec":{"groups":1,"total":13},"contributor":{"groups":2,"total":13}}})
        );
    }
}

// @spec: increment/limits
#[test]
fn errors_never_expose_partial_results() {
    let mut single = run(&["valid"], 0);
    single["events"] = json!(8);
    single["duplicates"] = json!(4);
    assert_eq!(single, run(&["valid", "valid"], 0));
    for (name, key, errors) in [
        (
            "conflict",
            "conflicts",
            json!([{"event_id":"m2","lines":[2,5]}]),
        ),
        (
            "tampered",
            "errors",
            json!([{"line":1,"code":"bad_signature"}]),
        ),
        ("float", "errors", json!([{"line":2,"code":"non_integer"}])),
    ] {
        let bad = run(&[name], 1);
        assert_eq!(bad["ok"], false);
        assert_eq!(bad[key], errors);
        assert!(bad.get("total").is_none() && bad.get("dimensions").is_none());
    }
}
