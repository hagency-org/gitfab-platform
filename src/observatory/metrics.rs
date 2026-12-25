//! The snapshot is authenticated twice, at import and again for each read.
//! The signing key is local to the collector and can never authorize a workflow.
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Days, NaiveDate, Utc};
use gitfab_events::{canonical::sha256, sign::Keyring};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeSet, fs, io::Write, path::Path};

const MAX: usize = 512_000;
pub(super) const MAX_AGE: i64 = 3600;

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Source {
    pub id: String,
    pub name: String,
    pub host: String,
    pub repo: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scope {
    sources: Vec<Source>,
}

fn segment(name: &str) -> bool {
    (1..=90).contains(&name.len())
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn read(path: &Path) -> Result<Vec<u8>> {
    let metadata = fs::symlink_metadata(path)?;
    ensure!(
        metadata.is_file() && metadata.len() <= MAX as u64,
        "invalid statistics input"
    );
    Ok(fs::read(path)?)
}

pub(super) fn approved(home: &Path) -> Result<Vec<Source>> {
    let scope: Scope = serde_json::from_slice(&read(&home.join("config/observatory.json"))?)?;
    let mut ids = BTreeSet::new();
    let mut repos = BTreeSet::new();
    ensure!(
        (1..=12).contains(&scope.sources.len()),
        "empty or oversized scope"
    );
    for s in &scope.sources {
        let (owner, repo) = s.repo.split_once('/').context("repository slug")?;
        ensure!(
            (2..=48).contains(&s.id.len())
                && s.id.as_bytes()[0].is_ascii_lowercase()
                && s.id
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
                && matches!(s.host.as_str(), "github" | "gitcode" | "gitee")
                && (2..=42).contains(&s.name.chars().count())
                && s.name
                    .chars()
                    .all(|c| c.is_alphanumeric() || "._-".contains(c))
                && segment(owner)
                && segment(repo)
                && ids.insert(&s.id)
                && repos.insert((&s.host, s.repo.to_ascii_lowercase())),
            "invalid or repeated source"
        );
    }
    Ok(scope.sources)
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct DailyActivity {
    day: NaiveDate,
    commits: u32,
    authors: u32,
    new: u32,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Observation {
    day: NaiveDate,
    stars: u32,
    forks: u32,
    issues: u32,
    prs: u32,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Metrics {
    pub success: i64,
    pub latest: Option<i64>,
    branch: String,
    sha: Option<String>,
    stars: u32,
    forks: u32,
    issues: u32,
    prs: u32,
    issue_field: u32,
    history: Vec<DailyActivity>,
    snapshots: Vec<Observation>,
    commits: u32,
    contributors: u32,
    increment: u32,
    cursor: String,
}

fn day(seconds: i64) -> Result<NaiveDate> {
    Ok(DateTime::from_timestamp(seconds, 0)
        .context("invalid source time")?
        .date_naive())
}

impl Metrics {
    fn validate(&self, source: &Source) -> Result<()> {
        let today = day(self.success)?;
        let start = today
            .checked_sub_days(Days::new(89))
            .context("date range")?;
        ensure!(
            self.branch.len() <= 127
                && !self.branch.is_empty()
                && !self.branch.contains("..")
                && self
                    .branch
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-/".contains(&b))
                && self.sha.as_deref().is_none_or(crate::is_sha)
                && self
                    .issues
                    .checked_add(if source.host == "github" { self.prs } else { 0 })
                    == Some(self.issue_field)
                && self.history.len() == 90
                && (1..=90).contains(&self.snapshots.len())
                && self.increment <= self.commits
                && self.contributors <= self.commits
                && ((self.commits == 0) == self.latest.is_none())
                && self
                    .latest
                    .is_none_or(|t| t >= 0 && t <= self.success + 300)
                && (self.sha.is_some() || self.commits == 0)
                && self.sha.is_none() == (self.cursor == "empty")
                && matches!(
                    self.cursor.as_str(),
                    "incremental" | "rebuilt" | "unchanged" | "empty"
                )
                && (self.cursor != "unchanged" || self.increment == 0),
            "invalid metrics"
        );
        let mut commits = 0u32;
        let mut previous: Option<u32> = None;
        let mut latest = None;
        for (offset, item) in self.history.iter().enumerate() {
            ensure!(
                item.day == start + Days::new(offset as u64)
                    && item.new <= item.commits
                    && item.new <= item.authors
                    && previous
                        .is_none_or(|count| count.checked_add(item.new) == Some(item.authors)),
                "invalid contributor series"
            );
            if item.commits > 0 {
                latest = Some(item.day);
            }
            previous = Some(item.authors);
            commits = commits
                .checked_add(item.commits)
                .context("commit overflow")?;
        }
        ensure!(
            commits <= self.commits
                && previous == Some(self.contributors)
                && latest == self.latest.map(day).transpose()?.filter(|d| *d >= start),
            "inconsistent code history"
        );
        let end = self.snapshots.last().context("missing observation")?;
        ensure!(
            self.snapshots[0].day >= start
                && self
                    .snapshots
                    .windows(2)
                    .all(|pair| pair[0].day < pair[1].day)
                && end.day == today
                && end.stars == self.stars
                && end.forks == self.forks
                && end.issues == self.issues
                && end.prs == self.prs,
            "invalid observation sequence"
        );
        Ok(())
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Reading {
    pub source: Source,
    pub reason: Option<String>,
    pub attempt: i64,
    pub metrics: Option<Metrics>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    schema: String,
    captured: i64,
    interval: u32,
    items: Vec<Reading>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    body: String,
    manifest: Value,
}

pub(super) struct Snapshot {
    pub digest: String,
    pub captured: i64,
    pub interval: u32,
    pub items: Vec<Reading>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Group {
    id: String,
    sources: Vec<String>,
}

struct Feed {
    file: String,
    key: String,
    sources: Vec<Source>,
}

fn feeds(home: &Path, scope: &[Source]) -> Result<Vec<Feed>> {
    let config = home.join("config");
    let path = config.join("collectors.json");
    if !path.try_exists()? && !path.is_symlink() {
        return Ok(vec![Feed {
            file: "current.json".into(),
            key: String::from_utf8(read(&config.join("metrics.pub"))?)?,
            sources: scope.to_vec(),
        }]);
    }
    let groups: Vec<Group> = serde_json::from_slice(&read(&path)?)?;
    ensure!(
        (2..=scope.len()).contains(&groups.len()),
        "expected distinct collectors"
    );
    let mut ids = BTreeSet::new();
    let mut assigned = BTreeSet::new();
    let mut keys = BTreeSet::new();
    let mut result = vec![];
    for group in groups {
        let id = group.id;
        ensure!(
            (1..=40).contains(&id.len())
                && id.as_bytes()[0].is_ascii_lowercase()
                && id
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
                && ids.insert(id.clone())
                && !group.sources.is_empty(),
            "invalid collector name or scope"
        );
        let key = String::from_utf8(read(&config.join(format!("metrics-{id}.pub")))?)?;
        ensure!(keys.insert(key.trim().to_owned()), "collector key reused");
        let mut sources = vec![];
        for name in group.sources {
            let source = scope
                .iter()
                .find(|s| s.id == name)
                .context("unapproved collector source")?;
            ensure!(assigned.insert(name), "duplicate collector source");
            sources.push(source.clone());
        }
        result.push(Feed {
            file: format!("current-{id}.json"),
            key,
            sources,
        });
    }
    ensure!(
        assigned.len() == scope.len(),
        "incomplete collector assignments"
    );
    Ok(result)
}

fn verify(home: &Path, data: &[u8], now: i64, feed: &Feed) -> Result<Snapshot> {
    ensure!(data.len() <= MAX, "oversized survey");
    let packet: Envelope = serde_json::from_slice(data)?;
    let m = &packet.manifest;
    let pubkey = &feed.key;
    for other in ["runner.pub", "workshop.pub", "exercise.pub"] {
        let path = home.join("config").join(other);
        if path.try_exists()? {
            ensure!(
                String::from_utf8(read(&path)?)?.trim() != pubkey.trim(),
                "collector needs a different key"
            );
        }
    }
    let mut keys = Keyring::default();
    keys.insert("workshop", pubkey.trim())?;
    keys.verify(m)?;
    let digest = sha256(packet.body.as_bytes());
    ensure!(
        m["schema_version"] == "gitfab.manifest.v1"
            && m["acceptance_run_id"] == "metrics"
            && m["signature"]["key_id"] == "workshop"
            && m["algorithm"] == "sha256"
            && m["files"]
                == json!([{"path":"snapshot.json","sha256":&digest[7..],"size":packet.body.len()}]),
        "incorrect metrics signature binding"
    );
    let report: Report = serde_json::from_str(&packet.body)?;
    let scope = &feed.sources;
    let signed =
        DateTime::parse_from_rfc3339(m["generated_at"].as_str().context("signature time")?)?
            .timestamp();
    ensure!(
        report.schema == "gitfab.observatory.v1"
            && report.captured > 0
            && report.captured <= now + 300
            && (report.captured..=report.captured + 300).contains(&signed)
            && (60..=1800).contains(&report.interval)
            && report.items.len() == scope.len(),
        "invalid report date or scope"
    );
    for (row, source) in report.items.iter().zip(scope) {
        ensure!(
            &row.source == source
                && (report.captured - 1800..=report.captured).contains(&row.attempt)
                && row.reason.as_deref().is_none_or(|s| matches!(
                    s,
                    "access" | "missing" | "rate" | "unconfirmed" | "server" | "transport"
                )),
            "unapproved repository or failure type"
        );
        if let Some(observation) = &row.metrics {
            ensure!(
                observation.success > 0
                    && observation.success <= row.attempt
                    && (row.reason.is_some() || observation.success == row.attempt),
                "failed scan advanced last good timestamp"
            );
            observation.validate(&row.source)?;
        } else {
            ensure!(row.reason.is_some(), "unexplained missing data");
        }
    }
    Ok(Snapshot {
        digest,
        captured: report.captured,
        interval: report.interval,
        items: report.items,
    })
}

pub(super) fn load(home: &Path, now: i64) -> Result<Snapshot> {
    let scope = approved(home)?;
    let feeds = feeds(home, &scope)?;
    let mut parts = vec![];
    let mut all = vec![];
    let mut oldest = now + 300;
    let mut interval = 0;
    for feed in &feeds {
        let bytes = read(&home.join("observatory").join(&feed.file))?;
        let snapshot = verify(home, &bytes, now, feed)?;
        if feeds.len() == 1 {
            return Ok(snapshot);
        }
        oldest = oldest.min(snapshot.captured);
        interval = interval.max(snapshot.interval);
        parts.push((&feed.file, snapshot.digest));
        all.extend(snapshot.items);
    }
    // Keep each sample's actual timestamp. A fast source cannot refresh a slower peer.
    all.sort_by_key(|row| scope.iter().position(|s| s == &row.source));
    Ok(Snapshot {
        digest: sha256(&serde_json::to_vec(&parts)?),
        captured: oldest,
        interval,
        items: all,
    })
}

/// Receive an authenticated observation on stdin through the operator transport.
///
/// # Errors
/// Rejects modified, unapproved, malformed or replayed packets.
pub fn import(home: &Path, data: &[u8]) -> Result<Value> {
    let now = Utc::now().timestamp();
    ensure!(data.len() <= MAX, "oversized survey");
    let scope = approved(home)?;
    let feeds = feeds(home, &scope)?;
    // The packet only selects a preconfigured assignment, never a file name or public key.
    let packet: Envelope = serde_json::from_slice(data)?;
    let report: Report = serde_json::from_str(&packet.body)?;
    let feed = feeds
        .iter()
        .find(|feed| {
            feed.sources
                .iter()
                .eq(report.items.iter().map(|row| &row.source))
        })
        .context("no matching collector")?;
    let item = verify(home, data, now, feed)?;
    ensure!(now - item.captured <= MAX_AGE, "expired capture");
    let folder = home.join("observatory");
    fs::create_dir_all(&folder)?;
    let lock = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(folder.join("import.lock"))?;
    fs2::FileExt::lock_exclusive(&lock)?;
    let dest = folder.join(&feed.file);
    if dest.try_exists()? || dest.is_symlink() {
        let last = verify(home, &read(&dest)?, now, feed)?;
        ensure!(
            item.captured > last.captured
                || (item.captured == last.captured && item.digest == last.digest),
            "replayed metrics"
        );
    }
    let mut file = tempfile::NamedTempFile::new_in(&folder)?;
    file.write_all(data)?;
    file.as_file().sync_all()?;
    file.persist(&dest)?;
    fs::File::open(folder)?.sync_all()?;
    Ok(json!({"digest":item.digest,"accepted":item.captured}))
}
