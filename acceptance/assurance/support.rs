use std::process::Command;

pub fn check(section: &str, start: usize, count: usize) {
    let binary = env!(concat!("CARGO_BIN_EXE_", env!("CARGO_PKG_NAME")));
    let result = Command::new("python3")
        .args(["-I", "-B", "checks/native.py", binary, section])
        .arg(start.to_string())
        .arg(count.to_string())
        .status()
        .expect("start the GitFab checker");
    assert!(result.success(), "GitFab {section} check failed: {result}");
}
