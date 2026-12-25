//! Independent observations of the Space are not approvals and cannot change the signed board.
use super::{Board, proof};
use crate::{bridge::access, is_digest, now_ms};
use anyhow::{Context, Result, ensure};
use gitfab_events::sign::{Key, Keyring};
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};

const LIMIT: u64 = 8192;
const KEY: &str = "access";
const KIND: &str = "gitfab.access-receipt.v1";

fn limited(reader: impl Read) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    reader.take(LIMIT + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= LIMIT, "oversized access record");
    Ok(data)
}
fn read(path: &Path) -> Result<Vec<u8>> {
    ensure!(
        path.symlink_metadata()?.is_file(),
        "expected a regular file"
    );
    limited(fs::File::open(path)?)
}
fn stamp(v: &Value) -> Result<i64> {
    v["at"].as_i64().context("missing observation time")
}

struct Observation {
    at: i64,
    digest: String,
    public: Value,
}

pub(super) struct Feed {
    file: PathBuf,
    keys: Keyring,
    seen: Mutex<Option<(i64, String)>>,
}

impl Feed {
    pub(super) fn open(home: &Path, board: &Board) -> Result<Option<Self>> {
        let trust = home.join("config");
        let path = trust.join("access.pub");
        if !path.try_exists()? && !path.is_symlink() {
            return Ok(None);
        }
        let key = String::from_utf8(read(&path)?)?;
        let mut keys = Keyring::default();
        keys.insert(KEY, key.trim())?;
        for item in fs::read_dir(trust)? {
            let path = item?.path();
            if path.extension().is_some_and(|ext| ext == "pub")
                && path.file_name().is_some_and(|name| name != "access.pub")
            {
                ensure!(
                    String::from_utf8(read(&path)?)?.trim() != key.trim(),
                    "access key must be independent"
                );
            }
        }
        let id = board.view["signature"]
            .as_str()
            .filter(|s| is_digest(s))
            .context("missing board digest")?;
        ensure!(board.scope.is_some(), "no verified Space on this board");
        Ok(Some(Self {
            file: home.join(format!("access-{}.json", &id[7..])),
            keys,
            seen: Mutex::default(),
        }))
    }

    #[cfg(test)]
    pub(super) fn path(&self) -> &Path {
        &self.file
    }

    fn verify(&self, board: &Board, value: &Value, now: i64) -> Result<Observation> {
        ensure!(
            value["schema_version"] == KIND
                && value["board"] == board.view["signature"]
                && value["signature"]["key_id"] == KEY
                && value["signature"]["public_key_ref"] == "config/access.pub",
            "wrong access source"
        );
        self.keys.verify(value)?;
        let scope = board.scope.as_deref().context("no Space")?;
        let data = access::redact(&board.view, scope, value["reading"].clone(), now)?;
        let at = stamp(&data)?;
        ensure!(
            at > board.view["access"]["at"].as_i64().unwrap_or(0),
            "access reading predates the board reading"
        );
        let digest = value["signature"]["payload_digest"]
            .as_str()
            .context("missing digest")?
            .to_owned();
        let public = json!({"state":"verified","board":board.view["signature"],"digest":digest,"access":data});
        Ok(Observation { at, digest, public })
    }

    fn latest(&self, board: &Board) -> Result<Value> {
        let mut seen = self
            .seen
            .lock()
            .map_err(|_| anyhow::anyhow!("access check interrupted"))?;
        let record = self.verify(
            board,
            &serde_json::from_slice(&read(&self.file)?)?,
            now_ms(),
        )?;
        if let Some((at, digest)) = &*seen {
            ensure!(
                record.at > *at || (record.at == *at && record.digest == *digest),
                "access time went backwards"
            );
        }
        *seen = Some((record.at, record.digest));
        Ok(record.public)
    }

    pub(super) fn attach(&self, board: &Board, result: &mut Value) {
        result["accessUpdate"] = self
            .latest(board)
            .unwrap_or_else(|_| json!({"state":"unavailable"}));
    }
}

pub(super) fn save(home: &Path, board: &Board, key: &Key, raw: &Value) -> Result<Value> {
    let feed = Feed::open(home, board)?.context("pin the Space observer public key first")?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(home.join("access.lock"))?;
    fs2::FileExt::lock_exclusive(&lock)?;
    let now = now_ms();
    let scope = board.scope.as_deref().context("missing scope")?;
    // Never offer this signing key as an oracle for free-form JSON.
    let at = stamp(raw)?;
    ensure!(
        at <= now + 60_000,
        "observation is ahead of the local clock"
    );
    ensure!(at >= now - 300_000, "expired observation");
    access::redact(&board.view, scope, raw.clone(), now)?;
    let signed = key.sign(
        &json!({"schema_version":KIND,"board":board.view["signature"],"reading":raw}),
        "config/access.pub",
    )?;
    let next = feed.verify(board, &signed, now)?;
    if feed.file.try_exists()? || feed.file.is_symlink() {
        let last = feed.verify(board, &serde_json::from_slice(&read(&feed.file)?)?, now)?;
        if next.digest == last.digest {
            return Ok(last.public);
        }
        ensure!(next.at > last.at, "outdated access observation");
    }
    let mut temp = tempfile::NamedTempFile::new_in(home)?;
    temp.write_all(&serde_json::to_vec(&signed)?)?;
    temp.as_file().sync_all()?;
    temp.persist(&feed.file)?;
    fs::File::open(home)?.sync_all()?;
    Ok(next.public)
}

/// Independently attest one recent local `gitfab-platform access` result.
/// The HTTP service only needs a pinned public key and the resulting receipt.
///
/// # Errors
/// Rejects malformed, outdated or mismatched observations and untrusted signing keys.
pub fn record_access(home: &Path, private: &Path, input: impl Read) -> Result<Value> {
    ensure!(
        private.symlink_metadata()?.is_file(),
        "expected a local observer key"
    );
    let key = Key::load(private, KEY)?;
    let board = proof::load(&home.join("board"), &home.join("config"))?;
    save(
        home,
        &board,
        &key,
        &serde_json::from_slice(&limited(input)?)?,
    )
}
