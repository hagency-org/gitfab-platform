//! A constrained dashboard compiler for a private, loopback-only installation.
mod metrics;
mod plan;
mod studio;
use anyhow::{Context, Result, ensure};
use chrono::Utc;
pub use metrics::import;
use metrics::{MAX_AGE, Reading, Snapshot, Source};
use serde_json::{Value, json};
use std::path::Path;
pub use studio::{post, published};

fn risk(row: &Reading, now: i64, threshold: u32) -> (&'static str, Option<i64>) {
    let Some(data) = row.metrics.as_ref() else {
        return ("missing", None);
    };
    if row.reason.is_some() || now - data.success > MAX_AGE || now < data.success - 300 {
        return ("stale", None);
    }
    let Some(latest) = data.latest else {
        return ("empty", None);
    };
    let idle = (now - latest).max(0) / 86400;
    (
        if idle >= i64::from(threshold) {
            "stalled"
        } else {
            "active"
        },
        Some(idle),
    )
}

fn observations(
    snapshot: &Snapshot,
    sources: &[Source],
    now: i64,
    threshold: u32,
) -> Result<Value> {
    ensure!((1..=365).contains(&threshold), "invalid interval");
    let mut readings = vec![];
    for source in sources {
        let row = snapshot
            .items
            .iter()
            .find(|r| r.source == *source)
            .context("source scope changed")?;
        let (state, idle) = risk(row, now, threshold);
        let mut v = serde_json::to_value(row)?;
        v["state"] = json!(state);
        v["idle"] = json!(idle);
        readings.push(v);
    }
    Ok(
        json!({"now":now,"digest":snapshot.digest,"captured":snapshot.captured,"interval":snapshot.interval,
            "freshness":MAX_AGE,"items":readings}),
    )
}

/// Latest signed public data from the configured catalogue.
///
/// # Errors
/// Fails closed on an unapproved or unverifiable snapshot.
pub fn current(home: &Path) -> Result<Value> {
    let now = Utc::now().timestamp();
    let sources = metrics::approved(home)?;
    let snapshot = metrics::load(home, now)?;
    observations(&snapshot, &sources, now, 7)
}

#[cfg(test)]
mod tests;
