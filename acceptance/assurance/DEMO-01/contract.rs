mod support;

#[test]
fn reject_invalid_config() {
    support::check("startup", 0, 3);
}

#[test]
fn serve_release() {
    support::check("http", 0, 4);
}
