//! Measurements only consume authenticated production cases. The Matrix server
//! and the coordinator each provide an interval on one clock. Never subtract a
//! Linux timestamp from a desktop or Matrix timestamp, even when they look close.
use super::{Board, Context, Path, Result, Value, json, promotion, proof};
use crate::domain::Run;
use chrono::DateTime;

fn time(e: &Value) -> Option<i64> {
    Some(
        DateTime::parse_from_rfc3339(e["timestamp"].as_str()?)
            .ok()?
            .timestamp_millis(),
    )
}

fn first<'a>(events: &'a [Value], action: &str) -> Option<(usize, &'a Value)> {
    events
        .iter()
        .enumerate()
        .find(|(_, e)| e["action"] == action)
}

fn workflow(events: &[Value], probe: &Value, tag: &str, sha: &str) -> Value {
    let failed = |reason: &str| json!({"status":reason});
    let (Some((start, _)), Some((issued, _)), Some((ready, _))) = (
        first(events, "release"),
        first(events, "release_issued"),
        first(events, "deployed"),
    ) else {
        return failed("incomplete");
    };
    if !(start < issued && issued < ready) {
        return failed("order");
    }
    // Include all delays from the first release attempt to the original health
    // receipt. A later rollback or restore must never shorten the observation.
    let Some(ts) = events[start..=ready]
        .iter()
        .map(time)
        .collect::<Option<Vec<_>>>()
    else {
        return failed("clock");
    };
    if ts[0] <= 0 || ts.windows(2).any(|w| w[0] > w[1]) {
        return failed("clock");
    }
    let end = ts[ready - start];
    let mut result = json!({"issuedToReceiptMs":end-ts[issued-start],"firstReleaseRevision":start+1,
        "issuedRevision":issued+1,"receiptRevision":ready+1});
    let status = if probe.is_null() {
        "missing"
    } else if probe["schema"] != "gitfab.tag-probe.v1"
        || probe["tag"] != tag
        || probe["sha"] != sha
        || probe["after"] != "matching"
    {
        "mismatch"
    } else if probe["before"] == "matching" {
        "reused"
    } else if probe["before"] == "absent" {
        result["upperMs"] = json!(end - ts[0]);
        "bounded"
    } else {
        "mismatch"
    };
    result["status"] = json!(status);
    result
}

fn matrix(events: &[Value], anchors: &Value, root: &str, approval: &str) -> Option<Value> {
    let timestamp = |v: &Value| v["origin_server_ts"].as_i64().filter(|n| *n > 0);
    let matches = |v: &Value, s: &str| v["event_id"] == s && s.starts_with('$');
    if !matches(&anchors["root"], root) || !matches(&anchors["approval"], approval) {
        return None;
    }
    let start = timestamp(&anchors["root"])?;
    let confirmed = timestamp(&anchors["approval"])?;
    let (i, _) = first(events, "spec_approved")?;
    if events.first()?["action"] != "task_created" || i == 0 {
        return None;
    }
    let published = anchors["events"].as_array()?.get(..=i)?;
    let mut previous = start;
    for (n, e) in published.iter().enumerate() {
        let at = timestamp(e)?;
        if e["revision"].as_u64()? != u64::try_from(n + 1).ok()?
            || e["action"] != events[n]["action"]
            || at < previous
            || (n < i && at > confirmed)
        {
            return None;
        }
        previous = at;
    }
    // The observed approval must address the latest, independently read draft.
    let draft = published[..i]
        .iter()
        .rev()
        .find(|e| matches!(e["action"].as_str(), Some("task_created" | "spec_revised")))?;
    if anchors["request_event_id"].as_str()? != draft["event_id"].as_str()? || confirmed > previous
    {
        return None;
    }
    Some(
        json!({"status":"observed","draftMs":timestamp(published.first()?)?-start,
        "modulesMs":previous-confirmed,"planRevision":i+1}),
    )
}

pub(super) fn observe(r: &Run, memory: &[u8], link: &Value, anchors: &Value) -> Result<Value> {
    // The caller validates the complete signed archive and handoff before
    // passing this exact slice of its original, ordered memory rows.
    let events = std::str::from_utf8(memory)?
        .lines()
        .map(serde_json::from_str)
        .collect::<serde_json::Result<Vec<Value>>>()?;
    let release = r.release.as_ref().context("release missing")?;
    let connected = events.len() == r.version as usize
        && events.iter().enumerate().all(|(index, e)| {
            e["schema_version"] == gitfab_events::schema::MEMORY
                && e["task_id"] == r.id
                && e["event_id"] == format!("{}-{}-memory", r.id, index + 1)
        });
    let anchor = if connected
        && anchors["run"] == r.id
        && anchors["spec"] == r.spec.digest
        && anchors["revision"] == r.version
        && r.module_plan.is_some()
    {
        r.spec
            .approval_event
            .as_deref()
            .and_then(|approval| matrix(&events, anchors, &r.input.root, approval))
    } else {
        None
    };
    let deploy = if connected {
        workflow(&events, &link["tagProbe"], &release.tag, &release.sha)
    } else {
        json!({"status":"mismatch"})
    };
    Ok(
        json!({"matrix":anchor.unwrap_or_else(||json!({"status":"unavailable"})), "delivery":deploy}),
    )
}

fn timings(board: &Board) -> Result<Value> {
    use std::collections::BTreeSet;
    let projects = board.view["projects"].as_array().context("no projects")?;
    anyhow::ensure!(projects.len() == 5, "expected five projects");
    let mut times = vec![];
    let mut rows = vec![];
    let mut runs = BTreeSet::new();
    for (i, p) in projects.iter().enumerate() {
        let id = format!("DEMO-0{}", i + 1);
        anyhow::ensure!(p["id"] == id, "unordered or duplicate project");
        let n = &p["newTask"];
        if n.is_null() {
            rows.push(json!({"project":id,"status":"pending"}));
            continue;
        }
        anyhow::ensure!(
            runs.insert(n["run"].as_str().context("no run reference")?),
            "duplicate verified task"
        );
        let row = &n["timing"];
        if row["delivery"]["status"] == "bounded"
            && let Some(ms) = row["delivery"]["upperMs"].as_u64()
        {
            times.push(ms);
        }
        rows.push(
            json!({"project":id,"status":"accepted","delivery":row["delivery"],
            "matrix":row["matrix"],"evidence":n["digest"]}),
        );
    }
    times.sort_unstable();
    let n = times.len();
    let p95 = if n == 5 {
        Some(times[(95 * n).div_ceil(100) - 1])
    } else {
        None
    };
    Ok(
        json!({"schema":"gitfab.timing.v1","accepted":runs.len(),"required":5,"bounded":n,
        "p95UpperMs":p95,"method":"nearest_rank","interval":"first_release_start_to_first_health_receipt",
        "scope":"one_initial_delivery_per_project","projects":rows}),
    )
}

pub(super) fn attach(board: &mut Board) -> Result<()> {
    board.view["timing"] = timings(board)?;
    Ok(())
}

/// Re-verify private evidence offline using the same readers as the portal.
///
/// # Errors
/// Fails if the signed snapshot or any previously accepted evidence is invalid.
pub fn timings_report(home: &Path) -> Result<Value> {
    let mut board = proof::load(&home.join("board"), &home.join("config"))?;
    promotion::load(home, &mut board)?;
    timings(&board)
}

#[cfg(test)]
mod tests;
