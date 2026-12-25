use super::{
    Context, EVENT, Engine, Policy, Result, Value, canonical, check_key, digest, ensure, json,
    verify,
};
use crate::domain::Stage as S;
use crate::{now_ms, store::Store};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::fs;

pub(super) struct Journal {
    pub engine: Engine,
    pub anchor: Value,
    pub tip: String,
    pub seq: i64,
    pub observed: i64,
}

fn binding(db: &Connection) -> Result<String> {
    Ok(
        db.query_row("SELECT value FROM settings WHERE key='binding'", [], |r| {
            r.get(0)
        })?,
    )
}

fn authority(store: &Store) -> Result<String> {
    let path = store.home.join("keys/fleet-authority.pub");
    ensure!(
        path.symlink_metadata()?.is_file(),
        "expected a pinned authority file"
    );
    let key = fs::read_to_string(path)?.trim().to_owned();
    check_key(&key)?;
    Ok(key)
}

impl Journal {
    pub(super) fn new(raw: &Value, root: &str, workshop: &str) -> Result<Self> {
        verify(raw, root, false)?;
        let policy: Policy = serde_json::from_value(canonical::payload(raw))?;
        let engine = Engine::new(policy, root.to_owned(), workshop.to_owned())?;
        let tip = digest(&(raw, root, workshop))?;
        Ok(Self {
            engine,
            anchor: raw.clone(),
            tip,
            seq: 0,
            observed: 0,
        })
    }

    fn bind(&self, db: &Connection, store: &Store) -> Result<()> {
        let p = &self.engine.policy;
        let cfg = &store.config;
        ensure!(
            p.scope == binding(db)?
                && p.owner == cfg.owner
                && cfg
                    .hagency
                    .as_ref()
                    .is_some_and(|h| h.coordinator == p.coordinator)
                && cfg.projects.len() == p.projects.len()
                && cfg
                    .projects
                    .iter()
                    .all(|item| p.projects.contains(&item.id))
                && cfg.agents().is_some(),
            "policy does not cover the configured workshop and agents"
        );
        Ok(())
    }

    pub(super) fn activate(db: &Connection, store: &Store, policy: &Value) -> Result<Self> {
        let root = authority(store)?;
        let journal = Self::new(policy, &root, store.workshop_public())?;
        journal.bind(db, store)?;
        // Existing finished work stays historical. Never convert a partially executed
        // or still-running order into a signed reservation.
        let mut query = db.prepare("SELECT snapshot FROM runs")?;
        for row in query.query_map([], |r| r.get::<_, String>(0))? {
            let run: crate::domain::Run = serde_json::from_str(&row?)?;
            ensure!(
                matches!(
                    run.stage,
                    S::AwaitingSpec
                        | S::NeedsRevision
                        | S::Complete
                        | S::UiReviewed
                        | S::Failed
                        | S::RolledBack
                ) || (run.stage == S::Queued && run.round == 0 && run.build.is_none()),
                "finish in-flight work before enabling signed admission"
            );
        }
        drop(query);
        db.execute(
            "INSERT INTO fleet_policy(id,policy,authority) VALUES(1,?1,?2)",
            params![canonical::canonical(policy)?, root],
        )?;
        Ok(journal)
    }

    pub(super) fn load(db: &Connection, store: &Store) -> Result<Option<Self>> {
        let activated: Option<(String, String)> = db
            .query_row(
                "SELECT policy,authority FROM fleet_policy WHERE id=1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((raw, root)) = activated else {
            ensure!(
                !store.home.join("keys/fleet-authority.pub").try_exists()?
                    && std::env::var_os("GITFAB_FLEET_REQUIRED").is_none(),
                "required fleet policy is missing"
            );
            return Ok(None);
        };
        ensure!(root == authority(store)?, "pinned fleet authority changed");
        let mut state = Self::new(&serde_json::from_str(&raw)?, &root, store.workshop_public())?;
        state.bind(db, store)?;
        let mut stmt = db.prepare("SELECT seq,entry FROM fleet_journal ORDER BY seq")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let seq: i64 = row.get(0)?;
            let item: Value = serde_json::from_str(&row.get::<_, String>(1)?)?;
            ensure!(item["seq"] == seq, "reordered receipt");
            state.replay(&item)?;
        }
        Ok(Some(state))
    }

    pub(super) fn replay(&mut self, item: &Value) -> Result<()> {
        verify(item, &self.engine.workshop, true)?;
        let observed = item["received_ms"]
            .as_i64()
            .context("missing observation time")?;
        ensure!(
            item["schema_version"] == "gitfab.fleet-entry.v1"
                && item["previous"] == self.tip
                && item["seq"] == self.seq + 1
                && observed >= self.observed,
            "invalid fleet history"
        );
        let event = &item["event"];
        ensure!(
            self.engine
                .apply(event, observed, event["actor"] == "workshop")?,
            "replayed signed receipt"
        );
        self.tip = digest(item)?;
        self.observed = observed;
        self.seq += 1;
        Ok(())
    }

    pub(super) fn append(
        &mut self,
        store: &Store,
        db: &Connection,
        raw: &Value,
        internal: bool,
        now: i64,
    ) -> Result<bool> {
        ensure!(
            now >= self.observed,
            "local admission clock moved backwards"
        );
        if !self.engine.apply(raw, now, internal)? {
            return Ok(false);
        }
        let seq = self.seq + 1;
        let item = store.sign_fleet(&json!({"schema_version":"gitfab.fleet-entry.v1",
            "seq":seq,"received_ms":now,"previous":self.tip,"event":raw}))?;
        db.execute(
            "INSERT INTO fleet_journal(seq,entry) VALUES(?1,?2)",
            params![seq, canonical::canonical(&item)?],
        )?;
        self.tip = digest(&item)?;
        self.seq = seq;
        self.observed = now;
        Ok(true)
    }

    pub(super) fn system(
        &mut self,
        store: &Store,
        db: &Connection,
        project: &str,
        body: &Value,
        now: i64,
    ) -> Result<()> {
        let raw = store.sign_fleet(
            &json!({"schema_version":EVENT,"scope":self.engine.policy.scope,
            "project":project,"actor":"workshop","nonce":format!("dispatcher-{}",self.seq+1),
            "issued_ms":now,"body":body}),
        )?;
        ensure!(
            self.append(store, db, &raw, true, now)?,
            "duplicate internal action"
        );
        Ok(())
    }
}

impl Store {
    pub(super) fn fleet_edit(&self, raw: &Value, activate: bool) -> Result<Value> {
        ensure!(!self.observer(), "read-only workshop");
        let mut conn = self.conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (state, inserted) = if activate {
            (Journal::activate(&tx, self, raw)?, true)
        } else {
            let mut state = Journal::load(&tx, self)?.context("no fleet policy")?;
            if raw["body"]["kind"] == "consent" {
                let id = raw["body"]["task"].as_str().context("missing task")?;
                let data: String =
                    tx.query_row("SELECT snapshot FROM runs WHERE id=?1", [id], |r| r.get(0))?;
                let run: crate::domain::Run = serde_json::from_str(&data)?;
                let item = &raw["body"];
                ensure!(
                    raw["project"] == run.project.id
                        && item["spec"] == run.spec.digest
                        && item["approval"] == json!(run.spec.approval_event)
                        && run.spec.approved_by.as_deref() == Some(&self.config.owner)
                        && item["team"] == json!(run.order.context("no approved roles")?.agents),
                    "consent does not match the original human decision"
                );
            }
            let inserted = state.append(self, &tx, raw, false, now_ms())?;
            (state, inserted)
        };
        tx.commit()?;
        if inserted {
            self.notify();
        }
        Ok(json!({"accepted":inserted,"seq":state.seq,"tip":state.tip}))
    }

    pub(super) fn fleet_export(&self) -> Result<Value> {
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        let state = Journal::load(&tx, self)?.context("no fleet policy")?;
        let mut stmt = tx.prepare("SELECT entry FROM fleet_journal ORDER BY seq")?;
        let values = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .map(|v| Ok(serde_json::from_str::<Value>(&v?)?))
            .collect::<Result<Vec<_>>>()?;
        Ok(
            json!({"schema_version":"gitfab.fleet-archive.v1","policy":state.anchor,
            "events":values,"tip":state.tip,"seq":state.seq}),
        )
    }
}
