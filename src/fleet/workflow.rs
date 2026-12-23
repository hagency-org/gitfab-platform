use super::journal::Journal;
use super::{Context, Engine, Result, Ticket, Value, bail, ensure, index, json};
use crate::{
    domain::{Action, Decision, Job, Run},
    now_ms,
    store::Store,
};
use rusqlite::Connection;

fn ticket(run: &Run, job: Job, version: u32) -> Result<Ticket> {
    let role = match job {
        Job::Execute => "implementer",
        Job::Review => "reviewer",
        _ => bail!("this phase has no room actor"),
    };
    ensure!(
        run.spec.approved_by.as_deref() == Some(&run.input.sender),
        "no human approval"
    );
    Ok(Ticket {
        task: run.id.clone(),
        spec: run.spec.digest.clone(),
        version,
        approval: run
            .spec
            .approval_event
            .clone()
            .context("missing decision event")?,
        team: run.order.as_ref().context("no room agents")?.agents.clone(),
        round: run.round,
        role: role.into(),
    })
}

impl Engine {
    pub(super) fn start(&self, run: &Run, job: Job, now: i64) -> Result<Option<Value>> {
        let project = &run.project.id;
        let commit = || run.build.as_ref().context("missing implementation");
        match job {
            Job::Execute | Job::Review => {
                let t = ticket(run, job, run.version + 1)?;
                let placement = self.plan(project, &t, now)?;
                Ok(Some(
                    json!({"kind":"reserve","ticket":t,"placement":placement}),
                ))
            }
            Job::Release => {
                self.can_publish(project, &run.id, &run.spec.digest, &commit()?.sha, now)?;
                Ok(None)
            }
            Job::Deploy | Job::Restore => {
                let release = run.release.as_ref().context("no approved release")?;
                let permit = self.permits.get(&run.id).context("unknown permit")?;
                let hold = &self.holds[&permit.review];
                let team = run.order.as_ref().context("missing team")?;
                let generations = self.generations(project, &team.agents, now)?;
                ensure!(
                    self.issues.get(&run.id) == Some(&release.archive_digest)
                        && permit.commit == release.sha
                        && permit.spec == run.spec.digest
                        && self.consents[&index(project, &hold.ticket.task)].generations
                            == generations,
                    "release or contributor eligibility changed"
                );
                Ok(None)
            }
            Job::Rollback => Ok(None),
        }
    }
}

fn finish(run: &Run, action: &Action) -> Option<Value> {
    let id = format!("{}-{}", run.id, run.version);
    match action {
        Action::Built(b) => Some(json!({"kind":"finish","reservation":id,
            "status":if b.tests_passed{"passed"}else{"failed"},"commit":b.sha,
            "response":b.agent.as_ref().map(|a|&a.response_digest),"report":b.report_digest})),
        Action::Reviewed(r) => Some(json!({"kind":"finish","reservation":id,
            "status":match r.verdict{Decision::Approve=>"approved",Decision::Reject=>"rejected",Decision::Blocked=>"blocked"},
            "commit":r.sha,"response":r.agent.as_ref().map(|a|&a.response_digest),"report":r.report_digest})),
        Action::Interrupted { .. }
            if matches!(run.stage.active(), Some(Job::Execute | Job::Review)) =>
        {
            Some(
                json!({"kind":"finish","reservation":id,"status":"interrupted","commit":null,"response":null,"report":null}),
            )
        }
        Action::Released(r) => Some(
            json!({"kind":"published","task":run.id,"spec":run.spec.digest,
            "commit":r.sha,"archive":r.archive_digest}),
        ),
        _ => None,
    }
}

impl Store {
    // Dispatcher entries and task transitions are committed or rolled back together.
    pub(crate) fn record_fleet(
        &self,
        db: &Connection,
        run: &Run,
        action: &Action,
        now: i64,
    ) -> Result<()> {
        if matches!(
            action,
            Action::Human(_) | Action::Reported | Action::Reverted(_) | Action::Restored(_)
        ) {
            return Ok(());
        }
        let Some(mut state) = Journal::load(db, self)? else {
            return Ok(());
        };
        let item = if let Action::Start(job) = action {
            state.engine.start(run, *job, now)?
        } else {
            finish(run, action)
        };
        if let Some(body) = item {
            state.system(self, db, &run.project.id, &body, now)?;
        }
        Ok(())
    }

    pub(crate) fn route_ready(&self, run: &Run, job: Job) -> Result<()> {
        let mut db = self.conn()?;
        let tx = db.transaction()?;
        if let Some(state) = Journal::load(&tx, self)? {
            state.engine.start(run, job, now_ms())?;
        }
        Ok(())
    }

    pub(crate) fn check_dispatch(&self, run: &Run) -> Result<()> {
        let mut db = self.conn()?;
        let tx = db.transaction()?;
        if let Some(state) = Journal::load(&tx, self)? {
            let active = run.stage.active().context("dispatch is no longer active")?;
            let t = ticket(run, active, run.version)?;
            state.engine.dispatchable(&run.project.id, &t, now_ms())?;
        }
        Ok(())
    }
}
