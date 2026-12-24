//! A read-only view on the same signed coordinator journal as the workshop.
//! No network proxy, credentials, raw messages or rehearsal fallback.
use super::{Board, promotion};
use crate::{
    Mode, bundle, digest,
    domain::{Run, Stage},
    now_ms,
    store::{Snapshot, Store},
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    project: String,
    replay: Option<Replay>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Replay {
    run: String,
    revision: u32,
}

#[derive(Clone)]
pub(super) struct Reader {
    store: Store,
    image: String,
    home: PathBuf,
    binding: String,
}

// A reconfigured Space must not continue using the old SQLite handle or scope.
fn binding(home: &Path, profile: &Path) -> Result<String> {
    use std::os::unix::fs::MetadataExt;
    let db = profile.join("workshop.sqlite").symlink_metadata()?;
    ensure!(db.is_file(), "unexpected journal path");
    let dir = promotion::monitor_dir(home)?;
    let mut pins = vec![];
    for file in [
        home.join("config/runner.pub"),
        home.join("config/workshop.pub"),
        dir.join("worker.json"),
        dir.join("workshop.pub"),
        dir.join("runner.pub"),
        profile.join("config.json"),
        profile.join("keys/workshop.pub"),
        profile.join("keys/runner.pub"),
    ] {
        pins.push(gitfab_events::canonical::sha256(&bundle::bytes(&file)?));
    }
    let independent = home.join("config/live-runner.pub");
    match independent.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => pins.push(String::new()),
        _ => pins.push(gitfab_events::canonical::sha256(&bundle::bytes(
            &independent,
        )?)),
    }
    let fleet = profile.join("keys/fleet-authority.pub");
    if fleet.try_exists()? {
        pins.push(gitfab_events::canonical::sha256(&bundle::bytes(&fleet)?));
    }
    digest(&(db.dev(), db.ino(), pins))
}

impl Reader {
    pub(super) fn open(home: &Path, board: &Board, profile: &Path) -> Result<Self> {
        let profile = profile.canonicalize()?;
        let before = binding(home, &profile)?;
        let image = promotion::monitor_binding(home, board, &profile)?;
        let store = Store::open_read_only(&profile)?;
        ensure!(
            store.observer() && before == binding(home, &profile)?,
            "profile changed"
        );
        Ok(Self {
            store,
            image,
            home: home.to_owned(),
            binding: before,
        })
    }

    fn read(&self, query: &Query) -> Result<Value> {
        ensure!(
            self.binding == binding(&self.home, &self.store.home)?,
            "monitor binding expired"
        );
        let store = &self.store;
        let replay = query.replay.as_ref();
        let nodes = if replay.is_some() {
            json!({"state":"replay"})
        } else {
            store.nodes_for_image(&self.image)
        };
        let current = store.latest_project_revision(&query.project)?;
        let Some((id, version)) = &current else {
            ensure!(
                replay.is_none() && self.binding == binding(&self.home, &self.store.home)?,
                "no history or binding changed"
            );
            return Ok(
                json!({"ok":true,"state":"empty","project":query.project,"nodes":nodes,"now":now_ms()}),
            );
        };
        let mut snapshot = store.snapshot(id)?;
        ensure!(
            id == &snapshot.run.id && *version == snapshot.run.version,
            "task changed"
        );
        if let Some(request) = replay {
            ensure!(
                &request.run == id && (1..=*version).contains(&request.revision),
                "different task or version"
            );
            snapshot.run = store.view_at(id, request.revision)?;
            ensure!(
                &snapshot.run.id == id && snapshot.run.version == request.revision,
                "wrong journal prefix"
            );
            snapshot.events.truncate(request.revision as usize);
        }
        self.validate(&query.project, &snapshot.run)?;
        let view = project(store, &snapshot, replay.is_some())?;
        ensure!(
            self.binding == binding(&self.home, &self.store.home)?
                && store.latest_project_revision(&query.project)? == current,
            "profile or task changed while reading"
        );
        Ok(
            json!({"ok":true,"state":if replay.is_some(){"replay"}else{"current"},"nodes":nodes,
            "project":query.project,"task":view,"now":now_ms()}),
        )
    }

    fn validate(&self, id: &str, run: &Run) -> Result<()> {
        let store = &self.store;
        ensure!(
            run.input.project == id
                && run.input.sender == store.config.owner
                && run.mode == Mode::Live
                && run.input.matrix
                && run.id == Run::id_for(&run.input)?
                && !run.ui_order()
                && run.project.production.is_some()
                && store.config.project(id)? == &run.project,
            "not a production task in this project"
        );
        run.check_order(store.config.agents(), store.config.review_room())?;
        run.check_modules()
    }

    /// Only used by the live status probe. Never attach other projects or
    /// a future completion count to the historical replay endpoint.
    pub(super) fn progress(&self) -> Result<Vec<Value>> {
        let store = &self.store;
        let heads = || {
            store
                .config
                .projects
                .iter()
                .map(|p| store.latest_project_revision(&p.id))
                .collect::<Result<Vec<_>>>()
        };
        ensure!(
            self.binding == binding(&self.home, &store.home)?,
            "monitor binding expired"
        );
        let before = heads()?;
        let mut rows = vec![];
        for (p, head) in store.config.projects.iter().zip(&before) {
            let Some((id, version)) = head else {
                rows.push(json!({"id":p.id,"stage":"empty","status":"未发起","version":0}));
                continue;
            };
            let snapshot = store.snapshot(id)?;
            let run = &snapshot.run;
            ensure!(&run.id == id && run.version == *version, "task changed");
            self.validate(&p.id, run)?;
            verified_activity(store, &snapshot)?;
            let stage = if run.stage == Stage::Complete {
                ensure!(
                    run.current_deployment().is_some_and(|d| d.healthy)
                        && run.spec.approved_by.as_ref() == Some(&store.config.owner)
                        && run.spec.approval_event.is_some(),
                    "incomplete production receipt"
                );
                if snapshot.pending != 0 || snapshot.board_id.is_none() {
                    Stage::Reporting
                } else {
                    Stage::Complete
                }
            } else {
                run.stage
            };
            rows.push(json!({"id":p.id,"stage":stage,"status":stage.title(),"version":version}));
        }
        ensure!(
            heads()? == before && self.binding == binding(&self.home, &store.home)?,
            "profile or tasks changed while polling"
        );
        Ok(rows)
    }
}

fn subset(row: &Value, names: &[&str]) -> Value {
    let mut safe = json!({});
    for key in names {
        safe[*key] = row[*key].clone();
    }
    safe
}

fn verified_activity(store: &Store, snapshot: &Snapshot) -> Result<Value> {
    let activity = store.monitoring(snapshot)?;
    ensure!(
        activity["verified"] == true && activity["tokens"] == snapshot.run.tokens,
        "unverified accounting"
    );
    Ok(activity)
}

fn project(store: &Store, snapshot: &Snapshot, replay: bool) -> Result<Value> {
    let run = &snapshot.run;
    let activity = verified_activity(store, snapshot)?;
    let parts = store.module_view(snapshot, replay, Some(&activity))?;
    let events = snapshot
        .events
        .iter()
        .map(|row| {
            subset(
                row,
                &[
                    "revision", "phase", "action", "status", "delta", "at", "digest",
                ],
            )
        })
        .collect::<Vec<_>>();
    let mut records = vec![];
    for row in activity["records"]
        .as_array()
        .context("missing dispatch observations")?
    {
        let role = row["role"].as_str().context("no role")?;
        let agent = run
            .order
            .as_ref()
            .context("no role bindings")?
            .agents
            .actor(role)?;
        ensure!(
            row["agent"] == agent
                && row["project"] == run.project.id
                && row["spec"] == run.spec.digest,
            "mismatched dispatch observation"
        );
        records.push(subset(
            row,
            &["revision", "role", "state", "at", "device", "digest"],
        ));
    }
    let receipt = run.current_deployment().map(|d| {
        json!({
            "tag":d.tag,"sha":d.sha,"id":d.receipt_id,"sbom":d.sbom_digest,"healthy":d.healthy
        })
    });
    Ok(
        json!({"run":run.id,"version":run.version,"stage":run.stage,"status":run.stage.title(),
        "specRevision":run.spec.revision,"confirmed":run.spec.approved_by.is_some(),
        "modules":parts["cards"],"held":parts["held"],"tokens":run.tokens,
        "fleet":store.fleet_view(run,replay)?,
        "ledger":activity["ledger"],"records":records,"events":events,"receipt":receipt}),
    )
}

pub(super) fn query(board: &Board, reader: Option<&Reader>, raw: Value) -> Result<Value> {
    let query: Query = serde_json::from_value(raw)?;
    ensure!(
        board.targets.contains_key(&query.project),
        "unapproved project"
    );
    if let Some(bound) = reader {
        return bound.read(&query);
    }
    ensure!(query.replay.is_none(), "no journal");
    Ok(json!({"ok":true,"state":"unconfigured","project":query.project}))
}
