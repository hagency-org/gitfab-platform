use std::process::Command;

pub fn check(section: &str, start: usize, count: usize) {
    let binary = env!(concat!("CARGO_BIN_EXE_", env!("CARGO_PKG_NAME")));
    // On a single CPU libtest prints "test name ... " before it runs the test.
    // A child inheriting stdout would splice JSON into that result line.
    let output = Command::new("python3")
        .args(["-I", "-B", "checks/native.py", binary, section])
        .arg(start.to_string())
        .arg(count.to_string())
        .output()
        .expect("start the GitFab checker");
    assert!(
        output.status.success(),
        "GitFab {section} check failed: {}\n{}{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
