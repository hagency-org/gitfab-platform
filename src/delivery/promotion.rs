//! Ingest complete evidence through a local operator action. No browser mutation route.
//! The append-only table holds the original signed bytes. Startup always replays them.
use super::{Board, Target, proof};
#[cfg(test)]
mod tests;
use crate::{
    Mode, Project, bundle, digest,
    domain::{Deployment, Run, Stage},
    handoff, is_digest, is_sha,
    orders::Agents,
    validate_url,
};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use gitfab_events::canonical::sha256;
use rusqlite::{Connection, TransactionBehavior, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Authority {
    mode: Mode,
    owner: String,
    hagency: Origin,
    platform: String,
    projects: Vec<Project>,
    nodes: Nodes,
    public_url: String,
    registry: String,
    timeout_secs: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Nodes {
    workshop: String,
    runner: String,
    image: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Origin {
    base: String,
    space: String,
    project: String,
    coordinator: String,
    agents: Agents,
    #[serde(default)]
    review_room: Option<String>,
}

fn online(home: &Path) -> PathBuf {
    home.join("config/online")
}

fn public_key(path: &Path) -> Result<String> {
    let text = String::from_utf8(bundle::bytes(path)?)?;
    let key = STANDARD.decode(text.trim())?;
    ensure!(key.len() == 32, "expected public key");
    Ok(sha256(&key))
}

impl Authority {
    fn read(home: &Path, board: &Board) -> Result<Self> {
        Self::read_from(home, board, &online(home))
    }

    fn read_from(home: &Path, board: &Board, dir: &Path) -> Result<Self> {
        let raw = bundle::bytes(&dir.join("worker.json"))?;
        let a: Self = serde_json::from_slice(&raw)?;
        let trusted = &a.nodes;
        let config = home.join("config");
        let seed_runner = public_key(&config.join("runner.pub"))?;
        let editor = public_key(&config.join("workshop.pub"))?;
        let independent = config.join("live-runner.pub");
        // The board signer pins the entire public profile. The operator separately
        // pins the runner. Neither a new file alone nor the worker can switch trust.
        if let Some(pin) = &board.live_worker {
            ensure!(
                *pin == sha256(&raw)
                    && trusted.runner == public_key(&independent)?
                    && trusted.runner != seed_runner
                    && trusted.runner != editor
                    && trusted.workshop != seed_runner,
                "wrong live worker or shared signing identity"
            );
        } else {
            ensure!(
                trusted.runner == seed_runner
                    && matches!(independent.symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound),
                "unexpected separate live runner"
            );
        }
        ensure!(
            trusted.runner == public_key(&dir.join("runner.pub"))?
                && trusted.workshop == public_key(&dir.join("workshop.pub"))?
                && trusted.workshop != trusted.runner
                && trusted.workshop != editor
                && is_digest(&trusted.image),
            "untrusted live keys or CI tool"
        );
        let h = &a.hagency;
        validate_url(&h.base)?;
        h.agents.validate(&a.owner, &h.coordinator)?;
        if let Some(room) = &h.review_room {
            crate::orders::validate_review_room(room, &h.space)?;
        }
        ensure!(
            a.mode == Mode::Live
                && a.platform == "linux/amd64"
                && h.base.starts_with("https://")
                && h.project.starts_with("prj_")
                && h.space.starts_with('!')
                && board.view["office"] == h.coordinator
                && board.view["owner"] == a.owner
                && a.projects.len() == 5,
            "wrong live profile"
        );
        for (i, p) in a.projects.iter().enumerate() {
            let row = &board.view["projects"][i];
            let c = &row["candidate"];
            let contract = p.production.as_ref().context("production pin required")?;
            contract.validate_for(p)?;
            ensure!(
                p.id == format!("DEMO-0{}", i + 1)
                    && row["id"] == p.id
                    && row["repo"] == p.repo
                    && row["backend"] == p.backend
                    && c["port"] == p.port
                    && c.get("gitcodeLinux").is_some() == contract.linux()
                    && p.branch == "main"
                    && is_sha(&p.baseline)
                    && p.prd_digest == c["prd"]
                    && p.tests_digest == c["cases"]
                    && c["digest"] == contract.proposal_digest
                    && c["protected"] == contract.protected_digest,
                "different live project, branch or contract"
            );
        }
        Ok(a)
    }

    fn check_origin(&self, r: &Run, anchors: &Value, ix: &Value) -> Result<()> {
        let h = &self.hagency;
        let actor = r.spec.approved_by.as_deref().context("no Human approval")?;
        let event = r
            .spec
            .approval_event
            .as_deref()
            .context("no Matrix decision")?;
        r.check_production_approval(actor, event)?;
        r.check_order(Some(&h.agents), h.review_room.as_deref())?;
        let id = &r.input.project;
        ensure!(
            self.projects.iter().any(|p| &p.id == id && p == &r.project)
                && actor == self.owner
                && r.id == Run::id_for(&r.input)?
                && anchors["run"] == r.id
                && anchors["coordinator"] == h.coordinator
                && anchors["room"] == r.input.room
                && anchors["origin"] == json!({"base":h.base,"space":h.space,"project":h.project})
                && anchors["root"]["sender"] == actor
                && anchors["root"]["event_id"] == r.input.root
                && anchors["approval"]["sender"] == actor
                && anchors["approval"]["event_id"] == event
                && ix["spec"] == r.spec.digest
                && ix["revision"] == r.version,
            "unexpected workspace, revision, role or decision"
        );
        Ok(())
    }
}

struct Evidence {
    index: Vec<u8>,
    anchors: Vec<u8>,
    archive: Vec<u8>,
}

fn save(directory: &Path, name: &str, data: &[u8]) -> Result<()> {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(directory.join(name))?;
    file.write_all(data)?;
    file.sync_all()?;
    Ok(())
}

/// Read a finished live revision through the independently authenticated Space member.
/// Export the exact bytes previously attached to its task. No task or repository mutation.
///
/// # Errors
/// Rejects incomplete readback, a changed task, an unbound approval or an existing destination.
pub fn capture(store: &crate::store::Store, id: &str, output: &Path) -> Result<Value> {
    use std::os::unix::fs::DirBuilderExt;
    let run = store.run(id)?;
    ensure!(
        run.project.production.is_some()
            && run.mode == Mode::Live
            && run.input.matrix
            && matches!(run.stage, Stage::Complete | Stage::RolledBack),
        "expected a final live release"
    );
    let revision = run.version;
    let observation = crate::bridge::Bridge::new(store.clone())?.anchors(id)?;
    let record = handoff::readback(store, id, revision)?.context("no acknowledged handoff")?;
    let index = &record["index"];
    let data = handoff::checked_download(store, id, revision, index, Some(&observation))?;
    ensure!(
        observation["origin"]["space"]
            .as_str()
            .is_some_and(|s| s.starts_with('!'))
            && observation["attachment"] == record["attachment"]
            && observation["revision"] == revision
            && observation["run"] == id
            && store.run(id)?.version == revision,
        "obsolete or unbound delivery"
    );
    fs::DirBuilder::new().mode(0o700).create(output)?;
    save(output, "delivery.tar.gz", &data)?;
    save(
        output,
        "matrix-anchors.json",
        &serde_json::to_vec(&observation)?,
    )?;
    save(output, "handoff.json", &serde_json::to_vec(index)?)?;
    Ok(json!({"project":run.project.id,"run":id,"revision":revision,"archive":sha256(&data)}))
}

impl Evidence {
    fn read(folder: &Path) -> Result<Self> {
        Ok(Self {
            index: bundle::bytes(&folder.join("handoff.json"))?,
            anchors: bundle::bytes(&folder.join("matrix-anchors.json"))?,
            archive: bundle::bytes(&folder.join("delivery.tar.gz"))?,
        })
    }

    fn inspect(&self, home: &Path, auth: &Authority, board: &Board) -> Result<Accepted> {
        let keys = online(home);
        let ix: Value = serde_json::from_slice(&self.index)?;
        let anchors: Value = serde_json::from_slice(&self.anchors)?;
        let (summary, files) =
            handoff::verified_contents(&ix, &keys, &self.archive, Some(&anchors))?;
        let read = |name: &str| -> Result<Value> {
            Ok(serde_json::from_slice(
                files.get(name).context("missing verified artifact")?,
            )?)
        };
        let r: Run = serde_json::from_value(read("task.json")?["run"].take())?;
        auth.check_origin(&r, &anchors, &ix)?;
        r.confirm_build()?;
        let label = &r.project.id;
        let pos = auth
            .projects
            .iter()
            .position(|p| p == &r.project)
            .context("unknown project")?;
        let row = &board.view["projects"][pos];
        let tests = read(&format!("tests-{}.json", r.round))?;
        let ci = &tests["project_ci"];
        let link = read("integration.json")?;
        let b = r.build.as_ref().context("no build")?;
        let release = r.release.as_ref().context("no release")?;
        let receipt = read("receipt.json")?;
        let d = r.deployment.as_ref().context("no receipt")?;
        let order = r.order.as_ref().context("no order")?;
        ensure!(
            row["candidate"]["state"] == "merged"
                && ci["increment"]["before"]["source"] == row["candidate"]["source"]
                && ci["image"] == auth.nodes.image
                && ci["verified"] == true
                && ix["tests"] == b.report
                && ix["pr"] == b.pr
                && ix["release"] == release.url
                && d.sha != row["base"]["sha"]
                && d.image != row["base"]["image"]
                && d.tag != row["base"]["tag"]
                && d.healthy
                && d.previous.as_deref() == row["base"]["tag"].as_str(),
            "release is not based on the merged foundation or rollback image"
        );
        if let Some(back) = &r.rollback {
            ensure!(
                back.healthy
                    && back.sha == row["base"]["sha"]
                    && back.image == row["base"]["image"]
                    && back.tag == row["base"]["tag"],
                "unexpected rollback"
            );
        }
        ensure!(
            r.restored.as_ref().is_none_or(|v| v.healthy
                && v.sha == d.sha
                && v.image == d.image
                && v.tag == d.tag),
            "unexpected recovery"
        );
        let state = match (r.stage, r.rollback.is_some(), r.restored.is_some()) {
            (Stage::Complete, false, false) => Step::Released,
            (Stage::RolledBack, true, false) => Step::RolledBack,
            (Stage::Complete, true, true) => Step::Restored,
            _ => anyhow::bail!("unsupported delivery state"),
        };
        let current = r
            .current_deployment()
            .context("missing current target")?
            .clone();
        let mut view = json!({"run":r.id,"revision":r.version,"state":state.name(),"spec":r.spec.digest,
            "commit":b.sha,"tag":release.tag,"proposal":row["candidate"]["digest"],"approval":r.spec.approval_event,
            "implementer":order.agents.implementer,"reviewer":order.agents.reviewer,
            "confirmedBy":r.spec.approved_by,"specRevision":r.spec.revision,"root":r.input.root,"room":r.input.room,
            "approvedAt":anchors["approval"]["origin_server_ts"],
            "project":label,"report":b.report_digest,"repo":r.project.repo,"backend":r.project.backend,
            "baseTag":row["base"]["tag"],"baseCommit":row["base"]["sha"],"baseReceipt":row["base"]["release"],"tree":link["tree"],"merged":link["targetSha"],
            "pr":b.pr,"release":release.url,"digest":ix["bundle_digest"],"board":summary["board_id"],
            "tests":summary["blackbox"],"tokens":summary["tokens"],"evidence":anchors["events"].as_array().context("empty observation")?.len(),
            "deployed":receipt["deployed_at"],"image":d.image,"sbom":d.sbom_digest,
            "receipt":d.receipt_id,"active":current});
        let events = memory_events(files.get("events.jsonl").context("missing signed ledger")?)?;
        view["timing"] = super::timing::observe(&r, &events, &link, &anchors)?;
        if let Some(plan) = &r.module_plan {
            view["modules"] =
                json!({"items":plan.items,"ids":summary["subtasks"],"cards":r.module_cards()});
        }
        Ok(Accepted {
            slot: pos,
            step: state,
            revision: r.version,
            run: r.id,
            spec: r.spec.digest,
            issued: d.clone(),
            current,
            view,
            artifact: sha256(&self.archive),
            events,
        })
    }
}

// The bundle validator already verified the full interleaved task, memory and identity
// chain. Only the signed accounting records are eligible for the ledger application.
fn memory_events(raw: &[u8]) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    for line in std::str::from_utf8(raw)?.lines() {
        let e: Value = serde_json::from_str(line)?;
        if e["schema_version"] == gitfab_events::schema::MEMORY {
            data.extend_from_slice(line.as_bytes());
            data.push(b'\n');
        }
    }
    ensure!(!data.is_empty(), "empty ledger");
    Ok(data)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Released,
    RolledBack,
    Restored,
}

impl Step {
    fn name(self) -> &'static str {
        match self {
            Self::Released => "released",
            Self::RolledBack => "rolled_back",
            Self::Restored => "restored",
        }
    }
}

struct Accepted {
    slot: usize,
    step: Step,
    revision: u32,
    run: String,
    spec: String,
    issued: Deployment,
    current: Deployment,
    view: Value,
    artifact: String,
    events: Vec<u8>,
}

#[derive(Default)]
struct History {
    latest: BTreeMap<usize, Accepted>,
    // Freeze the first four input streams at the time the fifth result is published.
    ledger: BTreeMap<usize, Vec<u8>>,
    changes: Vec<Value>,
}

impl History {
    fn record(&mut self, next: Accepted) -> Result<bool> {
        let old = self.latest.get(&next.slot);
        if old.is_some_and(|p| {
            p.artifact == next.artifact
                && p.run == next.run
                && p.step == next.step
                && p.revision == next.revision
        }) {
            return Ok(false);
        }
        if let Some(old) = old {
            ensure!(
                next.run == old.run
                    && next.spec == old.spec
                    && next.revision > old.revision
                    && digest(&next.issued)? == digest(&old.issued)?
                    && matches!(
                        (old.step, next.step),
                        (Step::Released, Step::RolledBack) | (Step::RolledBack, Step::Restored)
                    ),
                "unexpected or stale transition"
            );
        } else {
            ensure!(
                next.step == Step::Released
                    && next.slot == self.latest.len()
                    && self
                        .latest
                        .values()
                        .all(|v| v.run != next.run && v.step != Step::RolledBack),
                "accept completed projects in sequence"
            );
        }
        if next.slot == 4 && old.is_none() {
            self.ledger = self
                .latest
                .iter()
                .map(|(&i, v)| (i, v.events.clone()))
                .collect();
        }
        self.changes.push(
            json!({"project":next.view["project"],"run":next.run,"revision":next.revision,
            "state":next.step.name(),"digest":next.artifact,"receipt":next.current.receipt_id,
            "active":next.current.sha}),
        );
        self.latest.insert(next.slot, next);
        Ok(true)
    }

    fn read(db: &Connection, home: &Path, auth: &Authority, board: &Board) -> Result<Self> {
        let mut records = Self::default();
        let mut query = db.prepare("SELECT ix,anchors,archive FROM deliveries ORDER BY seq")?;
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            let data = Evidence {
                index: row.get(0)?,
                anchors: row.get(1)?,
                archive: row.get(2)?,
            };
            ensure!(
                records.record(data.inspect(home, auth, board)?)?,
                "duplicate delivery"
            );
        }
        Ok(records)
    }

    fn apply(self, board: &mut Board) -> Result<()> {
        for (index, accepted) in self.latest {
            let row = &mut board.view["projects"][index];
            let id = row["id"]
                .as_str()
                .context("project label absent")?
                .to_owned();
            let d = accepted.current;
            let target = board
                .targets
                .get_mut(&id)
                .context("missing original deployment")?;
            *target = Target {
                sha: d.sha,
                tag: d.tag,
                image: d.image,
            };
            row["newTask"] = accepted.view;
        }
        board.view["changes"] = json!(self.changes);
        Ok(())
    }

    fn plan(&self) -> Result<Value> {
        let mut targets = vec![];
        for accepted in self.latest.values() {
            let d = &accepted.current;
            targets.push(json!({"id":accepted.view["project"],"run":accepted.run,"revision":accepted.revision,
                "sha":d.sha,"image":d.image,"tag":d.tag,"release_id":d.receipt_id,
                "stage":accepted.step.name(),"receipt":accepted.issued.receipt_id,"archive":accepted.artifact,
                "events":sha256(self.ledger.get(&accepted.slot).unwrap_or(&accepted.events)),
                "proposal":accepted.view["proposal"],"tag_commit":accepted.issued.sha,
                "version":accepted.issued.tag,"repo":accepted.view["repo"],"backend":accepted.view["backend"],
                "from_tag":accepted.view["baseTag"],"from_commit":accepted.view["baseCommit"],
                "from_receipt":accepted.view["baseReceipt"],"date":accepted.view["deployed"]}));
        }
        Ok(
            json!({"schema":"gitfab.targets.v1","targets":targets,"changes":self.changes,
            "history":digest(&self.changes)?}),
        )
    }
}

fn path(home: &Path) -> PathBuf {
    home.join("delivery.sqlite")
}

#[allow(clippy::verbose_bit_mask, reason = "preserve octal Unix permissions")]
fn database(home: &Path, write: bool) -> Result<Connection> {
    use rusqlite::OpenFlags as Flags;
    use std::os::unix::fs::PermissionsExt;
    let file = path(home);
    if file.try_exists()? {
        let meta = fs::symlink_metadata(&file)?;
        ensure!(
            meta.is_file() && meta.permissions().mode() & 0o077 == 0,
            "invalid history permissions"
        );
    } else {
        use std::os::unix::fs::OpenOptionsExt;
        ensure!(write, "release history missing");
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&file)?;
    }
    let db = Connection::open_with_flags(
        file,
        if write {
            Flags::SQLITE_OPEN_READ_WRITE
        } else {
            Flags::SQLITE_OPEN_READ_ONLY
        },
    )?;
    db.execute_batch("PRAGMA trusted_schema=OFF")?;
    if write {
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS deliveries(
           seq INTEGER PRIMARY KEY CHECK(seq BETWEEN 1 AND 15), ix BLOB NOT NULL,
           anchors BLOB NOT NULL,archive BLOB NOT NULL) STRICT;",
        )?;
    }
    Ok(db)
}

/// Verify prior evidence and a fresh directory under one write transaction.
///
/// # Errors
/// Fails on stale roles or missing, invalid, unreviewed or out-of-order evidence.
pub fn accept(home: &Path, case: &Path) -> Result<Value> {
    let board = proof::load(&home.join("board"), &home.join("config"))?;
    let auth = Authority::read(home, &board)?;
    let data = Evidence::read(case)?;
    let verified = data.inspect(home, &auth, &board)?;
    let mut db = database(home, true)?;
    let t = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut history = History::read(&t, home, &auth, &board)?;
    if history.record(verified)? {
        t.execute(
            "INSERT INTO deliveries(ix,anchors,archive) VALUES(?,?,?)",
            params![data.index, data.anchors, data.archive],
        )?;
    }
    let output = history.plan()?;
    t.commit()?;
    Ok(output)
}

/// Return only authenticated, already accepted revision references for the operations node.
///
/// # Errors
/// Refuses a missing, conflicting or unauthenticated history.
pub fn plan(home: &Path) -> Result<Value> {
    let board = proof::load(&home.join("board"), &home.join("config"))?;
    let auth = Authority::read(home, &board)?;
    let history = History::read(&database(home, false)?, home, &auth, &board)?;
    ensure!(!history.latest.is_empty(), "no accepted live releases");
    history.plan()
}

pub(super) fn load(home: &Path, board: &mut Board) -> Result<()> {
    if !path(home).try_exists()? {
        ensure!(
            !online(home).join("worker.json").try_exists()?,
            "expected live history"
        );
        return Ok(());
    }
    let auth = Authority::read(home, board)?;
    let history = History::read(&database(home, false)?, home, &auth, board)?;
    ensure!(!history.latest.is_empty(), "no accepted releases");
    history.apply(board)
}

/// Place a private operations package in a fresh directory. Never includes credentials or task prompts.
///
/// # Errors
/// Fails closed for an incomplete or unverified data source.
pub fn materialize(home: &Path, output: &Path) -> Result<Value> {
    use std::os::unix::fs::DirBuilderExt;
    let board = proof::load(&home.join("board"), &home.join("config"))?;
    let auth = Authority::read(home, &board)?;
    let history = History::read(&database(home, false)?, home, &auth, &board)?;
    ensure!(!history.latest.is_empty(), "no accepted live releases");
    let plan = history.plan()?;
    let needs_ledger = history.latest.contains_key(&4);
    let mut inputs = BTreeMap::<String, Vec<u8>>::new();
    if needs_ledger {
        for slot in 0..4 {
            let item = history
                .ledger
                .get(&slot)
                .context("missing approved ledger input")?;
            inputs.insert(format!("DEMO-0{}.jsonl", slot + 1), item.clone());
        }
        for key in ["workshop.pub", "runner.pub"] {
            inputs.insert(key.to_owned(), bundle::bytes(&online(home).join(key))?);
        }
    }
    fs::DirBuilder::new().mode(0o700).create(output)?;
    for (name, body) in inputs {
        save(output, &name, &body)?;
    }
    let raw = serde_json::to_vec(&plan)?;
    save(output, "targets.json", &raw)?;
    Ok(
        json!({"count":history.latest.len(),"ledger":needs_ledger,"history":plan["history"],"expected":sha256(&raw)}),
    )
}

// Match the dashboard's independent operator configuration, the signed Space,
// and the coordinator's read-only profile before exposing even a task count.
// Before the first acceptance use a distinct read-only trust directory. Installing a
// monitor must never allow the release verifier to ignore a missing archive.
pub(super) fn monitor_dir(home: &Path) -> Result<PathBuf> {
    Ok(if path(home).try_exists()? {
        online(home)
    } else {
        home.join("config/monitor")
    })
}

pub(super) fn monitor_binding(home: &Path, board: &Board, profile: &Path) -> Result<String> {
    let a = Authority::read_from(home, board, &monitor_dir(home)?)?;
    let config = crate::Config::read(profile)?;
    let h = config
        .hagency
        .as_ref()
        .context("a production Space is required")?;
    let s = &a.hagency;
    let expected = digest(&[&s.base, &s.space, &s.project])?;
    ensure!(
        board.scope.as_ref() == Some(&expected)
            && config.mode == Mode::Live
            && !h.ui_only
            && config.projects == a.projects
            && config.owner == a.owner
            && config.platform.as_deref() == Some(a.platform.as_str())
            && config.registry.as_deref() == Some(a.registry.as_str())
            && config.public_url == a.public_url
            && config.timeout_secs == a.timeout_secs
            && h.agents.as_ref() == Some(&s.agents)
            && h.review_room == s.review_room
            && h.space.as_ref() == Some(&s.space)
            && h.base == s.base
            && h.project == s.project
            && h.coordinator == s.coordinator
            && public_key(&profile.join("keys/workshop.pub"))? == a.nodes.workshop
            && public_key(&profile.join("keys/runner.pub"))? == a.nodes.runner,
        "delivery and monitor belong to different workspaces"
    );
    Ok(a.nodes.image)
}
