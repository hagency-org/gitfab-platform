use serde_json::{json, Value};
const BIN: &str = env!("CARGO_BIN_EXE_mdcheck");

// @spec: increment/behavior
#[test]
fn pins_review_to_revision() {
    let s = Service::start();
    for (commit, text, errors) in [
        (SHA, "# 规范\n[无效]()\n", 1),
        (OTHER, "# 规范\n[有效](PRD.md)\n", 0),
    ] {
        let path = "docs/规范.md";
        let actual: Value = serde_json::from_str(&s.send(
            "POST",
            "/review",
            &json!({"text":text,"path":path,"commit":commit}).to_string(),
            200,
        ))
        .unwrap();
        let report: Value = serde_json::from_str(&s.send("POST", "/check", text, 200)).unwrap();
        assert_eq!(actual, json!({"path":path,"commit":commit,"report":report}));
        assert_eq!(actual["report"]["summary"]["error"], errors);
        if errors == 1 {
            assert_eq!(actual["report"]["findings"][0]["line"], 2);
        }
    }
}

// @spec: increment/limits
#[test]
fn reject_unknown_sources() {
    let s = Service::start();
    for path in ["/file.md", "docs/../file.md", "..\\file.md", "tool.rs"] {
        s.send(
            "POST",
            "/review",
            &json!({"text":"# ok","path":path,"commit":SHA}).to_string(),
            400,
        );
    }
    s.send(
        "POST",
        "/review",
        &json!({"path":"doc.md","commit":"abc","text":"x"}).to_string(),
        400,
    );
    s.send("POST", "/review", "{}", 400);
}
