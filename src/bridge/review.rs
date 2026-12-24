//! An optional second room is a destination for a single role, never an additional intake.
use super::{Bridge, Value, access, space};
use crate::{domain::Run, orders::Agents};
use anyhow::{Context, Result, ensure};
use serde_json::json;
use std::collections::BTreeMap;

/// An eligible project room observed during one operation. Never cache it
/// across a sync or use a union of rooms to make an authorization decision.
pub(super) struct Roster {
    pub id: String,
    pub name: String,
    pub actors: BTreeMap<String, Value>,
}
impl Roster {
    pub(super) fn pair(&self, destination: &Self, team: &Agents) -> Option<Value> {
        let a = self.actors.get(&team.implementer)?;
        let b = destination.actors.get(&team.reviewer)?;
        (a["agentId"] != b["agentId"]).then(|| json!({"implementer":a,"reviewer":b}))
    }
}

impl Bridge {
    /// For a room just returned by `space_rooms()`. Propagate transport failures
    /// to keep the sync cursor in place, skip ineligible rooms.
    fn room_roster(&mut self, room: &str) -> Result<Option<Roster>> {
        let Some(state) = self.room_state(room)? else {
            return Ok(None);
        };
        if !space::eligible(&state, &self.store.config.owner, &self.h.coordinator) {
            return Ok(None);
        }
        let people = self.scoped(room)?.members(true)?;
        let list = people["available"].as_array().context("missing members")?;
        let candidates =
            access::joined(list, &state, &self.store.config.owner, &self.h.coordinator)?;
        let actors = list
            .iter()
            .filter_map(|p| {
                let id = p["puppetMxid"].as_str()?;
                candidates.contains(id).then(|| (id.to_owned(), p.clone()))
            })
            .collect();
        let name = state
            .iter()
            .find(|e| e["type"] == "m.room.name" && e["state_key"] == "")
            .and_then(|e| e["content"]["name"].as_str())
            .unwrap_or_default()
            .chars()
            .filter(|c| !c.is_control())
            .take(120)
            .collect();
        Ok(Some(Roster {
            id: room.to_owned(),
            name,
            actors,
        }))
    }

    pub(super) fn project_rosters(&mut self, rooms: &[String]) -> Result<Vec<Roster>> {
        rooms
            .iter()
            .filter_map(|id| self.room_roster(id).transpose())
            .collect()
    }

    pub(super) fn selected_pair(&self, origin: &Roster, rooms: &[Roster]) -> Option<Value> {
        let destination = if let Some(review) = self.h.review_room.as_ref() {
            rooms
                .iter()
                .find(|r| r.id != origin.id && r.id == *review)?
        } else {
            origin
        };
        origin.pair(destination, self.h.agents.as_ref()?)
    }

    pub(super) fn split_team(&mut self, source: &str) -> Result<Option<Value>> {
        let review = self.h.review_room.clone().context("no review channel")?;
        let rooms = self.space_rooms()?;
        if source == review || !rooms.iter().any(|id| id == source) || !rooms.contains(&review) {
            return Ok(None);
        }
        let (Some(a), Some(b)) = (self.room_roster(source)?, self.room_roster(&review)?) else {
            return Ok(None);
        };
        Ok(a.pair(&b, self.h.agents.as_ref().context("no assigned team")?))
    }

    pub(super) fn verify_team(&mut self, origin: &mut Self) -> Result<()> {
        if self.h.review_room.is_some() {
            self.split_team(&origin.h.room)?
                .context("交付或审查频道权限已变更，停止派工")?;
        } else {
            origin.roster()?;
        }
        Ok(())
    }

    pub(super) fn review_binding(&mut self, run: &Run) -> Result<()> {
        run.check_order(self.h.agents.as_ref(), self.h.review_room.as_deref())?;
        let Some(room) = self.h.review_room.clone() else {
            return Ok(());
        };
        self.split_team(&run.input.room)?
            .context("不能回读独立审查频道")?;
        let review = run.review.as_ref().context("missing review")?;
        let call = review.agent.as_ref().context("missing reviewer")?;
        let receipt = call.room.as_ref().context("missing review receipt")?;
        receipt.validate(run, "reviewer")?;
        let version: u32 = self
            .store
            .conn()?
            .query_row(
                "SELECT version FROM assignments WHERE run=?1 AND id=run||'-'||version||'-reviewer'
             AND request_event=?2 AND reply_event=?3 AND prompt_digest=?4 AND response_digest=?5",
                rusqlite::params![
                    run.id,
                    receipt.request_event,
                    receipt.reply_event,
                    call.prompt_digest,
                    call.response_digest
                ],
                |row| row.get(0),
            )
            .context("找不到对应的审查派工记录")?;
        let attempt = self.store.view_at(&run.id, version)?;
        let reader = self.scoped(&room)?;
        let (sent, request) = reader.observed(&receipt.request_event, &self.h.coordinator)?;
        let (received, response) = reader.observed(&receipt.reply_event, &receipt.mxid)?;
        ensure!(
            crate::digest(&request)? == call.prompt_digest
                && crate::digest(&response)? == call.response_digest
                && received["origin_server_ts"].as_i64() >= sent["origin_server_ts"].as_i64(),
            "审查派工或结论已被编辑、撤回或替换"
        );
        super::agents::verify_review_answer(run, &attempt, &request, &response)
    }
}
