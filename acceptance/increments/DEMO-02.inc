use serde_json::{json, Value};
const BIN: &str = env!("CARGO_BIN_EXE_demo02");
fn view(s: &Service, mode: &str) -> Value {
    serde_json::from_str(&s.send("GET", &format!("/tasks/view/{mode}"), "", 200)).unwrap()
}

// @spec: increment/behavior
#[test]
fn count_before_filter() {
    let s = Service::start();
    for t in ["编码", "验收"] {
        s.send("POST", "/tasks", &json!({"title":t}).to_string(), 201);
    }
    for _ in 0..2 {
        s.send("POST", "/tasks/1/complete", "", 200);
    }
    let unchanged = s.send("GET", "/tasks", "", 200);
    let tasks: Vec<Value> = serde_json::from_str(&unchanged).unwrap();
    for (mode, expected) in [
        ("open", json!([tasks[1]])),
        ("done", json!([tasks[0]])),
        ("all", json!(tasks)),
    ] {
        let r = view(&s, mode);
        assert_eq!(r["items"], expected);
        assert_eq!(r["counts"], json!({"all":2,"open":1,"done":1}));
    }
    assert_eq!(s.send("GET", "/tasks", "", 200), unchanged);
}

// @spec: increment/limits
#[test]
fn never_change_on_filter() {
    let s = Service::start();
    let empty = json!({"items":[],"counts":{"all":0,"open":0,"done":0}});
    assert_eq!(view(&s, "done"), empty);
    let title = "测".repeat(200);
    s.send("POST", "/tasks", &json!({"title":title}).to_string(), 201);
    s.send("GET", "/tasks/view/missing", "", 400);
    assert_eq!(view(&s, "open")["items"][0]["title"], title);
    s.send("DELETE", "/tasks/1", "", 204);
    assert_eq!(view(&s, "all"), empty);
}
