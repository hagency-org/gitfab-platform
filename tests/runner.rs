//! Bind each cross-process contract to its own negative and positive integration tests.
use std::process::Command;

fn suite(name: &str) {
    let run = Command::new("python3")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["-B", "tests/test_runner.py", name])
        .output()
        .unwrap();
    let result = String::from_utf8_lossy(&run.stderr);
    assert!(
        run.status.success() && !result.contains("Ran 0 tests"),
        "{result}"
    );
}

// @spec: runner/package
#[test]
fn linux_workshop_archive_has_the_required_acceptance_inputs() {
    python_checks("tests/test_linux_bundle.py", "LinuxBundle");
}

// @spec: runner/source
#[test]
fn reconstructs_only_verified_git_objects() {
    suite("Source");
}

// @spec: runner/test
#[test]
fn fails_closed_on_unbound_linux_result() {
    suite("Execution");
}

// @spec: runner/deploy
#[test]
fn pins_the_target_image_and_prior_deployment() {
    suite("Deploy");
}

// @spec: runner/queue
#[test]
fn handles_one_confirmed_version_per_assignment() {
    suite("Queue");
}

// @spec: runner/roles
#[test]
fn preserves_the_existing_project_contract() {
    suite("Roles");
}

// @spec: runner/secrets
#[test]
fn secrets_stay_on_their_nodes() {
    suite("Secrets");
}

// @spec: restore/target
#[test]
fn restored_only_after_verified_rollback() {
    let result = Command::new("python3")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["-B", "tests/test_recovery.py"])
        .output()
        .unwrap();
    let details = String::from_utf8_lossy(&result.stderr);
    assert!(
        result.status.success() && !details.contains("Ran 0 tests"),
        "{details}"
    );
}

// @spec: dispatch/transport
#[test]
fn reject_stale_or_duplicated_private_dispatches() {
    suite("Transfer");
}

// @spec: dispatch/review
#[test]
fn review_has_bound_test_results_and_rejects_other_changes() {
    suite("ReviewChannel");
}

fn promotion_suite(section: &str) {
    python_checks("tests/test_promotion.py", section);
}

fn python_checks(script: &str, section: &str) {
    let result = Command::new("python3")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["-B", script, section])
        .output()
        .unwrap();
    let details = String::from_utf8_lossy(&result.stderr);
    assert!(
        result.status.success() && !details.contains("Ran 0 tests"),
        "{details}"
    );
}

// @spec: promotion/runtime
#[test]
fn current_targets_must_match_the_verified_deployment_tail() {
    promotion_suite("Runtime");
}

// @spec: promotion/service
#[test]
fn incremental_http_operations_preserve_provenance_and_state() {
    promotion_suite("Service");
}

// @spec: promotion/tools
#[test]
fn cli_reports_are_bound_to_tag_ancestry_and_original_signed_rows() {
    promotion_suite("Tools");
}

// @spec: promotion/ledger
#[test]
fn upstream_ledger_preserves_approved_versions_and_rejects_partial_delivery() {
    python_checks("tests/test_ledger_input.py", "LedgerInput");
}

// @spec: browser-regression/collector
#[test]
fn ledger_browser_collector_requires_pinned_reports_and_original_signed_memory() {
    python_checks("tests/test_ledger_browser.py", "LedgerBrowser");
}

// @spec: monitoring/display
#[test]
fn status_widgets_distinguish_awaiting_work_from_observed_processing() {
    let test = Command::new("node")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .arg("tests/monitoring.cjs")
        .output()
        .unwrap();
    assert!(
        test.status.success(),
        "{}",
        String::from_utf8_lossy(&test.stderr)
    );
}

// @spec: access/capture
#[test]
fn workspace_summary_reads_both_members_without_sending_requests_to_agents() {
    let run = Command::new("python3")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .env("GITFAB_BIN", env!("CARGO_BIN_EXE_gitfab-platform"))
        .args([
            "-B",
            "-m",
            "unittest",
            "discover",
            "-s",
            "tests",
            "-p",
            "test_workspace.py",
            "-k",
            "test_space_access_counts_are_private_and_do_not_dispatch",
        ])
        .output()
        .unwrap();
    let result = String::from_utf8_lossy(&run.stderr);
    assert!(
        run.status.success() && result.contains("Ran 1 test") && !result.contains("skipped"),
        "{result}"
    );
}

// @spec: access/display
#[test]
fn the_delivery_page_never_promotes_access_to_workflow_authorization() {
    let test = Command::new("node")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .arg("tests/access.cjs")
        .output()
        .unwrap();
    assert!(
        test.status.success(),
        "{}",
        String::from_utf8_lossy(&test.stderr)
    );
}

fn compatibility(class: &str) {
    let result = Command::new("python3")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["-B", "tests/test_browser_matrix.py", class])
        .output()
        .unwrap();
    let details = String::from_utf8_lossy(&result.stderr);
    assert!(
        result.status.success() && details.contains("Ran 1 test"),
        "{details}"
    );
}

// @spec: compatibility/source
#[test]
fn compatibility_uses_only_local_resources_and_current_deployments() {
    compatibility("Source");
}

// @spec: compatibility/isolation
#[test]
fn compatibility_cannot_trigger_delivery_or_outlive_its_session() {
    compatibility("Isolation");
}

// @spec: compatibility/views
#[test]
fn compatibility_requires_each_view_and_rejects_overflow() {
    compatibility("Views");
    let result = Command::new("node")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["--check", "tests/browser_matrix.js"])
        .output()
        .unwrap();
    assert!(result.status.success());
}

// @spec: compatibility/report
#[test]
fn compatibility_does_not_accept_private_fields_or_claim_device_coverage() {
    compatibility("Report");
}

// @spec: compatibility/host
#[test]
fn compatibility_requires_isolated_host_samples() {
    compatibility("Host");
}

fn local_model(class: &str) {
    let report = Command::new("python3")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["-B", "tests/test_local_model.py", class])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&report.stderr);
    assert!(
        report.status.success() && stderr.contains("Ran 1 test"),
        "{stderr}"
    );
}

// @spec: local-model/pin
#[test]
fn local_weights_are_bound_to_the_verified_release() {
    local_model("Pin");
}

// @spec: local-model/config
#[test]
fn adapter_settings_reference_the_original_model() {
    local_model("Config");
}

// @spec: local-model/offline
#[test]
fn offline_probe_has_a_fixed_input_and_no_grants() {
    local_model("Offline");
}

// @spec: local-model/handoff
#[test]
fn reference_kit_can_be_checked_in_isolation() {
    local_model("Handoff");
}

// @spec: workspace/display
#[test]
fn monitoring_rejects_ambiguous_data_and_drops_live_claims_on_timeout() {
    let test = Command::new("node")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .arg("tests/workspace.cjs")
        .output()
        .unwrap();
    assert!(
        test.status.success(),
        "{}",
        String::from_utf8_lossy(&test.stderr)
    );
}

// @spec: workshop-progress/counts
#[test]
fn live_workshop_totals_never_substitute_for_archives() {
    let test = Command::new("node")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .arg("tests/workshop-progress.cjs")
        .output()
        .unwrap();
    assert!(
        test.status.success(),
        "{}",
        String::from_utf8_lossy(&test.stderr)
    );
}
