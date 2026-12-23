const BIN: &str = env!("CARGO_BIN_EXE_demo01");

// @spec: increment/behavior
#[test]
fn compare_complete_sha() {
    let s = Service::start();
    for (expected, matches) in [(OTHER, false), (SHA, true), (&"a".repeat(40), false)] {
        let body = s.send("GET", &format!("/compare/{expected}"), "", 200);
        let compact = body.split_whitespace().collect::<String>();
        assert!(compact.contains(r#""version":"v3.8.5""#));
        assert!(compact.contains(&format!(r#""git_sha":"{SHA}""#)));
        assert!(compact.contains(&format!(r#""matches":{matches}"#)));
    }
}

// @spec: increment/limits
#[test]
fn reject_malformed_sha() {
    let s = Service::start();
    for token in [&SHA[..39], &format!("{OTHER}5"), &"z".repeat(40)] {
        let reply = s.send("GET", &format!("/compare/{token}"), "", 400);
        assert!(reply.contains("invalid_sha") && !reply.contains(token));
    }
    s.send("POST", &format!("/compare/{SHA}"), "", 405);
}
