//! Exercise the stdio service as a real child process with local Matrix and board peers.
use std::process::Command;

fn exercise(case: &str) {
    let result = Command::new("python3")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .env("GITFAB_BIN", env!("CARGO_BIN_EXE_gitfab-platform"))
        .args(["-B", "tests/test_matrix_mcp.py", case])
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&result.stderr);
    assert!(
        result.status.success() && !log.contains("Ran 0 tests"),
        "{log}"
    );
}

// @spec: matrix-mcp/space
#[test]
fn reads_live_counts_from_the_bound_matrix_space() {
    exercise("Inspector.test_space");
}

// @spec: matrix-mcp/review
#[test]
fn rechecks_the_private_review_route_without_changing_room_counts() {
    exercise("ReviewInspector.test_review_route");
}

// @spec: matrix-mcp/boundary
#[test]
fn exposes_no_arbitrary_targets_or_private_values() {
    exercise("Inspector.test_boundary");
    exercise("Inspector.test_profile_is_pinned");
}
