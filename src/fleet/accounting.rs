use super::{
    Context, DAY, Deserialize, Engine, Event, Placement, Result, Serialize, Ticket, digest, ensure,
    fresh, index, is_digest, is_sha, json,
};

pub(super) struct Hold {
    pub project: String,
    pub ticket: Ticket,
    pub placement: Placement,
    pub finish: Option<Finish>,
    pub attested: bool,
    pub usage: Option<Usage>,
}
impl Hold {
    pub(super) fn new(project: &str, ticket: Ticket, placement: Placement) -> Self {
        Self {
            project: project.into(),
            ticket,
            placement,
            finish: None,
            attested: false,
            usage: None,
        }
    }
    pub(super) fn charged(&self) -> u64 {
        self.usage
            .as_ref()
            .map_or(0, |u| u.units * self.placement.rate)
    }
    pub(super) fn settled(&self) -> bool {
        self.usage.is_some()
            && self
                .finish
                .as_ref()
                .is_some_and(|f| f.response.is_none() || self.attested)
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Finish {
    pub reservation: String,
    pub status: String,
    pub commit: Option<String>,
    pub report: Option<String>,
    pub response: Option<String>,
}
impl Finish {
    pub(super) fn outcome(&self) -> Result<String> {
        let mut item = json!(self);
        item["kind"] = json!("finish");
        digest(&item)
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Usage {
    pub reservation: String,
    pub source: String,
    pub units: u64,
    pub model_tokens: u64,
    pub pool: Option<String>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Rating {
    pub implementation: String,
    pub review: String,
    pub value: u8,
    pub evidence: String,
    #[serde(skip)]
    pub recipient: String,
    #[serde(skip)]
    pub earned: u64,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Permit {
    pub task: String,
    pub spec: String,
    pub commit: String,
    pub review: String,
    pub expires_ms: i64,
    #[serde(skip)]
    pub generation: u32,
}

impl Engine {
    pub(super) fn balance(&self, project: &str, owner: &str) -> u64 {
        let mut amount = if self.policy.owner == owner {
            self.policy.opening
        } else {
            0
        };
        for (id, score) in &self.scores {
            if score.recipient == owner && self.holds[id].project == project {
                amount = amount.saturating_add(score.earned);
            }
        }
        if self.policy.owner == owner {
            for hold in self.holds.values().filter(|h| h.project == project) {
                amount = amount.saturating_sub(if hold.settled() {
                    hold.charged()
                } else {
                    hold.placement.reserve
                });
            }
        }
        amount
    }
    pub(super) fn finish(&mut self, e: &Event) -> Result<()> {
        let end: Finish = e.fields()?;
        let hold = self
            .holds
            .get_mut(&end.reservation)
            .context("unknown reservation")?;
        let ok = match end.status.as_str() {
            "interrupted" => true,
            "approved" => hold.ticket.role == "reviewer" && end.response.is_some(),
            "rejected" | "blocked" => hold.ticket.role == "reviewer",
            "passed" => hold.ticket.role == "implementer" && end.response.is_some(),
            "failed" => hold.ticket.role == "implementer",
            _ => false,
        };
        ensure!(
            ok && hold.project == e.project
                && hold.finish.is_none()
                && end.response.as_deref().is_none_or(is_digest)
                && end.report.as_deref().is_none_or(is_digest)
                && end.commit.as_deref().is_none_or(is_sha)
                && (end.response.is_none() || end.report.is_some() && end.commit.is_some()),
            "wrong outcome or reservation"
        );
        hold.finish = Some(end);
        Ok(())
    }
    pub(super) fn attest(&mut self, e: &Event) -> Result<()> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Attestation {
            reservation: String,
            outcome: String,
        }
        let ack: Attestation = e.fields()?;
        let hold = self
            .holds
            .get_mut(&ack.reservation)
            .context("unrecognized attestation")?;
        let end = hold.finish.as_ref().context("missing outcome")?;
        ensure!(
            hold.project == e.project
                && !hold.attested
                && e.actor == hold.placement.actor
                && self.grants[&index(&e.project, &e.actor)].generation
                    == hold.placement.generation
                && end.response.is_some()
                && ack.outcome == end.outcome()?,
            "attestation does not cover this outcome"
        );
        hold.attested = true;
        Ok(())
    }
    pub(super) fn usage(&mut self, e: &Event) -> Result<()> {
        let usage: Usage = e.fields()?;
        let hold = self
            .holds
            .get_mut(&usage.reservation)
            .context("no metered booking")?;
        let charge = usage
            .units
            .checked_mul(hold.placement.rate)
            .context("usage overflow")?;
        ensure!(
            hold.project == e.project
                && hold.finish.is_some()
                && hold.usage.is_none()
                && usage.pool == hold.placement.pool
                && charge <= hold.placement.reserve
                && usage.model_tokens <= 1_000_000_000
                && is_digest(&usage.source)
                && !self.bills.contains(&usage.source),
            "invalid or duplicated charge"
        );
        self.bills.insert(usage.source.clone());
        hold.usage = Some(usage);
        Ok(())
    }
    pub(super) fn score(&self, project: &str, actor: &str) -> Option<u8> {
        let (sum, count) = self
            .scores
            .iter()
            .filter(|(id, _)| {
                let h = &self.holds[*id];
                h.project == project && h.placement.actor == actor
            })
            .fold((0_u64, 0_u64), |(s, n), (_, r)| {
                (s + u64::from(r.value), n + 1)
            });
        sum.checked_div(count).and_then(|n| u8::try_from(n).ok())
    }
    pub(super) fn rate(&mut self, e: &Event) -> Result<()> {
        let mut rating: Rating = e.fields()?;
        let a = self
            .holds
            .get(&rating.implementation)
            .context("unknown implementation")?;
        let b = self.holds.get(&rating.review).context("unknown review")?;
        let build = a.finish.as_ref().context("unconfirmed implementation")?;
        let review = b.finish.as_ref().context("unconfirmed review")?;
        ensure!(
            a.project == e.project
                && b.project == e.project
                && a.ticket.task == b.ticket.task
                && a.ticket.spec == b.ticket.spec
                && a.ticket.round == b.ticket.round
                && a.ticket.role == "implementer"
                && b.ticket.role == "reviewer"
                && a.ticket.version < b.ticket.version
                && b.placement.actor == e.actor
                && self.grants[&index(&e.project, &e.actor)].generation == b.placement.generation
                && a.placement.actor != e.actor
                && a.settled()
                && b.settled()
                && a.attested
                && b.attested
                && build.commit == review.commit
                && build.report == review.report
                && matches!(review.status.as_str(), "approved" | "rejected")
                && review.response.as_ref() == Some(&rating.evidence)
                && (1..=5).contains(&rating.value)
                && !self.scores.contains_key(&rating.implementation),
            "rating is not tied to independent verified work"
        );
        rating
            .recipient
            .clone_from(&self.grants[&index(&e.project, &a.placement.actor)].owner);
        if build.status == "passed"
            && review.status == "approved"
            && rating.value >= self.policy.min_score
        {
            rating.earned = self.policy.award;
        }
        self.scores.insert(rating.implementation.clone(), rating);
        Ok(())
    }

    pub(super) fn publish(&mut self, e: &Event, now: i64) -> Result<()> {
        let mut permit: Permit = e.fields()?;
        let hold = self
            .holds
            .get(&permit.review)
            .context("no review for release")?;
        let result = hold.finish.as_ref().context("unfinished review")?;
        self.check_consent(&e.project, &hold.ticket, now)?;
        ensure!(
            e.actor == self.policy.owner
                && hold.project == e.project
                && hold.settled()
                && hold.ticket.role == "reviewer"
                && hold.ticket.task == permit.task
                && hold.ticket.spec == permit.spec
                && result.status == "approved"
                && result.commit.as_ref() == Some(&permit.commit)
                && self
                    .scores
                    .values()
                    .any(|r| r.review == permit.review && r.value >= self.policy.min_score)
                && fresh(permit.expires_ms, now, DAY)
                && !self.issues.contains_key(&permit.task)
                && self
                    .permits
                    .get(&permit.task)
                    .is_none_or(|p| p.expires_ms <= now),
            "release requires signed consent, review, score and settlement"
        );
        permit.generation = self.actor(&e.project, &e.actor, now)?.generation;
        self.permits.insert(permit.task.clone(), permit);
        Ok(())
    }
    pub(super) fn can_publish(
        &self,
        project: &str,
        task: &str,
        spec: &str,
        commit: &str,
        now: i64,
    ) -> Result<()> {
        let permit = self
            .permits
            .get(task)
            .context("missing signed release permit")?;
        let hold = &self.holds[&permit.review];
        self.check_consent(project, &hold.ticket, now)?;
        ensure!(
            permit.generation == self.actor(project, &self.policy.owner, now)?.generation
                && permit.expires_ms > now
                && hold.project == project
                && permit.spec == spec
                && permit.commit == commit
                && !self.issues.contains_key(task),
            "invalid or stale release permit"
        );
        Ok(())
    }

    pub(super) fn published(&mut self, e: &Event, now: i64) -> Result<()> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Issue {
            task: String,
            spec: String,
            commit: String,
            archive: String,
        }
        let issue: Issue = e.fields()?;
        self.can_publish(&e.project, &issue.task, &issue.spec, &issue.commit, now)?;
        ensure!(is_digest(&issue.archive), "unbound archive");
        self.issues.insert(issue.task, issue.archive);
        Ok(())
    }
}
