//! Transport profiles for one signed application event. An envelope grants no authority.

use super::{Context, EVENT, Event, Result, Value, bail, canonical, digest, ensure, json};

pub(super) fn wrap(kind: &str, event: &Value) -> Result<Value> {
    let e: Event = serde_json::from_value(canonical::payload(event))?;
    ensure!(
        e.schema_version == EVENT && event["signature"].is_object(),
        "unsigned or unsupported event"
    );
    let hash = digest(event)?;
    let actor = format!("urn:gitfab:actor:{}", digest(&e.actor)?);
    let id = format!("urn:gitfab:event:{hash}");
    Ok(match kind {
        "matrix" => {
            json!({"msgtype":"m.notice","body":format!("GitFab · {} · {}",e.project,e.kind()?),
            "org.gitfab.event":event,"org.gitfab.digest":hash})
        }
        "kind111" => json!({"kind":111,"id":hash,"author":e.actor,
            "content":canonical::canonical(event)?,"schema":"gitfab.kind111.v1"}),
        "activity" => json!({"@context":"https://www.w3.org/ns/activitystreams",
            "type":"Create","id":id,"actor":actor,
            "object":{"id":format!("{id}:object"),"type":"Note","attributedTo":actor,
            "mediaType":"application/json","content":canonical::canonical(event)?}}),
        _ => bail!("unknown event transport"),
    })
}

pub(super) fn unwrap(raw: &Value) -> Result<Value> {
    let (kind, event) = if raw["msgtype"] == "m.notice" {
        ("matrix", raw["org.gitfab.event"].clone())
    } else if raw["kind"] == 111 {
        (
            "kind111",
            serde_json::from_str(raw["content"].as_str().context("missing event")?)?,
        )
    } else if raw["type"] == "Create" {
        (
            "activity",
            serde_json::from_str(raw["object"]["content"].as_str().context("missing note")?)?,
        )
    } else {
        bail!("unsupported structured event")
    };
    ensure!(wrap(kind, &event)? == *raw, "transport context mismatch");
    Ok(event)
}
