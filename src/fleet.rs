//! Signed, project-scoped eligibility, human authorization and compute accounting.
//! The workshop key admits external evidence but cannot substitute for an actor or meter.

mod accounting;
mod commands;
mod identity;
mod journal;
mod report;
mod workflow;
pub use commands::Command;

mod routing;
#[cfg(test)]
mod tests;
mod wire;

use crate::{digest, is_digest, is_sha, orders::Agents};
use accounting::{Hold, Rating};
use anyhow::{Context, Result, bail, ensure};
use gitfab_events::{canonical, sign::Keyring};
use identity::{Grant, Pulse};
use routing::{Consent, Placement, Ticket};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

const EVENT: &str = "gitfab.fleet-event.v1";
const DAY: i64 = 86_400_000;
type Index = (String, String);

fn index(project: &str, key: &str) -> Index {
    (project.to_owned(), key.to_owned())
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    schema_version: String,
    issuer: String,
    scope: String,
    owner: String,
    coordinator: String,
    projects: Vec<String>,
    peers: BTreeMap<String, String>,
    meter: String,
    opening: u64,
    rate_cpu: u64,
    rate_gpu: u64,
    reserve: u64,
    award: u64,
    min_score: u8,
}

fn identifier(v: &str) -> bool {
    (1..=128).contains(&v.len())
        && v.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}
fn task_id(v: &str) -> bool {
    v.strip_prefix("gf-").is_some_and(|s| {
        s.len() == 20
            && s.bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    })
}
fn mxid(v: &str) -> bool {
    v.len() <= 255
        && v.strip_prefix('@')
            .and_then(|s| s.split_once(':'))
            .is_some_and(|(a, b)| {
                !a.is_empty()
                    && !b.is_empty()
                    && a.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"._=/+-".contains(&c))
                    && b.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"-.[]:".contains(&c))
            })
}
fn fresh(expiry: i64, now: i64, limit: i64) -> bool {
    expiry > now && expiry <= now.saturating_add(limit)
}
fn check_key(key: &str) -> Result<()> {
    let mut ring = Keyring::default();
    ring.insert("signer", key)?;
    Ok(())
}
fn verify(value: &Value, key: &str, internal: bool) -> Result<()> {
    let (who, path) = if internal {
        ("workshop", "keys/workshop.pub")
    } else {
        ("signer", "keys/signer.pub")
    };
    let sig = &value["signature"];
    ensure!(
        sig["algorithm"] == "ed25519"
            && sig["public_key_ref"] == path
            && sig["key_id"] == who
            && sig.as_object().is_some_and(|s| s.len() == 5),
        "wrong signature identity"
    );
    let mut ring = Keyring::default();
    ring.insert(who, key)?;
    ring.verify(value)?;
    Ok(())
}

impl Policy {
    fn validate(&self, root: &str, workshop: &str) -> Result<()> {
        ensure!(
            self.schema_version == "gitfab.fleet-policy.v1"
                && is_digest(&self.scope)
                && !self.projects.is_empty()
                && self.projects.iter().collect::<BTreeSet<_>>().len() == self.projects.len()
                && self.projects.iter().all(|s| identifier(s))
                && mxid(&self.owner)
                && mxid(&self.coordinator)
                && self.coordinator != self.owner
                && self.peers.len() <= 32
                && !self.peers.contains_key(&self.issuer),
            "invalid workshop policy"
        );
        for origin in self.peers.keys().chain([&self.issuer]) {
            crate::validate_url(origin)?;
            ensure!(
                origin.starts_with("https://") && !origin.ends_with('/'),
                "invalid issuer"
            );
        }
        let mut distinct = BTreeSet::new();
        for key in self
            .peers
            .values()
            .map(String::as_str)
            .chain([root, workshop, &self.meter])
        {
            check_key(key)?;
            ensure!(
                distinct.insert(key),
                "issuer, workshop and meter keys must differ"
            );
        }
        ensure!(
            self.opening <= 1_000_000_000
                && self.reserve > 0
                && self.reserve <= 1_000_000
                && (1..=self.reserve).contains(&self.rate_cpu)
                && (1..=self.reserve).contains(&self.rate_gpu)
                && self.award <= self.reserve
                && (1..=5).contains(&self.min_score),
            "invalid compute terms"
        );
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Event {
    schema_version: String,
    scope: String,
    project: String,
    nonce: String,
    actor: String,
    issued_ms: i64,
    body: Value,
}
impl Event {
    fn kind(&self) -> Result<&str> {
        self.body["kind"].as_str().context("missing event kind")
    }
    fn fields<T: DeserializeOwned>(&self) -> Result<T> {
        let mut value = self.body.clone();
        value.as_object_mut().context("bad body")?.remove("kind");
        Ok(serde_json::from_value(value)?)
    }
}

struct Engine {
    policy: Policy,
    authority: String,
    workshop: String,
    ids: BTreeMap<Index, String>,
    grants: BTreeMap<Index, Grant>,
    retired: BTreeSet<String>,
    revoked: BTreeSet<Index>,
    pulses: BTreeMap<Index, Pulse>,
    consents: BTreeMap<Index, Consent>,
    holds: BTreeMap<String, Hold>,
    scores: BTreeMap<String, Rating>,
    bills: BTreeSet<String>,
    permits: BTreeMap<String, accounting::Permit>,
    issues: BTreeMap<String, String>,
}

impl Engine {
    fn new(policy: Policy, authority: String, workshop: String) -> Result<Self> {
        policy.validate(&authority, &workshop)?;
        Ok(Self {
            policy,
            authority,
            workshop,
            ids: BTreeMap::new(),
            grants: BTreeMap::new(),
            retired: BTreeSet::new(),
            revoked: BTreeSet::new(),
            pulses: BTreeMap::new(),
            consents: BTreeMap::new(),
            holds: BTreeMap::new(),
            scores: BTreeMap::new(),
            bills: BTreeSet::new(),
            permits: BTreeMap::new(),
            issues: BTreeMap::new(),
        })
    }

    fn authority_for(&self, issuer: &str) -> Result<&str> {
        if issuer == self.policy.issuer {
            return Ok(&self.authority);
        }
        self.policy
            .peers
            .get(issuer)
            .map(String::as_str)
            .context("untrusted authority")
    }

    fn authenticate(&self, e: &Event, raw: &Value, now: i64, internal: bool) -> Result<()> {
        let key = match e.kind()? {
            "grant" => {
                ensure!(
                    e.actor == self.policy.issuer,
                    "only the local authority admits actors"
                );
                &self.authority
            }
            "revoke" => self.authority_for(&e.actor)?,
            "usage" => {
                ensure!(e.actor == "meter", "wrong usage issuer");
                &self.policy.meter
            }
            "reserve" | "finish" | "published" => {
                ensure!(
                    internal && e.actor == "workshop",
                    "dispatcher operation is internal"
                );
                &self.workshop
            }
            "heartbeat" | "consent" | "attest" | "score" | "publish" => {
                &self.actor(&e.project, &e.actor, now)?.public_key
            }
            _ => bail!("unsupported fleet action"),
        };
        verify(raw, key, internal)
    }

    // Each branch validates fully before appending. Retries of the same signed message are harmless.
    fn apply(&mut self, raw: &Value, now: i64, internal: bool) -> Result<bool> {
        let e: Event = serde_json::from_value(canonical::payload(raw))?;
        ensure!(
            canonical::canonical(raw)?.len() <= 32_000,
            "signed event too large"
        );
        ensure!(
            e.schema_version == EVENT
                && self.policy.scope == e.scope
                && self.policy.projects.contains(&e.project)
                && identifier(&e.nonce)
                && (e.actor == "workshop") == internal,
            "unrecognized scope or origin"
        );
        let nonce = index(&e.actor, &e.nonce);
        let hash = digest(raw)?;
        if let Some(old) = self.ids.get(&nonce) {
            ensure!(old == &hash, "conflicting event replay");
            return Ok(false);
        }
        ensure!(
            now > 0
                && e.issued_ms > 0
                && e.issued_ms <= now.saturating_add(5_000)
                && now.saturating_sub(e.issued_ms) <= DAY,
            "event lifetime exceeded"
        );
        self.authenticate(&e, raw, now, internal)?;
        match e.kind()? {
            "grant" => self.grant(&e, now)?,
            "revoke" => self.revoke(&e)?,
            "heartbeat" => self.heartbeat(&e, now)?,
            "consent" => self.consent(&e, now)?,
            "reserve" => self.reserve(&e, now)?,
            "finish" => self.finish(&e)?,
            "attest" => self.attest(&e)?,
            "usage" => self.usage(&e)?,
            "score" => self.rate(&e)?,
            "publish" => self.publish(&e, now)?,
            "published" => self.published(&e, now)?,
            _ => bail!("unknown action"),
        }
        self.ids.insert(nonce, hash);
        Ok(true)
    }
}
