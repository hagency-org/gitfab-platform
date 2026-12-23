//! Separate signed observations from the workflow journal. A notice never completes a job.
use super::{
    Connection, Context, Key, Keyring, OptionalExtension, Result, Store, TransactionBehavior,
    Value, digest, ensure, json, params,
};
use crate::domain::{Job, Run};
use serde::Serialize;

const FORMAT: &str = "gitfab.assignment_observation.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Signal {
    Dispatched,
    Waiting,
    Processing,
    Delivery,
    Failed,
    Rejected,
    Expired,
    Interrupted,
    Received,
}

#[derive(Clone, Debug)]
pub(crate) struct Notice {
    pub state: Signal,
    pub device: &'static str,
    pub at: i64,
}

impl Notice {
    pub fn from_content(content: &Value, root: &str) -> Option<Self> {
        let notice = &content["org.hagency.request_notice"];
        let relation = &content["m.relates_to"];
        let at = notice["observedAtMs"].as_i64()?;
        if at <= 0
            || content["msgtype"] != "m.notice"
            || !root.starts_with('$')
            || content.get("m.new_content").is_some()
            || relation["rel_type"] != "m.thread"
            || relation["event_id"] != root
            || relation.get("m.in_reply_to").is_some()
            || content["org.hagency.request_event_id"] != root
            || notice["version"] != 1
            || notice["requestEventId"] != root
        {
            return None;
        }
        let state = match notice["kind"].as_str()? {
            "waiting" => Signal::Waiting,
            "processing" => Signal::Processing,
            "delivery" => Signal::Delivery,
            "failed" => Signal::Failed,
            "expired" => Signal::Expired,
            "rejected" => Signal::Rejected,
            "interrupted" => Signal::Interrupted,
            _ => return None,
        };
        let device = match notice["deviceState"].as_str() {
            Some("ready") => "ready",
            Some("offline") => "offline",
            Some("not_running") => "not_running",
            Some("unassigned") => "unassigned",
            _ => "unobserved",
        };
        Some(Self { state, device, at })
    }

    pub fn candidate(event: &Value, room: &str, agent: &str, request: &str) -> bool {
        event["type"] == "m.room.message"
            && event["sender"] == agent
            && event.get("room_id").is_none_or(|v| v == room)
            && event.get("state_key").is_none()
            && event["event_id"]
                .as_str()
                .is_some_and(|id| id.starts_with('$') && id != request && id.len() <= 255)
            && event["unsigned"].get("redacted_because").is_none()
            && event["unsigned"]["m.relations"].get("m.replace").is_none()
            && Self::from_content(&event["content"], request).is_some()
    }
}

impl Signal {
    pub fn terminal(self) -> bool {
        matches!(
            self,
            Self::Expired | Self::Interrupted | Self::Rejected | Self::Failed
        )
    }

    pub fn message(self) -> &'static str {
        match self {
            Self::Expired => "Hagency 派工已过期，需核对执行端后人工恢复",
            Self::Interrupted => "Hagency 任务被中断，结果未知，需核对原派工",
            Self::Rejected => "Hagency 拒绝派工，请检查权限和额度",
            Self::Failed => "Hagency 报告执行失败，请核对执行日志",
            _ => "等待 Hagency 回复",
        }
    }
}

pub(crate) struct Observation<'a> {
    pub run: &'a Run,
    pub request: &'a str,
    pub role: &'a str,
}

impl Observation<'_> {
    fn record(&self, meta: &Value, notice: &Notice, coordinator: &str) -> Result<Value> {
        let run = self.run;
        let role = self.role;
        let team = &run.order.as_ref().context("missing assigned roles")?.agents;
        let agent = team.actor(role)?;
        let sender = if notice.state == Signal::Dispatched {
            coordinator
        } else {
            agent
        };
        let event = meta["event_id"].as_str().context("missing event")?;
        let at = meta["origin_server_ts"].as_i64().context("missing time")?;
        ensure!(
            at > 0
                && notice.at > 0
                && event.starts_with('$')
                && event.len() <= 255
                && meta["sender"] == sender
                && (self.request == event) == (notice.state == Signal::Dispatched)
                && matches!(
                    (role, run.stage.active()),
                    ("implementer", Some(Job::Execute)) | ("reviewer", Some(Job::Review))
                ),
            "different actor or assignment"
        );
        Ok(
            json!({"schema_version":FORMAT,"run":run.id,"project":run.project.id,"spec":run.spec.digest,
            "revision":run.version,"round":run.round,"role":role,"agent":agent,
            "request":self.request,"event":event,"at":at,"observed":notice.at,
            "state":notice.state,"device":notice.device}),
        )
    }

    pub fn save(&self, store: &Store, meta: &Value, n: &Notice) -> Result<()> {
        let source = store
            .config
            .hagency
            .as_ref()
            .context("missing coordinator")?;
        let body = self.record(meta, n, &source.coordinator)?;
        let key = store.key.as_ref().context("read-only view")?;
        let name = format!("{}-{}-{}", self.run.id, self.run.version, self.role);
        let mut conn = store.conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let request:String=tx.query_row(
            "SELECT a.request_event FROM assignments a JOIN runs r ON a.run=r.id AND a.version=r.version
            WHERE a.id=?1 AND a.run=?2 AND a.version=?3",params![name,self.run.id,self.run.version],|row|row.get(0))?;
        ensure!(request == self.request, "assignment changed");
        let added = append(&tx, key, &name, &body)?;
        tx.commit()?;
        if added {
            store.notify();
        }
        Ok(())
    }

    pub fn sent(&self, store: &Store, meta: &Value, signal: Signal) -> Result<()> {
        self.save(
            store,
            meta,
            &Notice {
                state: signal,
                device: "unobserved",
                at: meta["origin_server_ts"]
                    .as_i64()
                    .context("missing event timestamp")?,
            },
        )
    }
}

fn append(db: &Connection, key: &Key, assignment: &str, body: &Value) -> Result<bool> {
    let event = body["event"].as_str().context("missing event")?;
    let existing: Option<String> = db
        .query_row(
            "SELECT signed FROM assignment_observations WHERE event=?1",
            [event],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(existing) = existing {
        let signed: Value = serde_json::from_str(&existing)?;
        ensure!(
            signed["observation"] == *body,
            "inconsistent Matrix readback"
        );
        return Ok(false);
    }
    let last: Option<String> = db
        .query_row(
            "SELECT signed FROM assignment_observations
        WHERE assignment=?1 ORDER BY seq DESC LIMIT 1",
            [assignment],
            |r| r.get(0),
        )
        .optional()?;
    let prior = last
        .map(|v| serde_json::from_str::<Value>(&v))
        .transpose()?;
    ensure!(
        prior.is_none() == (body["state"] == "dispatched"),
        "unbound observation"
    );
    let value = json!({"schema_version":FORMAT,"assignment":assignment,
            "previous":digest(&prior)?,"observation":body});
    let signed = key.sign(&value, "keys/workshop.pub")?;
    db.execute(
        "INSERT INTO assignment_observations(assignment,event,signed) VALUES(?1,?2,?3)",
        params![assignment, event, serde_json::to_string(&signed)?],
    )?;
    Ok(true)
}

fn read(db: &Connection, public: &str, run: &str, version: u32) -> Result<Vec<Value>> {
    let mut keys = Keyring::default();
    keys.insert("workshop", public)?;
    let mut stmt = db.prepare(
        "SELECT s.signed,s.event,a.version,a.request_event,a.id FROM assignments a
         JOIN assignment_observations s ON a.id=s.assignment
         WHERE a.run=?1 AND a.version<=?2 ORDER BY a.version,s.seq LIMIT 1025",
    )?;
    let mut rows = stmt.query(params![run, version])?;
    let mut result = Vec::new();
    let mut previous: Option<Value> = None;
    while let Some(row) = rows.next()? {
        let value: Value = serde_json::from_str(&row.get::<_, String>(0)?)?;
        keys.verify(&value)?;
        let item = &value["observation"];
        let id = row.get::<_, String>(4)?;
        if previous.as_ref().is_some_and(|v| v["assignment"] != id) {
            previous = None;
        }
        ensure!(
            result.len() < 1024
                && value["schema_version"] == FORMAT
                && value["assignment"] == id
                && value["previous"] == digest(&previous)?
                && item["run"] == run
                && item["event"] == row.get::<_, String>(1)?
                && item["revision"] == row.get::<_, u32>(2)?
                && item["request"] == row.get::<_, String>(3)?
                && previous.is_none() == (item["state"] == "dispatched"),
            "unverified observation"
        );
        let mut safe = item.clone();
        safe["digest"] = value["signature"]["payload_digest"].clone();
        result.push(safe);
        previous = Some(value);
    }
    Ok(result)
}

impl Store {
    pub(crate) fn observations(&self, run: &Run) -> Result<Vec<Value>> {
        // A read-only, bound production monitor can verify these rows using only
        // the public key. Rehearsal showcases never expose role observations.
        if run.order.is_none() || (self.observer() && self.config.mode != crate::Mode::Live) {
            return Ok(Vec::new());
        }
        let conn = self.conn()?;
        read(&conn, &self.public_key, &run.id, run.version)
    }
}

#[cfg(test)]
mod tests;
