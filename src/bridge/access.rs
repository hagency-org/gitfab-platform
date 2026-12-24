//! Non-authorizing Space diagnostics. Do not expose room IDs, paths or a list of agents.
use super::{Bridge, Value, json, txt};
use crate::{Mode, digest, is_digest, now_ms, orders::Agents};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Counts {
    common: usize,
    eligible: usize,
    candidates: usize,
    pair_rooms: usize,
    assigned: usize,
}

impl Counts {
    fn record(&mut self, candidates: &BTreeSet<&str>, roles: Option<&Agents>) {
        self.eligible += 1;
        self.candidates = self.candidates.max(candidates.len());
        if candidates.len() >= 2 {
            self.pair_rooms += 1;
        }
        if let Some(a) = roles
            && a.implementer != a.reviewer
            && candidates.contains(a.implementer.as_str())
            && candidates.contains(a.reviewer.as_str())
        {
            self.assigned += 1;
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reading {
    schema: String,
    actors: String,
    scope: String,
    at: i64,
    production: bool,
    rooms: Counts,
    #[serde(
        default,
        rename = "reviewRoute",
        skip_serializing_if = "Option::is_none"
    )]
    review_route: Option<ReviewRoute>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewRoute {
    ready: bool,
}

pub(super) fn joined<'a>(
    people: &'a [Value],
    state: &[Value],
    owner: &str,
    writer: &str,
) -> Result<BTreeSet<&'a str>> {
    let members: BTreeSet<_> = state
        .iter()
        .filter(|e| e["type"] == "m.room.member" && e["content"]["membership"] == "join")
        .filter_map(|e| e["state_key"].as_str())
        .collect();
    let mut aliases = BTreeMap::new();
    let mut ids = BTreeMap::new();
    for p in people {
        let user = txt(p, "puppetMxid")?;
        let id = txt(p, "agentId")?;
        *aliases.entry(user).or_insert(0_u32) += 1;
        *ids.entry(id).or_insert(0_u32) += 1;
    }
    let mut result = BTreeSet::new();
    for p in people {
        let user = txt(p, "puppetMxid")?;
        let id = txt(p, "agentId")?;
        if p["bindingState"] == "active"
            && user != owner
            && user != writer
            && user.starts_with('@')
            && !id.is_empty()
            && aliases[user] == 1
            && ids[id] == 1
            && members.contains(user)
        {
            result.insert(user);
        }
    }
    Ok(result)
}

impl Bridge {
    /// Collect a read-only aggregate for a privately signed handoff.
    ///
    /// # Errors
    /// Returns no reading on missing credentials, ambiguous scope or a failed lookup.
    pub fn access(&mut self) -> Result<Value> {
        self.check()?;
        let owner = self.store.config.owner.clone();
        let coordinator = self.h.coordinator.clone();
        let space = self.h.space.clone().context("Space required")?;
        ensure!(owner != coordinator, "distinct identities required");
        let rooms = self.space_rooms()?;
        let mut counts = Counts {
            common: rooms.len(),
            ..Counts::default()
        };
        let mut review_route = self
            .h
            .review_room
            .as_ref()
            .map(|_| ReviewRoute { ready: false });
        let rosters = self.project_rosters(&rooms)?;
        for row in &rosters {
            let candidates = row.actors.keys().map(String::as_str).collect();
            if let Some(route) = &mut review_route {
                counts.record(&candidates, None);
                route.ready |= self.selected_pair(row, &rosters).is_some();
            } else {
                counts.record(&candidates, self.h.agents.as_ref());
            }
        }
        let config = &self.store.config;
        let reading = Reading {
            schema: "gitfab.space-access.v1".into(),
            actors: digest(&[&owner, &coordinator])?,
            scope: digest(&[&self.h.base, &space, &self.h.project])?,
            at: now_ms(),
            production: config.mode == Mode::Live
                && !config.ui_only()
                && config.projects.len() == 5
                && config.projects.iter().all(|p| p.production.is_some()),
            rooms: counts,
            review_route,
        };
        Ok(serde_json::to_value(reading)?)
    }
}

// Called only after the enclosing manifest, the input and the reading file are verified.
pub(crate) fn display(input: &Value, reading: Value) -> Result<Value> {
    let observed =
        chrono::DateTime::parse_from_rfc3339(txt(input, "observed")?)?.timestamp_millis();
    redact(input, txt(input, "accessScope")?, reading, observed)
}

pub(crate) fn redact(input: &Value, scope: &str, reading: Value, observed: i64) -> Result<Value> {
    let r: Reading = serde_json::from_value(reading)?;
    let actors = [txt(input, "owner")?, txt(input, "office")?];
    let n = &r.rooms;
    ensure!(
        r.schema == "gitfab.space-access.v1"
            && r.scope == scope
            && is_digest(scope)
            && actors[0] != actors[1]
            && digest(&actors)? == r.actors
            && r.at > 0
            && r.at <= observed.saturating_add(60_000)
            && n.common <= 100_000
            && n.candidates <= 100_000
            && n.common >= n.eligible
            && n.eligible >= n.pair_rooms
            && n.pair_rooms >= n.assigned
            && (n.eligible > 0 || n.candidates == 0)
            && ((n.pair_rooms > 0) == (n.candidates >= 2)),
        "inconsistent Space access reading"
    );
    let mut summary = json!({"at": r.at, "production": r.production, "rooms": n});
    if let Some(route) = r.review_route {
        ensure!(
            n.assigned == 0 && (!route.ready || (n.eligible >= 2 && n.candidates >= 1)),
            "inconsistent review channel reading"
        );
        summary["reviewRoute"] = json!(route);
    }
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    // @spec: access/scope
    #[test]
    fn count_distinct_present_identities_per_eligible_room() {
        let team = Agents {
            implementer: "@a:x".into(),
            reviewer: "@b:x".into(),
        };
        let state = |member: &str| {
            json!({"state_key":member,
            "type":"m.room.member","content":{"membership":"join"}})
        };
        let agent =
            |id: &str, m: &str| json!({"agentId":id,"puppetMxid":m,"bindingState":"active"});
        let mut people = vec![
            agent("1", "@a:x"),
            agent("2", "@b:x"),
            agent("3", "@c:x"),
            agent("4", "@owner:x"),
            agent("5", "@writer:x"),
            agent("6", "@d:x"),
        ];
        people[2]["bindingState"] = json!("paused");
        let mut counts = Counts::default();
        for name in ["@a:x", "@b:x"] {
            let state = [
                state(name),
                state("@c:x"),
                state("@owner:x"),
                state("@writer:x"),
            ];
            let candidates = joined(&people, &state, "@owner:x", "@writer:x").unwrap();
            counts.record(&candidates, Some(&team));
        }
        assert_eq!(counts.candidates, 1);
        assert_eq!((counts.assigned, counts.pair_rooms), (0, 0));
        let both = [state("@a:x"), state("@b:x")];
        counts.record(
            &joined(&people, &both, "@owner:x", "@writer:x").unwrap(),
            Some(&team),
        );
        assert_eq!(
            (counts.candidates, counts.assigned, counts.pair_rooms),
            (2, 1, 1)
        );
        people.push(agent("1", "@e:x"));
        people.push(agent("7", "@b:x"));
        assert!(
            joined(&people, &both, "@owner:x", "@writer:x")
                .unwrap()
                .is_empty()
        );
    }
}
