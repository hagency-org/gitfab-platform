//! The worker and its forge transport run offline in this suite.
use std::process::Command;

fn run_class(name: &str) {
    run_suite("tests/test_check_binding.py", name);
}

fn run_suite(script: &str, name: &str) {
    let output = Command::new("python3")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["-B", script, name])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success() && !stderr.contains("Ran 0 tests"),
        "{stderr}"
    );
}

// @spec: check-binding/github
#[test]
fn confirms_the_latest_matching_context_from_the_exact_pull() {
    run_class("Receipt");
}

// @spec: check-binding/lifecycle
#[test]
fn rechecks_before_a_review_and_before_publishing() {
    run_class("Lifecycle");
}

// @spec: check-binding/observe
#[test]
fn reads_only_matching_pr_and_complete_workflow_records() {
    run_class("Observation");
}

// @spec: check-binding/gitcode
#[test]
fn gitcode_needs_the_latest_delivery_run_on_the_exact_pr() {
    run_class("GitCodeObservation");
}

// @spec: check-binding/gate
#[test]
fn gitcode_verifies_the_run_before_each_independent_action() {
    run_class("GitCodeLifecycle");
}

// @spec: gitcode-linux/lifecycle
#[test]
fn checks_linux_and_gitcode_at_review_and_release() {
    run_suite("tests/test_independent_policy.py", "LinuxPin");
    run_suite("tests/test_independent_policy.py", "Independent");
    run_suite(
        "tests/test_runner.py",
        "Queue.test_linux_delivery_requires_the_exact_review_before_dispatch",
    );
}

// @spec: gitcode-linux/pull
#[test]
fn reads_the_exact_gitcode_pr_without_actions() {
    run_suite("tests/test_gitcode_linux.py", "-v");
}

// @spec: check-binding/diagnosis
#[test]
fn distinguishes_missing_gitcode_workflows_without_issuing_delivery_evidence() {
    run_class("GitCodeDiagnosis");
}

// @spec: check-binding/assets
#[test]
fn offline_gitcode_assets_must_match_independent_pins() {
    run_suite("tests/test_gitcode_assets.py", "GitCodeAssets");
}
