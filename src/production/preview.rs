//! Pure offline assembly. Preview never constructs a Run, decision, grant or approval.
use crate::{
    Project,
    bridge::agents::envelope,
    domain::validate_text,
    is_digest, is_sha,
    orders::{Agents, Order, is_ui},
};
use anyhow::{Context, Result, ensure};
use gitfab_events::canonical::sha256;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Preview {
    project: Project,
    request: String,
    instructions: String,
    current: BTreeMap<String, String>,
    scaffold: BTreeMap<String, String>,
    prd: String,
}

impl Preview {
    fn check(&self) -> Result<()> {
        let p = &self.project;
        ensure!(
            is_sha(&p.baseline)
                && is_digest(&p.tests_digest)
                && matches!(p.backend.as_str(), "github" | "gitcode")
                && p.prd_digest == sha256(self.prd.as_bytes())
                && self.current.contains_key("src/main.rs")
                && self.scaffold.contains_key("Cargo.toml")
                && !is_ui(&self.request),
            "expected a pinned service request"
        );
        for value in [&p.repo, &p.branch, &p.title] {
            validate_text(value, 255)?;
            ensure!(!value.contains(['\n', '\r']), "unexpected line break");
        }
        validate_text(&self.instructions, 6000)?;
        p.production
            .as_ref()
            .context("production profile required")?
            .validate_for(p)
    }
}

fn draft(p: &Project, request: &str) -> Result<(String, Order)> {
    ensure!(!is_ui(request), "service requests only");
    let order = Order {
        ui: false,
        review_room: None,
        agents: Agents {
            implementer: "〈待授权的实现角色〉".into(),
            reviewer: "〈待授权的审查角色〉".into(),
        },
    };
    let body = order.render(p, "〈待接收的房间需求〉", request)?;
    validate_text(&body, crate::domain::PRODUCTION_SPEC_BYTES)?;
    Ok((body, order))
}

pub(crate) fn check(p: &Project, record: &Value) -> Result<Vec<super::modules::Module>> {
    let request = record["request"]
        .as_str()
        .context("preview request absent")?;
    let (body, order) = draft(p, request)?;
    ensure!(
        record.as_object().is_some_and(|o| o.len() == 9)
            && record["schema"] == "gitfab.preview.v1"
            && record["mode"] == "preview"
            && record["project"] == p.id
            && record["baseline"] == p.baseline
            && record["body"] == body
            && record["draft_digest"] == sha256(body.as_bytes()),
        "draft mismatch"
    );
    let sizes = &record["estimated_bytes"];
    ensure!(
        sizes.as_object().is_some_and(|v| v.len() == 3),
        "unexpected estimates"
    );
    let mut remaining = u64::MAX;
    for (key, limit) in [("rpc", 46_000_u64), ("text", 48_000), ("event", 58_000)] {
        let n = sizes[key].as_u64().context("missing size measurement")?;
        ensure!(
            n > body.len() as u64 && n <= limit,
            "unsupported payload size"
        );
        remaining = remaining.min(limit - n);
    }
    ensure!(
        record["remaining_bytes"] == remaining,
        "incorrect residual size"
    );
    // Expose draft criteria only. Never expose a task ID or a decision in the preview.
    Ok(super::modules::Plan::from_spec(p, &order.agents, &body, "preview", 1, "preview")?.items)
}

/// Estimate the initial payload with explicit placeholders and the same serializers as dispatch.
///
/// # Errors
/// Rejects mismatched inputs or a draft that would be too large to dispatch.
pub fn preview(raw: &[u8]) -> Result<Value> {
    ensure!(raw.len() <= 128_000, "oversized preview");
    let d: Preview = serde_json::from_slice(raw)?;
    d.check()?;
    let p = &d.project;
    let (body, order) = draft(p, &d.request)?;
    let data = json!({"spec":{"body":body,"revision":1,"digest":"preview","expires_ms":0,
            "approved_by":null,"approval_event":null},"project":p,"round":0,
        "prd":d.prd,"current":d.current,"scaffold":d.scaffold,"feedback":null,"previous_tests":null});
    let rpc = serde_json::to_vec(&json!({"instructions":d.instructions,"context":data}))?;
    ensure!(
        rpc.len() <= 46_000,
        "initial packet exceeds worker capacity"
    );
    let mut ticket = json!({"task_id":"preview","role":"implementer","round":0,
         "spec_digest":"preview","revision":1,"attempt":0});
    let plan = super::modules::Plan::from_spec(p, &order.agents, &body, "preview", 1, "preview")?;
    let instructions = plan.annotate("implementer", &mut ticket, &d.instructions)?;
    let event = envelope(
        &p.id,
        "implementer",
        &order.agents.implementer,
        &instructions,
        &data,
        &ticket,
    )?;
    let event_size = serde_json::to_vec(&event)?.len();
    let text_size = event["body"].as_str().context("not a text message")?.len();
    Ok(
        json!({"schema":"gitfab.preview.v1","mode":"preview","project":p.id,
        "baseline":p.baseline,"request":d.request,"body":body,"draft_digest":sha256(body.as_bytes()),
        "estimated_bytes":{"rpc":rpc.len(),"text":text_size,"event":event_size},
        "remaining_bytes":(46_000-rpc.len()).min(48_000-text_size).min(58_000-event_size)}),
    )
}
