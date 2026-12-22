//! Trusted receipt checks. Only the runner's data, never an Agent's Rust or
//! JavaScript, is copied into this verifier's isolated Cargo project.
#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use std::fs;

    fn read() -> (Value, Value) {
        let data: Value = serde_json::from_slice(&fs::read("evidence.json").unwrap()).unwrap();
        (data["expected"].clone(), data["observed"].clone())
    }

    // @spec: delivery/binding
    #[test]
    fn approved_assignment() {
        let (expected, report) = read();
        let spec = &expected["spec"];
        assert_eq!(
            fs::read_to_string("milestones/delivery.md").unwrap(),
            spec["body"].as_str().unwrap()
        );
        assert_eq!(spec["approved_by"], expected["human"]);
        assert!(!spec["approval_event"].as_str().unwrap().is_empty());
        assert_eq!(report["sha"], expected["sha"]);
        assert_eq!(report["cases_digest"], expected["cases_digest"]);
        assert_eq!(report["spec_digest"], spec["digest"]);
        let agent = &report["agent"];
        assert_eq!(agent["role"], "implementer");
        let reply = &agent["room"];
        assert_eq!(reply["room"], expected["room"]);
        assert_eq!(reply["mxid"], expected["implementer"]);
        assert_eq!(reply["round"], expected["round"]);
        assert_eq!(reply["task_id"], expected["task_id"]);
        assert_eq!(reply["spec_digest"], spec["digest"]);
        assert_ne!(reply["request_event"], reply["reply_event"]);
        for field in ["request_event", "reply_event"] {
            assert!(reply[field].as_str().unwrap().starts_with('$'));
        }
    }

    // @spec: delivery/locked_tests
    #[test]
    fn passed_unit_tests() {
        let (_, report) = read();
        assert_eq!(report["machine"], "x86_64");
        assert_eq!(report["platform"], "linux/amd64");
        assert_eq!(report["exit_code"], 0);
        assert!(report["summaries"].as_array().unwrap().iter().any(|s| {
            let line = s.as_str().unwrap();
            line.contains("test result: ok.")
                && line.contains("0 failed")
                && line
                    .split_whitespace()
                    .nth(3)
                    .is_some_and(|n| n.parse::<usize>().unwrap_or_default() > 0)
        }));
    }

    // @spec: delivery/blackbox
    #[test]
    fn frozen_blackbox() {
        let (expected, report) = read();
        assert_eq!(report["image_platform"], "linux/amd64");
        assert!(
            report["tested_image"]
                .as_str()
                .unwrap()
                .starts_with("sha256:")
        );
        let cases = &report["blackbox"];
        assert_eq!(cases["ok"], true);
        let mut passed = 0;
        for section in cases["sections"].as_object().unwrap().values() {
            assert_eq!(section["failed"], json!([]));
            passed += section["passed"].as_u64().unwrap();
        }
        assert!(passed > 0);
        if expected["project"] == "DEMO-03" {
            assert_eq!(report["mdcheck_probe"]["ok"], true);
            assert_eq!(report["mdcheck_probe"]["image"], report["tested_image"]);
            assert_eq!(report["mdcheck_probe"]["sha"], report["sha"]);
        }
    }

    // @spec: delivery/scope
    #[test]
    fn ui_scope() {
        let (expected, report) = read();
        let slug = expected["project"]
            .as_str()
            .unwrap()
            .to_ascii_lowercase()
            .replace('-', "_");
        let required = [format!("ui/apps/{slug}.js"), format!("tests/{slug}.cjs")];
        let optional = [format!("src/apps/{slug}.rs"), format!("docs/{slug}.md")];
        let files = report["files"].as_object().unwrap();
        assert!(required.iter().all(|name| files.contains_key(name)));
        for (name, hash) in files {
            assert!(required.contains(name) || optional.contains(name));
            assert!(hash.as_str().unwrap().starts_with("sha256:"));
        }
        assert_ne!(report["files"][&required[0]], report["files"][&required[1]]);
    }

    // @spec: delivery/syntax
    #[test]
    fn checked_syntax() {
        let (_, report) = read();
        let checks = report["syntax"].as_object().unwrap();
        assert!(checks.len() >= 2);
        for (name, hash) in report["files"].as_object().unwrap() {
            if !name.ends_with(".md") {
                assert_eq!(checks[name]["exit"], 0);
                assert_eq!(checks[name]["digest"], *hash);
            }
        }
        assert_eq!(report["browser"], "pending");
    }
}
