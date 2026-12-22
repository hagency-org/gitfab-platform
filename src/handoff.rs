//! Independent, versioned evidence links. A rollback must not invalidate a prior download.
use crate::{bundle, canonical, domain::Run, store::Store};
use anyhow::{Context, Result, ensure};
use gitfab_events::sign::Keyring;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub const FORMAT: &str = "gitfab.handoff.v1";

#[must_use]
pub fn key(run: &Run) -> String {
    format!("{}-v{}-index", run.id, run.version)
}

fn path(store: &Store, id: &str, revision: u32) -> Result<PathBuf> {
    ensure!(
        id.len() == 23 && id.starts_with("gf-") && id[3..].bytes().all(|b| b.is_ascii_hexdigit()),
        "bad run id"
    );
    Ok(store
        .home
        .join("archives")
        .join(format!("{id}-v{revision}.tar.gz")))
}

/// Verify that an index signs exactly the supplied archive and its report.
///
/// # Errors
/// Rejects untrusted keys, invalid archives, changed hashes and unrelated reports.
pub fn verify(index: &Value, keys: &Path, data: &[u8]) -> Result<Value> {
    verified_contents(index, keys, data).map(|(summary, _)| summary)
}

pub(crate) fn verified_contents(
    index: &Value,
    keys: &Path,
    data: &[u8],
) -> Result<(Value, bundle::Files)> {
    let mut ring = Keyring::default();
    ring.insert(
        "workshop",
        fs::read_to_string(keys.join("workshop.pub"))?.trim(),
    )?;
    ring.verify(index)?;
    let (report, files) = bundle::verified_contents(data, keys)?;
    ensure!(
        index["schema_version"] == FORMAT
            && index["report"] == report
            && index["bundle_digest"] == canonical::sha256(data),
        "archive differs from the signed index"
    );
    Ok((report, files))
}

/// Freeze a verified run revision and sign a portable index.
///
/// # Errors
/// Fails on missing evidence, bad signatures or inaccessible archive storage.
pub fn prepare(store: &Store, r: &Run) -> Result<Value> {
    let file = path(store, &r.id, r.version)?;
    fs::create_dir_all(file.parent().context("no archive folder")?)?;
    let keys = store.home.join("keys");
    if !file.exists() {
        let tmp = file.with_extension("part");
        // The writer lease excludes any other process writing an archive.
        if tmp.is_file() {
            fs::remove_file(&tmp)?;
        }
        let report = bundle::export(store, &r.id, &tmp)?;
        ensure!(
            report["stage"] == json!(r.stage) && store.run(&r.id)?.version == r.version,
            "task advanced"
        );
        fs::rename(tmp, &file)?;
    }
    let data = bundle::bytes(&file)?;
    let report = bundle::check(&data, &keys)?;
    ensure!(
        report["stage"] == json!(r.stage) && report["run"] == r.id,
        "wrong pinned revision"
    );
    let base = store.config.public_url.trim_end_matches('/');
    let index = json!({"schema_version":FORMAT,"report":report,
       "revision":r.version,"spec":r.spec.digest,"bundle_digest":canonical::sha256(&data),
       "audit":format!("{base}/?view=audit&run={}",r.id),
       "download":format!("{base}/api/bundle?run={}&revision={}",r.id,r.version),
       "pr":r.build.as_ref().context("no build")?.pr,
       "tests":r.build.as_ref().context("no tests")?.report,
       "release":r.release.as_ref().context("no release")?.url});
    store.sign_manifest(&index)
}

/// Return a previously acknowledged attachment, if present.
///
/// # Errors
/// Propagates database errors and rejects unreadable attachment metadata.
pub fn readback(store: &Store, id: &str, revision: u32) -> Result<Option<Value>> {
    let value = store.setting(&format!("{id}-v{revision}-index"))?;
    value.map(|s| Ok(serde_json::from_str(&s)?)).transpose()
}

/// Read a specific published revision and recheck it against the index.
///
/// # Errors
/// Rejects missing, changed or mismatched evidence and unverified attachments.
pub fn download(store: &Store, id: &str, revision: u32) -> Result<Vec<u8>> {
    let data = bundle::bytes(&path(store, id, revision)?)?;
    let receipt = readback(store, id, revision)?.context("unverified board attachment")?;
    let index = &receipt["index"];
    let report = verify(index, &store.home.join("keys"), &data)?;
    ensure!(
        index["revision"] == revision && report["run"] == id,
        "mismatched request"
    );
    Ok(data)
}

/// Check an on-disk attachment against a bundle and a trusted key directory.
///
/// # Errors
/// Propagates read, decoding and signature errors.
pub fn verify_files(index: &Path, keys: &Path, archive: &Path) -> Result<Value> {
    let value = serde_json::from_slice(&bundle::bytes(index)?)?;
    verify(&value, keys, &bundle::bytes(archive)?)
}

/// Check a signed, redacted room transcript against a separately verified handoff index.
///
/// # Errors
/// Returns an error on signature failure, a missing approved message, or a task mismatch.
pub fn verify_anchors(record: &Path, index: &Path, keys: &Path) -> Result<()> {
    let anchors: Value = serde_json::from_slice(&bundle::bytes(record)?)?;
    let ix: Value = serde_json::from_slice(&bundle::bytes(index)?)?;
    validate_anchors(&anchors, &ix, keys)
}

pub(crate) fn validate_anchors(anchors: &Value, ix: &Value, keys: &Path) -> Result<()> {
    let mut ring = Keyring::default();
    ring.insert(
        "workshop",
        fs::read_to_string(keys.join("workshop.pub"))?.trim(),
    )?;
    ring.verify(anchors)?;
    ring.verify(ix)?;
    let report = &ix["report"];
    ensure!(
        anchors["schema_version"] == "gitfab.anchors.v1"
            && ix["schema_version"] == FORMAT
            && anchors["bundle_digest"] == ix["bundle_digest"]
            && anchors["revision"] == ix["revision"]
            && anchors["spec"] == ix["spec"]
            && anchors["module_plan"] == report["module_plan"]
            && anchors["subtasks"] == report["subtasks"]
            && ["project", "mode", "run", "board_id"]
                .iter()
                .all(|k| anchors[*k] == report[*k]),
        "unrelated Matrix anchors"
    );
    let events = anchors["events"]
        .as_array()
        .context("missing Matrix observations")?;
    let mut seen = std::collections::BTreeSet::new();
    let mut prev = 0;
    for e in events {
        let n = e["revision"].as_u64().context("no observation revision")?;
        ensure!(
            n > prev
                && e["sender"] == anchors["coordinator"]
                && e["comment_id"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("cmt_")),
            "invalid observation order or sender"
        );
        prev = n;
    }
    for e in events
        .iter()
        .chain([&anchors["root"], &anchors["approval"]])
    {
        ensure!(
            e["origin_server_ts"].as_u64().is_some_and(|v| v > 0)
                && e["sender"].as_str().is_some_and(|s| s.starts_with('@'))
                && e["event_id"]
                    .as_str()
                    .is_some_and(|s| s.starts_with('$') && seen.insert(s)),
            "invalid or duplicated Matrix observation"
        );
    }
    ensure!(
        anchors["room"].as_str().is_some_and(|s| s.starts_with('!'))
            && anchors["root"]["sender"] == anchors["approval"]["sender"]
            && anchors["coordinator"] != anchors["approval"]["sender"]
            && events
                .iter()
                .any(|e| e["event_id"] == anchors["request_event_id"]),
        "missing approval binding"
    );
    Ok(())
}
