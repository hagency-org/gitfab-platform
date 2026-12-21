mod support;

#[test]
fn file_diagnostics() {
    support::check("cli", 0, 7);
}

#[test]
fn stdin_diagnostics() {
    support::check("cli", 7, 1);
}
