//! Private, portable decision history. Every line links to a verified journal payload.
//! A recipient needs an independent key, workshop binding, task, project and terminal digest.

use super::{Store, modules};
use crate::{digest, is_digest, is_sha};
use anyhow::{Context, Result, ensure};
use gitfab_events::{
    canonical::{canonical, sha256},
    schema,
    sign::Keyring,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{fs, io::Read, path::Path};

const FORMAT: &str = "gitfab.decision.v1";
const MAX_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Clone, Serialize, Deserialize, clap::Args)]
#[serde(deny_unknown_fields)]
pub struct Pin {
    #[arg(long)]
    pub scope: String,
    #[arg(long)]
    pub task: String,
    #[arg(long)]
    pub project: String,
    #[arg(long)]
    pub tip: String,
}

#[derive(Default, Clone, clap::Args)]
pub struct Filter {
    #[arg(long)]
    pub through: Option<u32>,
    #[arg(long)]
    pub commit: Option<String>,
    #[arg(long)]
    pub module: Option<String>,
    #[arg(long)]
    pub spec: Option<String>,
    #[arg(long)]
    pub contributor: Option<String>,
}

impl Filter {
    fn matches(&self, row: &Value) -> bool {
        self.commit.as_ref().is_none_or(|v| row["commit"] == *v)
            && self
                .contributor
                .as_ref()
                .is_none_or(|v| row["contributor"] == *v)
            && self.spec.as_ref().is_none_or(|v| row["spec"] == *v)
            && self.module.as_ref().is_none_or(|v| {
                row["module"] == *v
                    || row["cards"]
                        .as_array()
                        .is_some_and(|items| items.contains(&json!(v)))
            })
    }
}

// Keep only user-facing decisions and references to the tool receipts. The original payload digest is always retained.
fn text(value: &Value) -> Value {
    let Some(value) = value.as_str() else {
        return Value::Null;
    };
    let lower = value.to_ascii_lowercase();
    if [
        "bearer ",
        "-----begin ",
        "ghp_",
        "github_pat_",
        "sk-",
        "password=",
        "access_token",
        "api_key",
        "private_key",
        "secret=",
        "token=",
        "authorization:",
        "://",
        "密码是",
        "密钥是",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
    {
        json!({"withheld":true, "digest":sha256(value.as_bytes())})
    } else {
        json!(value)
    }
}

fn tool(operation: &Value) -> Value {
    if let Some(evidence) = operation.get("browser_check") {
        let r = &evidence["receipt"];
        return json!({"name":"browser_check","sha":r["sha"],"image":r["image"],
            "report_digest":r["report"],"probe":r["probe"],"samples":r["samples"]});
    }
    let built = &operation["built"];
    let review = &operation["reviewed"];
    if !built.is_null() || !review.is_null() {
        let (name, result) = if built.is_null() {
            ("review", review)
        } else {
            ("build_and_test", built)
        };
        let agent = &result["agent"];
        return json!({
            "name":name, "sha":result["sha"], "report_digest":result["report_digest"],
            "tests_passed":result["tests_passed"], "checks":result["checks"],
            "platform_review":result["platform_review"], "verdict":result["verdict"],
            "role":agent["role"], "request":agent["prompt_digest"], "response":agent["response_digest"],
            "request_event":agent["room"]["request_event"], "reply_event":agent["room"]["reply_event"],
            "identity":agent["room"]["mxid"], "integration":result["integration"]
        });
    }
    for kind in ["released", "deployed", "reverted", "restored"] {
        let item = &operation[kind];
        if !item.is_null() {
            return json!({"name":kind, "sha":item["sha"], "archive":item["archive_digest"],
                "sbom":item["sbom_digest"], "receipt":item["receipt_id"], "healthy":item["healthy"]});
        }
    }
    if let Some(name) = operation["start"].as_str() {
        return json!({"name":name, "started":true});
    }
    Value::Null
}

fn explain(event: &Value, task: &Value, value: &Value, previous: &Value) -> Value {
    let state = &value["state"];
    let op = &value["operation"];
    let review = &op["reviewed"];
    let specification = &state["spec"];
    let card_names = [
        "card/behavior",
        "card/limits",
        "card/checks",
        "card/review",
        "card/delivery",
    ]
    .into_iter()
    .filter(|name| modules::matches(name, event, state))
    .collect::<Vec<_>>();
    let mut row = json!({
        "schema_version":FORMAT, "task":state["id"], "project":event["project"], "revision":state["version"],
        "event":event["event_id"], "timestamp":event["timestamp"], "source":event["output_digest"],
        "module":event["module"], "cards":card_names, "action":event["action"],
        "stage":state["stage"], "status":task["status"], "contributor":event["contributor"],
        "spec":event["spec"], "spec_revision":specification["revision"], "commit":state["build"]["sha"],
        "round":task["round"], "thread":state["input"]["root"], "tool":tool(op),
        "origin":task["request_id"], "before":previous["stage"], "baseline":state["project"]["baseline"]
    });
    if !value["fleet"].is_null() {
        row["compute"] = value["fleet"].clone();
    }
    if event["action"] == "task_created" || event["action"] == "spec_revised" {
        row["proposal"] = text(&specification["body"]);
        row["request"] = text(&state["input"]["request"]);
    }
    if !op["human"].is_null() {
        let human = &op["human"];
        row["human"] =
            json!({"action":human["op"],"approve":human["approve"], "note":text(&human["note"])});
    }
    if !op["built"].is_null() {
        let feedback = &previous["review"];
        let cause = (!feedback.is_null()).then(|| json!({
            "commit":feedback["sha"],"verdict":feedback["verdict"],"reason":text(&feedback["reason"]),
            "integration":feedback["integration"],"report_digest":feedback["report_digest"]
        }));
        row["why"] = json!({
            "request":text(&state["input"]["request"]), "approved_spec":text(&specification["body"]),
            "approval":{"human":specification["approved_by"],"event":specification["approval_event"]},
            "feedback":cause, "previous_commit":previous["build"]["sha"],
            "implementation":text(&op["built"]["agent"]["rationale"])
        });
    } else if !review.is_null() {
        row["reason"] = text(&review["reason"]);
    } else if !state["reason"].is_null() {
        row["reason"] = text(&state["reason"]);
    }
    row
}

impl Store {
    pub(super) fn decision_log(&self, events: &str, context: &str) -> Result<(String, Pin)> {
        let scope = self.setting("binding")?.context("missing scope")?;
        let key = self.key.as_ref().context("read-only session")?;
        let mut inputs = context.lines();
        let mut previous = Value::Null;
        let mut tip = scope.clone();
        let mut lines = String::new();
        let mut task = Value::Null;
        for line in events.lines() {
            let event: Value = serde_json::from_str(line)?;
            if event["schema_version"] == schema::TASK {
                task = event;
                continue;
            }
            if event["schema_version"] != schema::MEMORY {
                continue;
            }
            let value: Value = serde_json::from_str(inputs.next().context("missing source")?)?;
            ensure!(
                event["output_digest"] == digest(&value)?
                    && task["output_digest"] == event["output_digest"]
                    && task["actor_id"] == event["contributor"],
                "decision source mismatch"
            );
            let mut item = explain(&event, &task, &value, &previous);
            item["scope"] = json!(scope);
            item["previous"] = json!(tip);
            let record = canonical(&key.sign(&item, "keys/workshop.pub")?)?;
            tip = sha256(record.as_bytes());
            lines.push_str(&record);
            lines.push('\n');
            previous = value["state"].clone();
        }
        ensure!(
            inputs.next().is_none() && !lines.is_empty(),
            "incomplete decisions"
        );
        let pin = Pin {
            scope,
            tip,
            task: serde_json::from_value(previous["id"].clone())?,
            project: serde_json::from_value(previous["project"]["id"].clone())?,
        };
        Ok((lines, pin))
    }

    /// Search the exact Git projection, regenerating its expected contents from signed history.
    ///
    /// # Errors
    /// Returns an error for an uncommitted, missing, edited or invalid journal.
    pub fn decisions(&self, id: &str, filter: &Filter) -> Result<Value> {
        let (_, events, context) = self.verify(id)?;
        let (lines, pin) = self.decision_log(&events, &context)?;
        ensure!(
            self.git_matches(id, &events, &context)?
                && self.committed(id, "decisions.jsonl", &lines)?,
            "decision log not committed"
        );
        verify(&lines, &self.public_key, &pin, filter)
    }
}

fn verify(data: &str, public_key: &str, pin: &Pin, filter: &Filter) -> Result<Value> {
    ensure!(
        data.ends_with('\n')
            && !data.contains('\r')
            && is_digest(&pin.scope)
            && is_digest(&pin.tip)
            && filter.spec.as_deref().is_none_or(is_digest)
            && filter.commit.as_deref().is_none_or(is_sha),
        "invalid memory input"
    );
    let mut ring = Keyring::default();
    ring.insert("workshop", public_key.trim())?;
    let mut tip = pin.scope.clone();
    let mut records = vec![];
    let mut count = 0_u32;
    let mut through = 0;
    let mut checkpoint = pin.clone();
    for line in data.lines() {
        count = count.checked_add(1).context("too many decisions")?;
        let row: Value = serde_json::from_str(line)?;
        ensure!(
            canonical(&row)? == line
                && row["schema_version"] == FORMAT
                && row["scope"] == pin.scope
                && row["project"] == pin.project
                && row["task"] == pin.task
                && row["event"] == format!("{}-{count}-memory", pin.task)
                && row["revision"] == count
                && row["previous"] == tip
                && row["signature"]["public_key_ref"] == "keys/workshop.pub",
            "wrong decision or scope"
        );
        ring.verify(&row)?;
        tip = sha256(line.as_bytes());
        if count <= filter.through.unwrap_or(u32::MAX) {
            checkpoint.tip.clone_from(&tip);
            through = count;
            if filter.matches(&row) {
                records.push(row);
            }
        }
    }
    ensure!(
        tip == pin.tip && through > 0 && filter.through.is_none_or(|n| n == through),
        "incomplete memory or unsupported cutoff"
    );
    Ok(json!({"pin":checkpoint,"through":through,"records":records}))
}

/// Verify one private team history without access to the workshop, database or private keys.
///
/// # Errors
/// Rejects changes to history, the supplied scope, the end of the chain or the trust root.
pub fn replay(path: &Path, public_key: &str, pin: &Pin, filter: &Filter) -> Result<Value> {
    ensure!(
        path.symlink_metadata()?.is_file(),
        "expected a regular file"
    );
    let mut data = String::new();
    fs::File::open(path)?
        .take(MAX_BYTES + 1)
        .read_to_string(&mut data)?;
    ensure!(data.len() as u64 <= MAX_BYTES, "memory file too large");
    verify(&data, public_key, pin, filter)
}
