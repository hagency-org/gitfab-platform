//! SQLite is the transaction boundary. The signed Git journal and Hagency are projections.
pub mod decisions;
pub(crate) mod modules;
mod monitor;
pub(crate) mod signals;
use crate::{
    Config, digest,
    domain::{Action, Change, Intake, Run, Stage},
    now_ms,
};
use anyhow::{Context, Result, ensure};
use gitfab_events::{
    canonical, identity,
    ledger::Ledger,
    schema,
    sign::{Key, Keyring},
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

type HistoryBatch = (u32, String, String, String);

#[derive(Clone)]
pub struct Store {
    pub home: PathBuf,
    pub config: Arc<Config>,
    key: Option<Arc<Key>>,
    public_key: String,
    // Share one WAL connection in this process. Opening and closing a connection per query
    // races the Unix VFS's last-close path, especially during simultaneous dashboard refreshes.
    db: Arc<Mutex<Connection>>,
    pub changed: tokio::sync::watch::Sender<u64>,
}
#[derive(Debug, Serialize)]
pub struct Snapshot {
    pub run: Run,
    pub board_id: Option<String>,
    pub pending: i64,
    pub last_error: Option<String>,
    pub events: Vec<Value>,
}
pub struct Pending {
    pub seq: i64,
    pub run: Run,
    pub board_id: Option<String>,
    pub action: String,
    pub attempts: u32,
}
fn read_run(conn: &Connection, id: &str) -> Result<Run> {
    let raw: String = conn
        .query_row("SELECT snapshot FROM runs WHERE id=?1", [id], |r| r.get(0))
        .optional()?
        .context("unknown task")?;
    Ok(serde_json::from_str(&raw)?)
}
fn duplicate(conn: &Connection, key: &str, intent: &str) -> Result<Option<Run>> {
    let row: Option<(String, String)> = conn
        .query_row(
            "SELECT run,intent FROM history WHERE request=?1",
            [key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((id, previous)) = row {
        ensure!(previous == intent, "idempotency conflict");
        return Ok(Some(read_run(conn, &id)?));
    }
    Ok(None)
}
impl Store {
    /// Open a profile and initialize its local schema and signing identity.
    ///
    /// # Errors
    /// Requires working private keys, valid configuration and writable storage.
    pub fn open(home: &Path) -> Result<Self> {
        Self::open_profile(home, None)
    }

    pub(crate) fn observer(&self) -> bool {
        self.key.is_none()
    }

    pub(crate) fn open_profile(home: &Path, preview_port: Option<u16>) -> Result<Self> {
        Self::load(home, preview_port, preview_port.is_some())
    }

    /// Open an existing journal with SQLite in read-only mode and a public trust anchor.
    /// This mode never loads the workshop signing key or initializes the database.
    ///
    /// # Errors
    /// Rejects missing records, invalid configuration and a mismatched identity binding.
    pub fn open_read_only(home: &Path) -> Result<Self> {
        Self::load(home, None, true)
    }

    fn load(home: &Path, preview_port: Option<u16>, read_only: bool) -> Result<Self> {
        let home = home.canonicalize()?;
        let mut config = Config::read(&home)?;
        let public_key = fs::read_to_string(home.join("keys/workshop.pub"))?
            .trim()
            .to_owned();
        let path = home.join("workshop.sqlite");
        if let Some(port) = preview_port {
            ensure!(
                config.mode == crate::Mode::Rehearsal && config.bind_port != port,
                "use a separate preview port on a rehearsal profile"
            );
            config.bind_port = port;
            config.validate()?;
        }
        let (key, conn) = if read_only {
            let conn =
                Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            conn.execute_batch("PRAGMA query_only=ON;")?;
            (None, conn)
        } else {
            let key = Key::load(&home.join("keys/workshop.key"), "workshop")?;
            ensure!(public_key == key.public_base64(), "key mismatch");
            let conn = Connection::open(path)?;
            conn.execute_batch("PRAGMA foreign_keys=ON;PRAGMA synchronous=FULL;")?;
            (Some(Arc::new(key)), conn)
        };
        let (changed, _) = tokio::sync::watch::channel(0);
        conn.busy_timeout(Duration::from_secs(5))?;
        let store = Self {
            db: Arc::new(Mutex::new(conn)),
            home,
            config: Arc::new(config),
            key,
            public_key,
            changed,
        };
        let binding = digest(&(
            store.config.mode,
            &store.config.owner,
            store.config.hagency.as_ref().map(|h| {
                // Keep legacy digests byte compatible. A Space is not interchangeable
                // with a Matrix room, even if the IDs happen to be equal.
                let scope = h
                    .space
                    .as_ref()
                    .map_or_else(|| h.room.clone(), |s| format!("space:{s}"));
                (&h.base, scope, &h.project, &h.coordinator)
            }),
            &store.public_key,
        ))?;
        if !store.observer() {
            let conn = store.conn()?;
            conn.execute_batch(include_str!("schema.sql"))?;
            conn.execute(
                "INSERT OR IGNORE INTO settings VALUES('binding',?1)",
                [&binding],
            )?;
        }
        ensure!(
            store.setting("binding")?.as_deref() == Some(&binding),
            "different lab, project, key or mode; choose another data directory"
        );
        Ok(store)
    }
    /// Hold only for database operations. Never call a second Store method while holding this guard.
    ///
    /// # Errors
    /// Fails if the database mutex was poisoned.
    pub fn conn(&self) -> Result<MutexGuard<'_, Connection>> {
        self.db
            .lock()
            .map_err(|_| anyhow::anyhow!("database lock poisoned"))
    }
    /// Read optional local configuration or an acknowledged cursor.
    ///
    /// # Errors
    /// Propagates database errors.
    pub fn setting(&self, k: &str) -> Result<Option<String>> {
        Ok(self
            .conn()?
            .query_row("SELECT value FROM settings WHERE key=?1", [k], |r| r.get(0))
            .optional()?)
    }
    /// Atomically replace a single local setting.
    ///
    /// # Errors
    /// Propagates transaction or storage errors.
    pub fn put(&self, k: &str, v: &str) -> Result<()> {
        self.conn()?.execute("INSERT INTO settings(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",[k,v])?;
        Ok(())
    }
    /// Read the latest committed state for one task.
    ///
    /// # Errors
    /// Fails on an unknown ID, corrupt state or database error.
    pub fn run(&self, id: &str) -> Result<Run> {
        read_run(&*self.conn()?, id)
    }
    /// Return tasks ordered by their most recent transition.
    ///
    /// # Errors
    /// Propagates read and decoding failures.
    pub fn runs(&self) -> Result<Vec<Run>> {
        let c = self.conn()?;
        let mut stmt = c.prepare("SELECT snapshot FROM runs ORDER BY updated DESC,id")?;
        stmt.query_map([], |r| r.get::<_, String>(0))?
            .map(|row| Ok(serde_json::from_str(&row?)?))
            .collect()
    }
    /// Load one task with its board reference, events and remaining deliveries.
    ///
    /// # Errors
    /// Fails when the task or its durable history cannot be read.
    pub fn snapshot(&self, id: &str) -> Result<Snapshot> {
        let mut c = self.conn()?;
        let tx = c.transaction()?;
        let run = read_run(&tx, id)?;
        let board_id = tx.query_row("SELECT board_id FROM runs WHERE id=?", [id], |r| r.get(0))?;
        let (pending,last_error)=tx.query_row("SELECT count(*),max(d.error) FROM delivery d JOIN history h USING(seq) WHERE h.run=? AND completed=0",[id],|r|Ok((r.get(0)?,r.get(1)?)))?;
        let mut s=tx.prepare("SELECT h.revision,h.batch,d.event_id,d.board_comment FROM history h LEFT JOIN delivery d USING(seq) WHERE h.run=? ORDER BY revision")?;
        let mut events = vec![];
        let mut rows = s.query([id])?;
        while let Some(row) = rows.next()? {
            let batch: Value = serde_json::from_str(&row.get::<_, String>(1)?)?;
            let e = &batch[0];
            events.push(json!({"revision":row.get::<_,u32>(0)?,"phase":e["phase"],"status":e["status"],"at":e["timestamp"],
                "actor":e["actor_id"],"action":batch[1]["action"],"delta":batch[1]["token_delta"],"digest":e["signature"]["payload_digest"],
                "signature":e["signature"]["signature_base64"],"event_id":e["event_id"],"key_event":schema::key_event_type(e),
                "thread":row.get::<_,Option<String>>(2)?,"comment":row.get::<_,Option<String>>(3)?}));
        }
        Ok(Snapshot {
            run,
            board_id,
            pending,
            last_error,
            events,
        })
    }
    /// Record a new request or resolve an idempotent replay.
    ///
    /// # Errors
    /// Rejects invalid requests, idempotency conflicts and storage failures.
    pub fn submit(&self, input: Intake) -> Result<Run> {
        let mut c = self.conn()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let id = Run::id_for(&input)?;
        let request = format!("intake-{id}");
        let intent = digest(&input)?;
        if let Some(run) = duplicate(&tx, &request, &intent)? {
            return Ok(run);
        }
        let run = Run::new(&self.config, input, now_ms())?;
        tx.execute(
            "INSERT INTO runs(id,version,updated,snapshot) VALUES(?1,?2,?3,?4)",
            params![
                id,
                run.version,
                run.updated_ms,
                serde_json::to_string(&run)?
            ],
        )?;
        self.record(
            &tx,
            &run,
            &Change::created(),
            &request,
            &intent,
            &run.input.sender,
            &json!(run.input),
        )?;
        tx.commit()?;
        self.notify();
        Ok(run)
    }
    /// Commit an operation and its signed records in one transaction.
    ///
    /// # Errors
    /// Fails on a wrong revision, conflicting replay, authorization error or invalid transition.
    pub fn apply(
        &self,
        id: &str,
        version: u32,
        actor: &str,
        request: &str,
        action: Action,
    ) -> Result<Run> {
        ensure!(
            !request.is_empty() && request.len() <= 300,
            "invalid request key"
        );
        let intent = digest(&(id, version, actor, &action))?;
        let mut c = self.conn()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(run) = duplicate(&tx, request, &intent)? {
            return Ok(run);
        }
        let mut run = read_run(&tx, id)?;
        ensure!(run.version == version, "revision conflict");
        if matches!(
            action,
            Action::Start(_) | Action::Reported | Action::BrowserCheck(_)
        ) {
            ensure!(!is_pending(&tx, id)?, "waiting for Hagency readback");
            if run.module_plan.is_some() {
                let parent: String =
                    tx.query_row("SELECT board_id FROM runs WHERE id=?", [id], |r| r.get(0))?;
                ensure!(
                    self.read_modules(&tx, &run, &parent)?.is_some(),
                    "missing verified child tasks"
                );
            }
            ensure!(
                self.config.project(&run.project.id)? == &run.project,
                "project baseline/configuration changed"
            );
        }
        if matches!(
            action,
            Action::Start(_)
                | Action::Human(_)
                | Action::Built(_)
                | Action::Reviewed(_)
                | Action::BrowserCheck(_)
        ) {
            run.check_order(self.config.agents(), self.config.review_room())?;
            ensure!(!self.config.ui_only() || run.ui_order(), "UI-only profile");
        }
        if matches!(action, Action::Human(_)) {
            ensure!(actor == self.config.owner, "wrong approver");
        }
        if let Action::BrowserCheck(check) = &action {
            check.verify_local(&self.home, &run)?;
        }
        let now = now_ms();
        self.record_fleet(&tx, &run, &action, now)?;
        let change = run.advance(&action, actor, request, now)?;
        tx.execute(
            "UPDATE runs SET version=?1,updated=?2,snapshot=?3 WHERE id=?4",
            params![
                run.version,
                run.updated_ms,
                serde_json::to_string(&run)?,
                id
            ],
        )?;
        self.record(
            &tx,
            &run,
            &change,
            request,
            &intent,
            actor,
            &serde_json::to_value(action)?,
        )?;
        tx.commit()?;
        self.notify();
        Ok(run)
    }
    pub fn notify(&self) {
        self.changed.send_modify(|v| *v = v.wrapping_add(1));
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "Keep the transaction, transition and signed request fields explicit"
    )]
    fn record(
        &self,
        tx: &Connection,
        run: &Run,
        c: &Change,
        request: &str,
        intent: &str,
        actor: &str,
        action: &Value,
    ) -> Result<()> {
        let n = run.version;
        let timestamp = chrono::DateTime::from_timestamp_millis(run.updated_ms)
            .context("timestamp")?
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let id = format!("{}-{n}", run.id);
        let prior: Option<String> = tx
            .query_row(
                "SELECT batch FROM history WHERE run=? ORDER BY revision DESC LIMIT 1",
                [&run.id],
                |r| r.get(0),
            )
            .optional()?;
        let input = prior.map_or_else(
            || run.project.prd_digest.clone(),
            |s| canonical::sha256(s.as_bytes()),
        );
        let mut payload = json!({"state":run,"operation":action});
        if let Some(checkpoint) = self.fleet_checkpoint(tx, run)? {
            payload["fleet"] = checkpoint;
        }
        let output = digest(&payload)?;
        let build = run.build.as_ref();
        let links = vec![
            build.map(|b| b.commit_url.as_str()),
            build.map(|b| b.pr.as_str()),
            build.map(|b| b.report.as_str()),
            run.release.as_ref().map(|r| r.url.as_str()),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
        let mut task = json!({"schema_version":schema::TASK,"event_id":id,"timestamp":timestamp,"project_id":run.project.id,
            "task_id":run.id,"run_id":run.id,"matrix_room_id":run.input.room,"matrix_thread_event_id":run.input.root,
            "git_backend":run.project.backend,"repo_ref":run.project.repo,"baseline_sha":run.project.baseline,
            "spec_ref":run.spec.digest,"spec_revision":run.spec.revision,"phase":c.phase,"status":c.status,"actor_id":actor,
            "input_digest":input,"output_digest":output,"artifact_refs":links,"request_id":request,"signature":null,
            "round":if matches!(c.action, "reviewer_verdict" | "browser_failed") && run.stage==Stage::Queued {run.round-1} else {run.round},
            "modules":run.modules});
        if run.module_plan.is_some() {
            task["modules"] = json!(run.module_cards());
        }
        if let Some(b) = build {
            task["commit_sha"] = json!(b.sha);
        }
        if c.action == "reviewer_verdict" {
            task["findings"] = json!([run.review.as_ref().map(|r| &r.reason)]);
        }
        let memory = json!({"schema_version":schema::MEMORY,"event_id":format!("{id}-memory"),"task_id":run.id,
            "timestamp":timestamp,"project":run.project.id,"module":c.phase,"spec":run.spec.digest,
            "contributor":actor,"action":c.action,"input_digest":input,"output_digest":output,"token_delta":c.delta});
        let key = self.key.as_ref().context("read-only session")?;
        let mut batch = vec![
            key.sign(&task, "keys/workshop.pub")?,
            key.sign(&memory, "keys/workshop.pub")?,
        ];
        let role = if actor == run.input.sender {
            "human"
        } else if actor.starts_with("agent/") {
            "agent"
        } else {
            "system"
        };
        if let Some(attest) =
            identity::for_event(&batch[0], &format!("{id}-identity"), &timestamp, role)
        {
            batch.push(attest);
        }
        for v in &batch {
            schema::validate(v)?;
        }
        tx.execute("INSERT INTO history(run,revision,request,intent,snapshot,payload,batch) VALUES(?1,?2,?3,?4,?5,?6,?7)",
          params![run.id,n,request,intent,serde_json::to_string(run)?,canonical::canonical(&payload)?,canonical::canonical(&json!(batch))?])?;
        if run.input.matrix && run.stage != Stage::Complete {
            tx.execute(
                "INSERT INTO delivery(seq) VALUES(?1)",
                [tx.last_insert_rowid()],
            )?;
        }
        Ok(())
    }
    /// Determine whether the run is waiting for a board or room write.
    ///
    /// # Errors
    /// Propagates database errors.
    pub fn pending(&self, id: &str) -> Result<bool> {
        is_pending(&*self.conn()?, id)
    }
    /// Select an eligible outbox operation and its frozen revision.
    ///
    /// # Errors
    /// Rejects an unreadable or inconsistent pending operation.
    pub fn next_delivery(&self) -> Result<Option<Pending>> {
        let c = self.conn()?;
        let mut stmt=c.prepare("SELECT h.seq,h.snapshot,r.board_id,h.batch,d.attempts FROM history h JOIN delivery d USING(seq) JOIN runs r ON r.id=h.run
        WHERE d.completed=0 AND d.due<=?1 AND NOT EXISTS (SELECT 1 FROM history a JOIN delivery b USING(seq)
        WHERE a.run=h.run AND b.completed=0 AND a.seq<h.seq) ORDER BY h.seq LIMIT 1")?;
        let mut rows = stmt.query([now_ms()])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        let batch: Value = serde_json::from_str(&row.get::<_, String>(3)?)?;
        Ok(Some(Pending {
            seq: row.get(0)?,
            run: serde_json::from_str(&row.get::<_, String>(1)?)?,
            board_id: row.get(2)?,
            action: batch[1]["action"]
                .as_str()
                .context("invalid memory")?
                .to_owned(),
            attempts: row.get(4)?,
        }))
    }
    /// Associate the run with its unique Hagency task card.
    ///
    /// # Errors
    /// Fails on persistence errors or conflicting card references.
    pub fn bind_board(&self, id: &str, board: &str) -> Result<()> {
        ensure!(
            self.conn()?.execute(
                "UPDATE runs SET board_id=?1 WHERE id=?2 AND (board_id IS NULL OR board_id=?1)",
                params![board, id]
            )? == 1,
            "board id mismatch"
        );
        Ok(())
    }
    /// Acknowledge the remote event and matching board comment.
    ///
    /// # Errors
    /// Propagates database errors.
    pub fn delivered(&self, seq: i64, event: &str, comment: &str) -> Result<()> {
        ensure!(
            event.starts_with('$') && comment.starts_with("cmt_"),
            "incomplete delivery receipt"
        );
        ensure!(self.conn()?.execute("UPDATE delivery SET completed=1,error=NULL,event_id=?1,board_comment=?2 WHERE seq=?3 AND (completed=0 OR (event_id=?1 AND board_comment=?2))",params![event,comment,seq])?==1,"delivery receipt conflict");
        self.notify();
        Ok(())
    }
    /// Defer a failed operation until its next retry.
    ///
    /// # Errors
    /// Propagates database errors.
    pub fn delivery_error(&self, item: &Pending, error: &str) -> Result<()> {
        let delay = 1000_i64 * (1_i64 << item.attempts.min(6));
        self.conn()?.execute(
            "UPDATE delivery SET attempts=attempts+1,error=?1,due=?2 WHERE seq=?3",
            params![error, now_ms() + delay, item.seq],
        )?;
        self.notify();
        Ok(())
    }
    /// Resolve a previously published event to the exact task revision.
    ///
    /// # Errors
    /// Propagates read and decoding errors.
    pub fn request_for(&self, event: &str) -> Result<Option<Run>> {
        let raw:Option<String>=self.conn()?.query_row("SELECT h.snapshot FROM history h JOIN delivery d USING(seq) WHERE d.event_id=? AND d.completed=1",[event],|r|r.get(0)).optional()?;
        Ok(raw.map(|s| serde_json::from_str(&s)).transpose()?)
    }
}
fn is_pending(conn: &Connection, id: &str) -> Result<bool> {
    Ok(conn.query_row("SELECT EXISTS(SELECT 1 FROM history h JOIN delivery d USING(seq) WHERE h.run=? AND d.completed=0)",[id],|r|r.get(0))?)
}

impl Store {
    /// Check every signed output and its link to the preceding batch before exposing evidence.
    ///
    /// # Errors
    /// Rejects signature, identity, digest, revision and ledger mismatches.
    pub fn verify(&self, id: &str) -> Result<(Value, String, String)> {
        self.verify_history(id, None)
    }

    fn history_batches(&self, id: &str, chosen: Option<&Run>) -> Result<(Run, Vec<HistoryBatch>)> {
        let mut c = self.conn()?;
        let tx = c.transaction()?;
        let current = read_run(&tx, id)?;
        let run = if let Some(earlier) = chosen {
            ensure!(
                earlier.version > 0
                    && earlier.version <= current.version
                    && earlier.id == current.id,
                "unsupported replay"
            );
            earlier.clone()
        } else {
            current
        };
        let mut stmt=tx.prepare("SELECT revision,payload,batch,snapshot FROM history WHERE run=?1 AND (?2 IS NULL OR revision<=?2) ORDER BY revision")?;
        let batches = stmt
            .query_map(params![id, chosen.map(|r| r.version)], |row| {
                Ok((
                    row.get::<_, u32>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok((run, batches))
    }

    pub(crate) fn workshop_public(&self) -> &str {
        &self.public_key
    }
    pub(crate) fn sign_fleet(&self, value: &Value) -> Result<Value> {
        ensure!(
            value["schema_version"] == "gitfab.fleet-entry.v1"
                || value["schema_version"] == "gitfab.fleet-event.v1"
                    && value["actor"] == "workshop",
            "not a dispatch or receipt"
        );
        Ok(self
            .key
            .as_ref()
            .context("read-only session")?
            .sign(value, "keys/workshop.pub")?)
    }

    pub(crate) fn verify_history(
        &self,
        id: &str,
        chosen: Option<&Run>,
    ) -> Result<(Value, String, String)> {
        let (run, batches) = self.history_batches(id, chosen)?;
        let mut ring = Keyring::default();
        ring.insert("workshop", &self.public_key)?;
        let mut all = vec![];
        let mut context = String::new();
        let mut events = String::new();
        let mut prior = run.project.prd_digest.clone();
        let mut n = 0;
        for (revision, payload, raw, snapshot) in batches {
            n += 1;
            ensure!(revision == n, "history gap");
            let v: Value = serde_json::from_str(&payload)?;
            let saved: Value = serde_json::from_str(&snapshot)?;
            ensure!(
                v["state"] == saved && saved["id"] == id && saved["version"] == n,
                "history mismatch"
            );
            if n == run.version {
                ensure!(saved == json!(run), "current state mismatch");
            }
            let batch: Vec<Value> = serde_json::from_str(&raw)?;
            ensure!(
                matches!(batch.len(), 2 | 3)
                    && batch[0]["schema_version"] == schema::TASK
                    && batch[1]["schema_version"] == schema::MEMORY,
                "event pair missing"
            );
            ensure!(
                batch[0]["event_id"] == format!("{id}-{n}")
                    && batch[1]["event_id"] == format!("{id}-{n}-memory"),
                "wrong event key"
            );
            if n == run.version && run.module_plan.is_some() {
                ensure!(
                    batch[0]["modules"] == json!(run.module_cards()),
                    "signed module state mismatch"
                );
            }
            let actor = batch[0]["actor_id"].as_str().context("actor missing")?;
            let role = if actor == run.input.sender {
                "human"
            } else if actor.starts_with("agent/") {
                "agent"
            } else {
                "system"
            };
            let expected = identity::for_event(
                &batch[0],
                &format!("{id}-{n}-identity"),
                batch[0]["timestamp"].as_str().context("timestamp")?,
                role,
            );
            ensure!(expected.as_ref() == batch.get(2), "identity record changed");
            for event in batch {
                let kind = schema::validate(&event)?;
                ensure!(event["task_id"] == id, "wrong event owner");
                if kind != schema::IDENTITY {
                    ring.verify(&event)?;
                    ensure!(
                        event["input_digest"] == prior && event["output_digest"] == digest(&v)?,
                        "history digest mismatch"
                    );
                }
                events.push_str(&canonical::canonical(&event)?);
                events.push('\n');
                all.push(event);
            }
            context.push_str(&payload);
            context.push('\n');
            prior = canonical::sha256(raw.as_bytes());
        }
        ensure!(
            n == run.version && identity::check(&all).is_empty(),
            "identity or version mismatch"
        );
        let mut ledger = Ledger::default();
        ensure!(
            ledger.read(&events, 1).is_empty(),
            "ledger validation failed"
        );
        let summary = ledger
            .summary()
            .map_err(|_| anyhow::anyhow!("ledger conflict"))?;
        ensure!(
            summary["token_total"] == run.tokens,
            "ledger total mismatch"
        );
        Ok((summary, events, context))
    }

    pub(crate) fn sign_manifest(&self, value: &Value) -> Result<Value> {
        ensure!(
            value["schema_version"] == "gitfab.evidence.v1"
                || value["schema_version"] == crate::handoff::FORMAT
                || value["schema_version"] == "gitfab.anchors.v1",
            "unsupported manifest type"
        );
        Ok(self
            .key
            .as_ref()
            .context("read-only session")?
            .sign(value, "keys/workshop.pub")?)
    }

    /// Compare both journal streams with their committed versions.
    ///
    /// # Errors
    /// Returns an error if the Git projection cannot be examined.
    pub fn git_matches(&self, id: &str, events: &str, context: &str) -> Result<bool> {
        Ok(self.committed(id, "events.jsonl", events)?
            && self.committed(id, "context.jsonl", context)?)
    }

    fn committed(&self, id: &str, file: &str, data: &str) -> Result<bool> {
        let repo = self.home.join("memory");
        let path = repo.join(id).join(file);
        if !repo.join(".git").is_dir()
            || repo.join(id).is_symlink()
            || path.is_symlink()
            || !fs::read_to_string(path).is_ok_and(|s| s == data)
        {
            return Ok(false);
        }
        let output = Command::new("git")
            .args([
                "--no-replace-objects",
                "cat-file",
                "blob",
                &format!("HEAD:{id}/{file}"),
            ])
            .current_dir(&repo)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .output()?;
        Ok(output.status.success() && output.stdout == data.as_bytes())
    }

    /// Regenerate only a missing suffix. Refuse edited or truncated committed files.
    ///
    /// # Errors
    /// Rejects a bad journal, divergent history or failed Git operations.
    pub fn sync_git(&self, id: &str) -> Result<Value> {
        ensure!(!self.observer(), "read-only workshop");
        // All projects share one index. Read history after taking the lock, so a
        // waiting writer never attempts to project an older, shorter prefix.
        let journal = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.home.join("memory.lock"))?;
        journal.lock()?;
        let (summary, events, context) = self.verify(id)?;
        let (decisions, _) = self.decision_log(&events, &context)?;
        let repo = self.home.join("memory");
        let git = |args: &[&str]| memory_git(&repo, args);
        let dir = repo.join(id);
        fs::create_dir_all(&dir)?;
        if !repo.join(".git").exists() {
            git(&["init", "-q", "-b", "main"])?;
        }
        let mut changed = false;
        for (file, data) in [
            ("events.jsonl", &events),
            ("context.jsonl", &context),
            ("decisions.jsonl", &decisions),
        ] {
            let path = dir.join(file);
            let prior = match fs::read_to_string(&path) {
                Ok(s) => s,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
                Err(e) => return Err(e.into()),
            };
            ensure!(data.starts_with(&prior), "journal conflict in {file}");
            ensure!(
                !path.is_symlink() && !dir.is_symlink(),
                "invalid memory path"
            );
            let committed = Command::new("git")
                .args(["cat-file", "blob", &format!("HEAD:{id}/{file}")])
                .current_dir(&repo)
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .output()?;
            if committed.status.success() {
                ensure!(
                    prior.as_bytes().starts_with(&committed.stdout),
                    "missing or truncated Git memory in {file}"
                );
            }
            if prior.len() < data.len() {
                let mut f = fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&path)?;
                f.write_all(&data.as_bytes()[prior.len()..])?;
                f.sync_all()?;
                changed = true;
            }
        }
        if changed
            || !git(&[
                "status",
                "--porcelain",
                "--",
                &format!("{id}/events.jsonl"),
                &format!("{id}/context.jsonl"),
                &format!("{id}/decisions.jsonl"),
            ])?
            .stdout
            .is_empty()
        {
            let a = format!("{id}/context.jsonl");
            let b = format!("{id}/events.jsonl");
            let d = format!("{id}/decisions.jsonl");
            git(&["add", "--", &a, &b, &d])?;
            git(&[
                "commit",
                "-q",
                "-m",
                &format!("Record {id}"),
                "--",
                &a,
                &b,
                &d,
            ])?;
        }
        Ok(summary)
    }
    /// Filter committed memory records and return their corresponding contexts.
    ///
    /// # Errors
    /// Fails on a corrupted journal, modified projection or missing decision.
    pub fn search(
        &self,
        id: &str,
        module: Option<&str>,
        spec: Option<&str>,
        contributor: Option<&str>,
    ) -> Result<Vec<Value>> {
        let (_, expected, context) = self.verify(id)?;
        ensure!(
            self.git_matches(id, &expected, &context)?,
            "memory not committed to Git"
        );
        let dir = self.home.join("memory").join(id);
        let events = fs::read_to_string(dir.join("events.jsonl"))?;
        ensure!(
            events == expected && fs::read_to_string(dir.join("context.jsonl"))? == context,
            "Git memory does not match signed journal"
        );
        let details: Vec<_> = context.lines().collect();
        let mut found = vec![];
        for line in events.lines() {
            let e: Value = serde_json::from_str(line)?;
            if e["schema_version"] == schema::MEMORY
                && spec.is_none_or(|v| e["spec"] == v)
                && contributor.is_none_or(|v| e["contributor"] == v)
            {
                let n = e["event_id"]
                    .as_str()
                    .context("event id")?
                    .trim_end_matches("-memory")
                    .rsplit('-')
                    .next()
                    .context("revision")?
                    .parse::<usize>()?;
                let detail: Value = serde_json::from_str(
                    details
                        .get(n.saturating_sub(1))
                        .context("missing decision")?,
                )?;
                if module.is_none_or(|name| modules::matches(name, &e, &detail["state"])) {
                    found.push(json!({"event":e,"context":detail}));
                }
            }
        }
        Ok(found)
    }
}

impl Store {
    /// Return the task state recorded at a particular revision.
    ///
    /// # Errors
    /// Fails on an unknown revision or undecodable snapshot.
    pub fn view_at(&self, id: &str, revision: u32) -> Result<Run> {
        let raw: String = self.conn()?.query_row(
            "SELECT snapshot FROM history WHERE run=? AND revision=?",
            params![id, revision],
            |r| r.get(0),
        )?;
        Ok(serde_json::from_str(&raw)?)
    }
    /// True only after the Git projection has acknowledged this exact revision.
    pub(crate) fn remembered(&self, run: &Run) -> Result<bool> {
        Ok(self.conn()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM history WHERE run=? AND revision=? AND seq<=CAST((SELECT value FROM settings WHERE key='git_cursor') AS INTEGER))",
            params![run.id,run.version],|row|row.get(0))?)
    }
    /// Commit new decisions and advance the durable Git cursor.
    ///
    /// # Errors
    /// Does not advance past an entry that failed verification or commit.
    pub fn remember_new(&self) -> Result<()> {
        let cursor = self
            .setting("git_cursor")?
            .unwrap_or_default()
            .parse::<i64>()
            .unwrap_or_default();
        let c = self.conn()?;
        let top: i64 = c.query_row("SELECT IFNULL(MAX(seq),0) FROM history", [], |r| r.get(0))?;
        if top > cursor {
            let mut stmt = c.prepare("SELECT DISTINCT run FROM history WHERE seq>? AND seq<=?")?;
            let ids = stmt
                .query_map(params![cursor, top], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            drop(stmt);
            drop(c);
            for id in ids {
                self.sync_git(&id)?;
            }
            self.put("git_cursor", &top.to_string())?;
        }
        Ok(())
    }
}

fn memory_git(repo: &Path, args: &[&str]) -> Result<std::process::Output> {
    let out = Command::new("git")
        .args([
            "-c",
            "user.name=GitFab",
            "-c",
            "user.email=gitfab@localhost",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .current_dir(repo)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()?;
    ensure!(
        out.status.success(),
        "memory git operation failed: {}",
        args[0]
    );
    Ok(out)
}
