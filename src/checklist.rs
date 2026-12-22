//! Append-only operator annotations and evidence references for the workshop checklist.
//! A passing run never sets the operator's decision on a checklist item.
use crate::{
    domain::{Stage, validate_text},
    handoff, now_ms,
    store::Store,
};
use anyhow::{Context, Result, ensure};
use gitfab_events::sign::Keyring;
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
};

const FORM: &str = include_str!("../acceptance/worksheet.json");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Annotation {
    pub item: String,
    pub version: u32,
    pub result: String,
    pub note: String,
    pub key: String,
}

/// Save a single operator entry with optimistic locking and exact request replay.
///
/// # Errors
/// Unknown rows, bad status values, stale edits or conflicting operation keys are rejected.
pub fn save(store: &Store, entry: &Annotation) -> Result<Value> {
    let definition: Value = serde_json::from_str(FORM)?;
    let key = uuid::Uuid::parse_str(&entry.key)?.to_string();
    let is_field = definition["fields"]
        .as_array()
        .context("bad form")?
        .iter()
        .enumerate()
        .any(|(i, _)| entry.item == format!("info-{i}"));
    let is_row = definition["items"]
        .as_array()
        .context("no tests")?
        .iter()
        .any(|row| row["id"] == entry.item);
    ensure!(
        (is_field && entry.result.is_empty())
            || (is_row
                && definition["results"]
                    .as_array()
                    .context("no status")?
                    .iter()
                    .any(|state| *state == entry.result)),
        "unknown worksheet item or result"
    );
    if !entry.note.is_empty() {
        validate_text(&entry.note, 4096)?;
    }
    let mut db = store.conn()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let new = entry.version.checked_add(1).context("version overflow")?;
    let old: Option<(String, u32, String, String)> = tx
        .query_row(
            "SELECT item,version,outcome,note FROM checklist_log WHERE request=?1",
            [&key],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    if let Some((item, version, result, note)) = old {
        ensure!(
            item == entry.item && version == new && result == entry.result && note == entry.note,
            "operation conflict"
        );
        return Ok(json!({"version":version,"replayed":true}));
    }
    let latest: u32 = tx.query_row(
        "SELECT coalesce(max(version),0) FROM checklist_log WHERE item=?1",
        [&entry.item],
        |r| r.get(0),
    )?;
    ensure!(
        entry.version == latest,
        "worksheet changed, reload this row"
    );
    tx.execute("INSERT INTO checklist_log(item,version,request,outcome,note,recorded_ms) VALUES(?,?,?,?,?,?)",
        params![entry.item,new,key,entry.result,entry.note,now_ms()])?;
    tx.commit()?;
    drop(db);
    store.notify();
    Ok(json!({"version":new,"replayed":false}))
}

fn references(store: &Store) -> Result<Vec<Value>> {
    let mut found = HashSet::new();
    let mut links = Vec::new();
    let mut ring = Keyring::default();
    ring.insert(
        "workshop",
        fs::read_to_string(store.home.join("keys/workshop.pub"))?.trim(),
    )?;
    for r in store.runs()? {
        if !matches!(r.stage, Stage::Complete | Stage::RolledBack) || store.pending(&r.id)? {
            continue;
        }
        let kind = if r.stage == Stage::Complete {
            "delivery"
        } else {
            "rollback"
        };
        // Keep the newest run per origin. A local trial has no Matrix handoff and
        // must never displace a room delivery (or stand in for a missing one).
        if !found.insert((r.project.id.clone(), kind, r.input.matrix)) {
            continue;
        }
        let entry = handoff::readback(store, &r.id, r.version)?;
        let index = entry.as_ref().map(|e| &e["index"]);
        let verified = r.input.matrix
            && index.is_some_and(|v| {
                v["schema_version"] == handoff::FORMAT
                    && v["revision"] == r.version
                    && v["report"]["run"] == r.id
                    && v["report"]["stage"] == json!(r.stage)
                    && v["spec"] == r.spec.digest
                    && ring.verify(v).is_ok()
            });
        let result = if verified {
            index.map(|v| v["report"].clone())
        } else {
            None
        };
        let target = r.rollback.as_ref().or(r.deployment.as_ref());
        links.push(json!({"project":r.project.id,"title":r.project.title,"id":r.id,"stage":r.stage,"kind":kind,
            "matrix":r.input.matrix,"updated_ms":r.updated_ms,"mode":r.mode,"backend":r.project.backend,
            "repo":r.project.repo,"tag":target.map(|d|&d.tag),"sha":target.map(|d|&d.sha),
            "verified_index":verified,"spec":r.spec.digest,"tokens":r.tokens,"report":result}));
    }
    Ok(links)
}

/// Read the 60-line worksheet. Only signed index fields are counted as evidence links.
///
/// # Errors
/// Propagates failures to read the form, event store, key or index.
pub fn snapshot(store: &Store) -> Result<Value> {
    let mut sheet: Value = serde_json::from_str(FORM)?;
    let mut by_id: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    {
        let db = store.conn()?;
        let mut stmt=db.prepare("SELECT item,version,outcome,note,recorded_ms FROM checklist_log ORDER BY item,version DESC")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let entries = by_id.entry(row.get(0)?).or_default();
            entries.push(
                json!({"version":row.get::<_,u32>(1)?,"result":row.get::<_,String>(2)?,
                "note":row.get::<_,String>(3)?,"recorded":row.get::<_,i64>(4)?}),
            );
        }
    }
    sheet["edits"] = json!(by_id);
    sheet["links"] = json!(references(store)?);
    sheet["mode"] = json!(store.config.mode);
    Ok(sheet)
}
