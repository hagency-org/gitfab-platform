//! A single-owner in-memory task list. Request order defines the ID sequence.
mod runtime;
use chrono::{DateTime, SecondsFormat, Utc};
use runtime::{Reply, missing};
use serde_json::{Value, json};
use std::{collections::BTreeMap, process::ExitCode, time::SystemTime};

#[derive(Default)]
struct Tasks {
    last_id: u64,
    values: BTreeMap<u64, Value>,
}
impl Tasks {
    fn create(&mut self, body: &[u8]) -> Reply {
        let Ok(value) = serde_json::from_slice::<Value>(body) else {
            return (400, json!({"error":"invalid_json"}));
        };
        let Some(title) = value.get("title").and_then(Value::as_str).map(str::trim) else {
            return (400, json!({"error":"invalid_json"}));
        };
        if title.is_empty() {
            return (400, json!({"error":"title_empty"}));
        }
        if title.chars().count() > 200 {
            return (400, json!({"error":"title_too_long"}));
        }
        let Some(id) = self.last_id.checked_add(1) else {
            return (507, json!({"error":"capacity"}));
        };
        self.last_id = id;
        let created =
            DateTime::<Utc>::from(SystemTime::now()).to_rfc3339_opts(SecondsFormat::Millis, true);
        let task = json!({"id":id,"title":title,"completed":false,"created_at":created});
        self.values.insert(id, task.clone());
        (201, task)
    }
    fn api(&mut self, method: &str, path: &str, body: &[u8]) -> Reply {
        match (method, path) {
            ("GET", "/tasks") => {
                return (200, Value::Array(self.values.values().cloned().collect()));
            }
            ("POST", "/tasks") => return self.create(body),
            _ => {}
        }
        let Some(suffix) = path.strip_prefix("/tasks/") else {
            return missing();
        };
        let (item, complete) = match suffix.strip_suffix("/complete") {
            Some(id) => (id, true),
            None => (suffix, false),
        };
        if !item.bytes().all(|b| b.is_ascii_digit()) {
            return missing();
        }
        let Ok(id) = item.parse::<u64>() else {
            return missing();
        };
        let Some(task) = self.values.get_mut(&id) else {
            return missing();
        };
        match (method, complete) {
            ("GET", false) => (200, task.clone()),
            ("POST", true) => {
                task["completed"] = Value::Bool(true);
                (200, task.clone())
            }
            ("DELETE", false) => {
                self.values.remove(&id);
                (204, Value::Null)
            }
            _ => missing(),
        }
    }
}
fn main() -> ExitCode {
    let mut tasks = Tasks::default();
    runtime::serve(65536, move |method, path, body| {
        tasks.api(method, path, body)
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    // @spec: behavior/create_complete_delete
    #[test]
    fn create_complete_delete() {
        let mut tasks = Tasks::default();
        let (status, first) = tasks.create(br#"{"title":"  Work  "}"#);
        assert_eq!(status, 201);
        assert_eq!(first["title"], "Work");
        assert!(first["created_at"].as_str().unwrap().ends_with('Z'));
        let done = tasks.api("POST", "/tasks/1/complete", b"");
        assert_eq!(done.1["completed"], true);
        assert_eq!(done, tasks.api("POST", "/tasks/1/complete", b""));
        assert_eq!(tasks.api("DELETE", "/tasks/1", b"").0, 204);
        assert_eq!(tasks.api("GET", "/tasks/1", b"").0, 404);
        assert_eq!(tasks.create(br#"{"title":"next"}"#).1["id"], 2);
    }
    // @spec: behavior/malformed_inputs_do_not_create
    #[test]
    fn malformed_inputs_do_not_create() {
        let mut tasks = Tasks::default();
        for body in [
            "",
            "42",
            "{",
            "null",
            "[]",
            r#"{"title":2}"#,
            r#"{"title":" "}"#,
        ] {
            assert_eq!(tasks.create(body.as_bytes()).0, 400);
        }
        for path in [
            "/tasks/0",
            "/tasks/+1",
            "/tasks/99999",
            "/tasks/a",
            "/tasks/1/",
        ] {
            assert_eq!(tasks.api("GET", path, b""), missing());
        }
        assert_eq!(tasks.api("GET", "/tasks", b""), (200, json!([])))
    }
    // @spec: behavior/title_uses_scalar_length
    #[test]
    fn title_uses_scalar_length() {
        let mut tasks = Tasks::default();
        let create = |n| json!({"title":"字".repeat(n)}).to_string();
        assert_eq!(tasks.create(create(201).as_bytes()).0, 400);
        assert_eq!(tasks.create(create(200).as_bytes()).0, 201);
    }
}
