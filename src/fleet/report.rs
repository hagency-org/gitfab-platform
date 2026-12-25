use super::journal::Journal;
use super::{Context, Engine, Result, Value, ensure, json};
use crate::{domain::Run, now_ms, store::Store};

impl Engine {
    pub(super) fn totals(&self, project: &str) -> Result<Value> {
        ensure!(
            self.policy.projects.iter().any(|v| v == project),
            "unknown project"
        );
        let mut reserved = 0_u64;
        let mut charged = 0_u64;
        let mut released = 0_u64;
        let mut models = 0_u64;
        let mut authorized = 0_u64;
        let mut outstanding = 0;
        for h in self.holds.values().filter(|h| h.project == project) {
            authorized = authorized
                .checked_add(h.placement.reserve)
                .context("authorization overflow")?;
            if h.settled() {
                charged = charged
                    .checked_add(h.charged())
                    .context("charges overflow")?;
                released = released
                    .checked_add(h.placement.reserve - h.charged())
                    .context("release overflow")?;
                models = models
                    .checked_add(h.usage.as_ref().context("unmetered work")?.model_tokens)
                    .context("token overflow")?;
            } else {
                reserved = reserved
                    .checked_add(h.placement.reserve)
                    .context("reserve overflow")?;
                outstanding += 1;
            }
        }
        let earned = self
            .scores
            .iter()
            .filter(|(id, r)| {
                self.holds[*id].project == project && r.recipient == self.policy.owner
            })
            .map(|(_, r)| r.earned)
            .sum::<u64>();
        let available = self.balance(project, &self.policy.owner);
        ensure!(
            authorized == charged + released + reserved
                && self.policy.opening + earned == available + charged + reserved,
            "compute balance mismatch"
        );
        Ok(
            json!({"opening":self.policy.opening,"earned":earned,"available":available,
            "authorized":authorized,"charged":charged,"released":released,"reserved":reserved,
            "model_tokens":models,"pending_receipts":outstanding,"difference":0}),
        )
    }

    pub(super) fn report(&self, project: &str, now: i64) -> Result<Value> {
        let totals = self.totals(project)?;
        let mut actors = Vec::new();
        let mut activity = Vec::new();
        for (key, grant) in &self.grants {
            if key.0 != project {
                continue;
            }
            let pulse = self.pulses.get(key);
            let valid = !self.revoked.contains(key) && grant.valid(now);
            let ready = valid && pulse.is_some_and(|p| p.expires_ms > now && p.available > 0);
            actors.push(json!({"actor":grant.actor,"owner":grant.owner,"role":grant.role,
                "capabilities":grant.capabilities,"key":grant.public_key,"generation":grant.generation,
                "node":grant.node,"valid":valid,"revoked":self.revoked.contains(key),"online":ready,
                "pulse":pulse,"source":if grant.pool().is_some(){"pool"}else{"personal"},
                "rating":self.score(project,&grant.actor),"owner_balance":self.balance(project,&grant.owner)}));
        }
        for (id, h) in &self.holds {
            if h.project != project {
                continue;
            }
            let end = h.finish.as_ref();
            let award = self.scores.get(id);
            activity.push(json!({"id":id,"ticket":h.ticket,"placement":h.placement,
                "result":end,"outcome":end.map(Finish::outcome).transpose()?,
                "attested":h.attested,"usage":h.usage,"settled":h.settled(),
                "charged":if h.settled(){Some(h.charged())}else{None},
                "score":award,"credit":award.map(|v|v.earned),"recipient":award.map(|v|&v.recipient)}));
        }
        Ok(
            json!({"schema_version":"gitfab.fleet-report.v1","scope":self.policy.scope,
            "project":project,"actors":actors,"totals":totals,"work":activity}),
        )
    }
}

impl Journal {
    pub(super) fn report(&self, project: &str, now: i64) -> Result<Value> {
        let mut report = self.engine.report(project, now)?;
        report["seq"] = json!(self.seq);
        report["tip"] = json!(self.tip);
        Ok(report)
    }
}

impl Store {
    pub(super) fn fleet_status(&self, project: &str) -> Result<Value> {
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        let state = Journal::load(&tx, self)?.context("no fleet policy")?;
        state.report(project, now_ms())
    }

    pub(crate) fn fleet_checkpoint(
        &self,
        db: &rusqlite::Connection,
        run: &Run,
    ) -> Result<Option<Value>> {
        let Some(s) = Journal::load(db, self)? else {
            return Ok(None);
        };
        Ok(Some(
            json!({"verified":true,"historical":true,"project":run.project.id,"revision":run.version,
            "seq":s.seq,"tip":s.tip,"totals":s.engine.totals(&run.project.id)?}),
        ))
    }

    pub(crate) fn fleet_view(&self, run: &Run, history: bool) -> Result<Value> {
        if history {
            let (_, _, context) = self.verify_history(&run.id, Some(run))?;
            let entry: Value =
                serde_json::from_str(context.lines().last().context("missing history")?)?;
            return Ok(entry["fleet"].clone());
        }
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        if self.observer() && !tx.table_exists(None, "fleet_policy")? {
            ensure!(
                !self.home.join("keys/fleet-authority.pub").try_exists()?,
                "policy unavailable"
            );
            return Ok(Value::Null);
        }
        let Some(state) = Journal::load(&tx, self)? else {
            return Ok(Value::Null);
        };
        let project = &run.project.id;
        let now = now_ms();
        let online = state
            .engine
            .pulses
            .iter()
            .filter(|(k, p)| {
                k.0 == *project
                    && p.expires_ms > now
                    && p.available > 0
                    && state.engine.actor(project, &k.1, now).is_ok()
            })
            .count();
        let held = run
            .stage
            .job()
            .and_then(|job| state.engine.start(run, job, now).err())
            .map(|e| hold_message(&e.to_string()));
        Ok(
            json!({"verified":true,"online":online,"totals":state.engine.totals(project)?,
            "held":held,"seq":state.seq,"project":project}),
        )
    }
}
use super::accounting::Finish;

fn hold_message(detail: &str) -> &'static str {
    match detail {
        "waiting for a signed task consent" => "等待确认人签署对应任务的授权",
        "previous action is unconfirmed or still running" => "等待上一轮的行为签名或计量回执",
        "waiting for a heartbeat" | "device busy or stale" => "执行设备忙碌或缺少有效心跳",
        "insufficient authorized compute balance" => "项目余额或本任务预算不足",
        "rating below project minimum" => "贡献者评分低于当前项目要求",
        "missing signed release permit" => "等待签发人核对评分和结算并授权发布",
        "actor revoked or permission expired" => "参与者权限已过期或已被吊销",
        _ => "请在私有工坊核对签名、成员权限与执行记录",
    }
}
