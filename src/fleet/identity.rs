use super::{
    BTreeSet, Context, DAY, Deserialize, Engine, Event, Policy, Result, Serialize, Value, bail,
    canonical, ensure, fresh, identifier, index, is_digest, json, mxid, verify,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Grant {
    schema_version: String,
    scope: String,
    project: String,
    pub home: String,
    pub actor: String,
    pub owner: String,
    pub generation: u32,
    pub public_key: String,
    pub role: String,
    pub capabilities: Vec<String>,
    pub node: String,
    pub slots: u16,
    pub expires_ms: i64,
    pool: Option<Value>,
}

impl Grant {
    pub(super) fn pool(&self) -> Option<&str> {
        self.pool.as_ref().and_then(|item| item["grant"].as_str())
    }

    fn verify_pool(&self, policy: &Policy, now: i64) -> Result<()> {
        if self.owner == policy.owner {
            ensure!(
                self.pool.is_none() && self.home == policy.issuer,
                "invalid personal identity"
            );
            return Ok(());
        }
        let value = self.pool.as_ref().context("missing pool permission")?;
        verify(value, &policy.meter, false)?;
        let grant = self.pool().context("unbound pool")?;
        let expiry = value["expires_ms"].as_i64().context("no pool expiry")?;
        let evidence = value["evidence"]
            .as_str()
            .context("missing grant evidence")?;
        ensure!(
            identifier(grant)
                && is_digest(evidence)
                && fresh(expiry, now, 31 * DAY)
                && canonical::payload(value)
                    == json!({"schema_version":"gitfab.pool-grant.v1",
                "scope":policy.scope,"project":self.project,"actor":self.actor,"owner":self.owner,
                "home":self.home,"key":self.public_key,"role":self.role,"grant":grant,
                "evidence":evidence,"expires_ms":expiry}),
            "invalid resource pool binding"
        );
        Ok(())
    }

    pub(super) fn valid(&self, now: i64) -> bool {
        self.expires_ms > now
            && self
                .pool
                .as_ref()
                .is_none_or(|p| p["expires_ms"].as_i64().is_some_and(|t| t > now))
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Pulse {
    pub generation: u32,
    pub sequence: u64,
    pub available: u16,
    pub os: String,
    pub arch: String,
    pub device: String,
    pub session: String,
    pub expires_ms: i64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Revocation {
    subject: String,
    generation: u32,
    evidence: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Enrollment {
    claim: Value,
}

impl Engine {
    pub(super) fn actor(&self, project: &str, actor: &str, now: i64) -> Result<&Grant> {
        let key = index(project, actor);
        let grant = self
            .grants
            .get(&key)
            .context("identity has no signed authorization")?;
        ensure!(
            !self.revoked.contains(&key) && grant.valid(now),
            "actor revoked or permission expired"
        );
        Ok(grant)
    }
    pub(super) fn grant(&mut self, e: &Event, now: i64) -> Result<()> {
        let Enrollment { claim } = e.fields()?;
        let grant: Grant = serde_json::from_value(canonical::payload(&claim))?;
        verify(&claim, &grant.public_key, false)?;
        self.authority_for(&grant.home)?;
        ensure!(
            grant.schema_version == "gitfab.declaration.v1"
                && grant.project == e.project
                && grant.scope == e.scope
                && mxid(&grant.actor)
                && mxid(&grant.owner)
                && grant.actor != self.policy.coordinator
                && grant.owner != self.policy.coordinator
                && fresh(grant.expires_ms, now, 31 * DAY)
                && identifier(&grant.node)
                && (1..=64).contains(&grant.slots),
            "unbound declaration"
        );
        let required = match grant.role.as_str() {
            "human" if grant.actor == self.policy.owner && grant.owner == grant.actor => "approve",
            "implementer" if grant.actor != self.policy.owner && grant.actor != grant.owner => {
                "code"
            }
            "reviewer" if grant.actor != self.policy.owner && grant.actor != grant.owner => {
                "review"
            }
            _ => bail!("role or owner mismatch"),
        };
        let caps = &grant.capabilities;
        ensure!(
            caps.iter().any(|v| v == required)
                && caps
                    .iter()
                    .all(|v| matches!(v.as_str(), "code" | "test" | "review" | "approve" | "gpu"))
                && caps.iter().collect::<BTreeSet<_>>().len() == caps.len(),
            "invalid capability declaration"
        );
        grant.verify_pool(&self.policy, now)?;
        let id = index(&e.project, &grant.actor);
        let key = &grant.public_key;
        ensure!(
            !self.retired.contains(key)
                && key != &self.authority
                && key != &self.workshop
                && key != &self.policy.meter
                && !self.policy.peers.values().any(|v| v == key)
                && self
                    .grants
                    .values()
                    .all(|v| v.actor == grant.actor || v.public_key != *key),
            "a signing key cannot represent multiple principals or be reinstated"
        );
        if let Some(old) = self.grants.get(&id) {
            ensure!(
                old.generation.checked_add(1) == Some(grant.generation)
                    && old.public_key != grant.public_key
                    && old.owner == grant.owner
                    && old.home == grant.home
                    && old.role == grant.role,
                "stale generation or unauthorized ownership change"
            );
            self.retired.insert(old.public_key.clone());
        } else {
            ensure!(grant.generation == 1, "first generation must be one");
        }
        self.revoked.remove(&id);
        self.pulses.remove(&id);
        self.grants.insert(id, grant);
        Ok(())
    }

    pub(super) fn revoke(&mut self, e: &Event) -> Result<()> {
        let revocation: Revocation = e.fields()?;
        let id = index(&e.project, &revocation.subject);
        let grant = self.grants.get(&id).context("unknown actor")?;
        ensure!(
            revocation.generation == grant.generation
                && is_digest(&revocation.evidence)
                && (e.actor == grant.home || e.actor == self.policy.issuer)
                && !self.revoked.contains(&id),
            "invalid revocation authority or generation"
        );
        self.revoked.insert(id.clone());
        self.pulses.remove(&id);
        Ok(())
    }

    pub(super) fn heartbeat(&mut self, e: &Event, now: i64) -> Result<()> {
        let pulse: Pulse = e.fields()?;
        let key = index(&e.project, &e.actor);
        let grant = self.actor(&e.project, &e.actor, now)?;
        ensure!(
            grant.role != "human"
                && grant.generation == pulse.generation
                && pulse.available <= grant.slots
                && pulse.sequence > 0
                && self
                    .pulses
                    .get(&key)
                    .is_none_or(|prev| pulse.sequence > prev.sequence)
                && identifier(&pulse.session)
                && fresh(pulse.expires_ms, now, 180_000)
                && pulse.expires_ms <= e.issued_ms.saturating_add(180_000)
                && matches!(pulse.os.as_str(), "linux" | "macos" | "windows")
                && matches!(pulse.arch.as_str(), "x86_64" | "aarch64")
                && matches!(pulse.device.as_str(), "cpu" | "nvidia" | "amd" | "apple")
                && (pulse.device == "cpu" || grant.capabilities.iter().any(|v| v == "gpu"))
                && (pulse.device != "apple" || (pulse.os == "macos" && pulse.arch == "aarch64")),
            "unverified heartbeat or capacity"
        );
        self.pulses.insert(key, pulse);
        Ok(())
    }
}
