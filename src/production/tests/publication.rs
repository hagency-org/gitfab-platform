use std::process::Command;

fn prove(case: &str) {
    let output = Command::new("python3")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["-B", "tests/test_publication.py", case])
        .output()
        .unwrap();
    let diag = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success() && !diag.contains("Ran 0 tests"),
        "{diag}"
    );
}

// @spec: publication/pull
#[test]
fn restrict_prs_on_both_forges_including_rework() {
    prove("Pull");
}

// @spec: publication/release
#[test]
fn public_release_parameters_cannot_embed_room_content() {
    prove("Release");
}

// @spec: publication/handoff
#[test]
fn retain_the_authorized_report_in_the_signed_file_set() {
    prove("Handoff");
}

// @spec: publication/install
#[test]
fn verify_offline_before_running_the_pinned_candidate() {
    prove("Install");
}
