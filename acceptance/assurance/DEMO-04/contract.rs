mod support;

#[test]
fn notes_bytes() {
    support::check("cli", 0, 1);
}

#[test]
fn notes_digest() {
    support::check("cli", 1, 1);
}
