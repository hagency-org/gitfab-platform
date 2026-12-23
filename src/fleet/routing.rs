use super::{
    Agents, Context, DAY, Deserialize, Engine, Event, Hold, Result, Serialize, digest, ensure,
    fresh, index, is_digest, task_id,
};

#[derive(Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields)]
pub(super) struct Ticket {
    pub task: String,
    pub version: u32,
    pub spec: String,
    pub approval: String,
    pub team: Agents,
    pub role: String,
    pub round: u8,
}
impl Ticket {
    pub(super) fn id(&self) -> String {
        format!("{}-{}", self.task, self.version)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Consent {
    task: String,
    spec: String,
    approval: String,
    team: Agents,
    budget: u64,
    expires_ms: i64,
    #[serde(skip)]
    pub(super) generations: [u32; 3],
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Placement {
    pub actor: String,
    pub generation: u32,
    pub node: String,
    pub sequence: u64,
    pub session: String,
    pub device: String,
    pub platform: String,
    pub score: Option<u8>,
    pub rate: u64,
    pub reserve: u64,
    pub pool: Option<String>,
}

impl Engine {
    pub(super) fn generations(&self, project: &str, team: &Agents, now: i64) -> Result<[u32; 3]> {
        team.validate(&self.policy.owner, &self.policy.coordinator)?;
        let human = self.actor(project, &self.policy.owner, now)?;
        let implementer = self.actor(project, &team.implementer, now)?;
        let reviewer = self.actor(project, &team.reviewer, now)?;
        ensure!(
            human.role == "human"
                && implementer.role == "implementer"
                && reviewer.role == "reviewer"
                && implementer.capabilities.iter().any(|v| v == "test"),
            "missing approved role or capability"
        );
        Ok([
            human.generation,
            implementer.generation,
            reviewer.generation,
        ])
    }
    pub(super) fn consent(&mut self, e: &Event, now: i64) -> Result<()> {
        let mut item: Consent = e.fields()?;
        item.generations = self.generations(&e.project, &item.team, now)?;
        let key = index(&e.project, &item.task);
        ensure!(
            e.actor == self.policy.owner
                && task_id(&item.task)
                && is_digest(&item.spec)
                && item.approval.starts_with('$')
                && item.approval.len() <= 255
                && item.approval.len() > 1
                && !item.approval.contains(char::is_whitespace)
                && (self.policy.reserve..=1_000_000_000).contains(&item.budget)
                && fresh(item.expires_ms, now, 7 * DAY),
            "invalid task consent"
        );
        if let Some(old) = self.consents.get(&key) {
            ensure!(
                old.spec == item.spec
                    && old.approval == item.approval
                    && old.team == item.team
                    && (old.expires_ms <= now || old.generations != item.generations),
                "active or conflicting consent"
            );
        }
        self.consents.insert(key, item);
        Ok(())
    }

    pub(super) fn check_consent(&self, project: &str, t: &Ticket, now: i64) -> Result<u64> {
        let item = self
            .consents
            .get(&index(project, &t.task))
            .context("waiting for a signed task consent")?;
        ensure!(
            t.approval == item.approval
                && t.spec == item.spec
                && t.team == item.team
                && item.expires_ms > now
                && t.round <= 2
                && t.version > 0
                && self.generations(project, &t.team, now)? == item.generations,
            "task approval, spec or team changed"
        );
        Ok(item.budget)
    }

    pub(super) fn plan(&self, project: &str, t: &Ticket, now: i64) -> Result<Placement> {
        let budget = self.check_consent(project, t, now)?;
        let actor = t.team.actor(&t.role)?;
        let grant = self.actor(project, actor, now)?;
        let score = self.score(project, actor);
        ensure!(
            score.is_none_or(|v| v >= self.policy.min_score),
            "rating below project minimum"
        );
        let pulse = self
            .pulses
            .get(&index(project, actor))
            .context("waiting for a heartbeat")?;
        let used = self
            .holds
            .values()
            .filter(|h| {
                h.finish.is_none() && (h.placement.actor == actor || h.placement.node == grant.node)
            })
            .count();
        ensure!(
            pulse.expires_ms > now && used < usize::from(pulse.available),
            "device busy or stale"
        );
        let mut spent = 0_u64;
        let mut last = None;
        for hold in self.holds.values().filter(|h| h.ticket.task == t.task) {
            ensure!(
                hold.project == project && hold.ticket.version < t.version && hold.settled(),
                "previous action is unconfirmed or still running"
            );
            if last.is_none_or(|h: &Hold| h.ticket.version < hold.ticket.version) {
                last = Some(hold);
            }
            spent = spent
                .checked_add(hold.charged())
                .context("task budget overflow")?;
        }
        if let Some(hold) = last {
            let previous = hold.finish.as_ref().context("no previous outcome")?;
            let valid = match previous.status.as_str() {
                "approved" => false,
                "rejected" => t.role == "implementer" && t.round == hold.ticket.round + 1,
                "interrupted" | "blocked" => {
                    t.role == hold.ticket.role && t.round == hold.ticket.round
                }
                _ => {
                    hold.ticket.role == "implementer"
                        && t.role == "reviewer"
                        && t.round == hold.ticket.round
                }
            };
            ensure!(valid, "unexpected role or rework round");
        } else {
            ensure!(
                t.round == 0 && t.role == "implementer",
                "implementation must be first"
            );
        }
        let reserve = self.policy.reserve;
        ensure!(
            self.balance(project, &self.policy.owner) >= reserve
                && budget.saturating_sub(spent) >= reserve,
            "insufficient authorized compute balance"
        );
        Ok(Placement {
            actor: actor.into(),
            generation: grant.generation,
            node: grant.node.clone(),
            sequence: pulse.sequence,
            session: pulse.session.clone(),
            device: pulse.device.clone(),
            platform: format!("{}/{}", pulse.os, pulse.arch),
            score,
            rate: if pulse.device == "cpu" {
                self.policy.rate_cpu
            } else {
                self.policy.rate_gpu
            },
            reserve,
            pool: grant.pool().map(String::from),
        })
    }

    pub(super) fn reserve(&mut self, e: &Event, now: i64) -> Result<()> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Reservation {
            ticket: Ticket,
            placement: Placement,
        }
        let Reservation { ticket, placement } = e.fields()?;
        let expected = self.plan(&e.project, &ticket, now)?;
        ensure!(placement == expected, "route changed");
        let id = ticket.id();
        self.holds
            .insert(id, Hold::new(&e.project, ticket, placement));
        Ok(())
    }

    pub(super) fn dispatchable(&self, project: &str, ticket: &Ticket, now: i64) -> Result<()> {
        self.check_consent(project, ticket, now)?;
        let h = self
            .holds
            .get(&ticket.id())
            .context("missing reservation")?;
        let actor = ticket.team.actor(&ticket.role)?;
        let pulse = self
            .pulses
            .get(&index(project, actor))
            .context("no current heartbeat")?;
        ensure!(
            h.project == project
                && digest(ticket)? == digest(&h.ticket)?
                && h.finish.is_none()
                && h.placement.actor == actor
                && h.placement.device == pulse.device
                && h.placement.session == pulse.session
                && pulse.expires_ms > now
                && pulse.generation == h.placement.generation
                && pulse.available > 0,
            "dispatch scope or host changed"
        );
        Ok(())
    }
}
