use sha2::{Digest, Sha256};
use std::process::{Command, Output};
fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_relnotes"))
        .env_clear()
        .args(["--version", "v1.0.0", "--date", "2026-11-12"])
        .args(args)
        .arg("tests/data/input.json")
        .output()
        .unwrap()
}
fn from(tag: &str) -> Vec<u8> {
    let old = run(&[]);
    assert!(old.status.success());
    assert_eq!(old.stdout, include_bytes!("data/expected.md"));
    let result = run(&["--from", tag]);
    if result.status.code() == Some(2)
        && String::from_utf8_lossy(&result.stderr).contains("unexpected argument")
    {
        panic!("GITFAB_BEFORE: no tag range");
    }
    assert!(result.status.success());
    result.stdout
}

// @spec: increment/behavior
#[test]
fn release_body_and_hash() {
    let text = include_str!("data/expected.md");
    for old in ["v0.9.9", "v0.7.1"] {
        let rendered = from(old);
        assert_eq!(rendered, from(old));
        let expected = text.replacen("\n\n", &format!("\n\nRange: {old}..v1.0.0\n\n"), 1);
        assert_eq!(rendered, expected.as_bytes());
        let digest = run(&["--from", old, "--digest"]);
        assert!(digest.status.success());
        assert_eq!(
            digest.stdout,
            format!("sha256:{}\n", hex::encode(Sha256::digest(&rendered))).as_bytes()
        );
    }
}

// @spec: increment/limits
#[test]
fn reject_ambiguous_tags() {
    assert!(String::from_utf8(from("v0.6.7"))
        .unwrap()
        .contains("Range: v0.6.7..v1.0.0"));
    for args in [
        vec!["--from", "v1.0.0"],
        vec!["--from", "v0.8"],
        vec!["--from", "v0.1.2\ninjection"],
        vec!["--from", "v0.1.2", "--from", "v0.1.3"],
    ] {
        let output = run(&args);
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
    }
}
