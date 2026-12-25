//! Bind collector behavior to the public service acceptance surface.
use std::process::Command;

fn run(name: &str) {
    let check = Command::new("python3")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["-B", "tests/test_project_metrics.py", name])
        .output()
        .unwrap();
    let details = String::from_utf8_lossy(&check.stderr);
    assert!(
        check.status.success() && !details.contains("Ran 0 tests"),
        "{details}"
    );
}

// @spec: observatory/collect
#[test]
fn separate_platform_counts() {
    run("Collect");
}

// @spec: observatory/growth
#[test]
fn first_contribution_and_history_rewrite() {
    run("Growth");
}

// @spec: observatory/freshness
#[test]
fn preserves_cursor_and_last_observation() {
    run("Freshness");
}

// @spec: observatory/cursor
#[test]
fn pointer_touch_and_key_navigation_share_the_same_reading() {
    let test = Command::new("node")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .arg("tests/chart.cjs")
        .output()
        .unwrap();
    assert!(
        test.status.success(),
        "{}",
        String::from_utf8_lossy(&test.stderr)
    );
}

// @spec: observatory/live
#[test]
fn published_checks_reject_stale_alarms_and_unrelated_requests() {
    let test = Command::new("node")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["--test", "tests/published.test.cjs"])
        .output()
        .unwrap();
    assert!(
        test.status.success(),
        "{}{}",
        String::from_utf8_lossy(&test.stdout),
        String::from_utf8_lossy(&test.stderr)
    );
}
