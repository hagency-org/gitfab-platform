//! A workspace owns a single Matrix cursor and one queue. A room is only a
//! verified source/return address. Only an optional review destination is pinned.
use super::{Bridge, Method, Value, encode, json, receive, txt};
use anyhow::{Context, Result, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    thread,
    time::Duration,
};

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Cursor {
    since: Option<String>,
    rooms: BTreeSet<String>,
}

fn linked(projects: &Value, project: &str, space: &str) -> Result<()> {
    let mut matches = projects["projects"]
        .as_array()
        .context("missing Space catalog")?
        .iter()
        .filter(|p| p["id"] == project || p["spaceId"] == space);
    let p = matches.next().context("当前账号无权访问此 Space")?;
    ensure!(
        matches.next().is_none()
            && p["id"] == project
            && p["spaceId"] == space
            && p["active"] == true
            && p["archived"] != true,
        "Space 与项目不匹配，或已停用"
    );
    Ok(())
}
fn joined(rooms: &Value, project: &str, space: &str) -> Result<BTreeSet<String>> {
    let mut result = BTreeSet::new();
    for r in rooms["rooms"].as_array().context("missing project rooms")? {
        let id = txt(r, "roomId")?;
        ensure!(
            r["projectId"] == project
                && id.starts_with('!')
                && id != space
                && id.len() <= 255
                && !id.chars().any(char::is_whitespace),
            "invalid project room"
        );
        if r["active"] == true && r["membership"] == "join" {
            result.insert(id.to_owned());
        }
    }
    Ok(result)
}
pub(super) fn eligible(state: &[Value], owner: &str, coordinator: &str) -> bool {
    [owner, coordinator].iter().all(|id| {
        state.iter().any(|e| {
            e["type"] == "m.room.member"
                && e["state_key"] == *id
                && e["content"]["membership"] == "join"
        })
    }) && state
        .iter()
        .any(|e| e["type"] == "m.room.join_rules" && e["content"]["join_rule"] == "invite")
        && !state.iter().any(|e| {
            e["type"] == "m.room.encryption"
                || (e["type"] == "m.room.history_visibility"
                    && e["content"]["history_visibility"] == "world_readable")
        })
}
impl Bridge {
    /// Require an independently visible registration for both authorized identities.
    pub(super) fn space_rooms(&mut self) -> Result<Vec<String>> {
        let space = self.h.space.clone().context("space profile required")?;
        let mut sets = vec![];
        for read in [false, true] {
            let index = self.native(read, "/projects", None)?;
            linked(&index, &self.h.project, &space)?;
            let rooms = self.board(read, "/rooms", None)?;
            sets.push(joined(&rooms, &self.h.project, &space)?);
        }
        Ok(sets[0].intersection(&sets[1]).cloned().collect())
    }

    // Only for a source from space_rooms(). Scope a copy to one operation; do not
    // modify the shared config, open another database or change its binding.
    pub(super) fn scoped(&self, room: &str) -> Result<Self> {
        let mut child = self.store.clone();
        let h = Arc::make_mut(&mut child.config)
            .hagency
            .as_mut()
            .context("missing project")?;
        ensure!(
            h.space.take().is_some() && h.room.is_empty(),
            "expected a Space"
        );
        room.clone_into(&mut h.room);
        let h = h.clone();
        Ok(Self {
            h,
            store: child,
            http: self.http.clone(),
            writer: self.writer.clone(),
            reader: self.reader.clone(),
        })
    }
    pub(super) fn room_state(&mut self, room: &str) -> Result<Option<Vec<Value>>> {
        let id = encode(room);
        let status = self.board(false, &format!("/rooms/{id}/service-state"), None)?;
        ensure!(
            status["roomId"] == room && status["projectId"] == self.h.project,
            "room changed project"
        );
        if status["servicePaused"] != false {
            return Ok(None);
        }
        let state = self.mx(Method::GET, &format!("/rooms/{id}/state"), None)?;
        let Value::Array(events) = state else {
            anyhow::bail!("missing room state")
        };
        Ok(Some(events))
    }
    fn origin_ready(&mut self, room: &str) -> Result<bool> {
        Ok(self
            .room_state(room)?
            .is_some_and(|state| eligible(&state, &self.store.config.owner, &self.h.coordinator)))
    }
    // Membership can change while an Agent works. Revalidate before dispatch,
    // publication and independent evidence reads, never default to another room.
    pub(super) fn authorized_origin(&mut self, room: &str) -> Result<Self> {
        ensure!(
            self.h.review_room.as_deref() != Some(room)
                && self.space_rooms()?.iter().any(|id| id == room)
                && self.origin_ready(room)?,
            "来源聊天室已离开该 Space、暂停或权限变化"
        );
        self.scoped(room)
    }

    pub(super) fn space_roster(&mut self, all: bool) -> Result<Value> {
        let rooms = self.space_rooms()?;
        let mut people = BTreeMap::new();
        let mut team = None;
        let mut ready = 0;
        let mut folder = None;
        let rosters = self.project_rosters(&rooms)?;
        let mut channels = Vec::new();
        for row in &rosters {
            if folder.is_none() {
                let data = self.native(
                    true,
                    &format!("/room-project-folder?roomId={}", encode(&row.id)),
                    None,
                )?;
                if data["projectFolder"]["projectId"] == self.h.project {
                    folder = data["projectFolder"]["folder"].as_str().map(str::to_owned);
                }
            }
            if all {
                people.extend(row.actors.iter());
                channels.push(json!({"id":row.id, "name":row.name, "agents":row.actors.keys().collect::<Vec<_>>()}));
            } else if let Some(active) = self.selected_pair(row, &rosters) {
                ready += 1;
                team = Some(active);
            }
        }
        let mut result = if all {
            json!({"available":people.into_values().collect::<Vec<_>>(),"channels":channels})
        } else {
            team.context(
                "此 Space 内暂无可供指定实现和审查 Agent 接单的私密频道，请核对成员及服务状态",
            )?
        };
        result["space"] = json!(self.h.space);
        result["project"] = json!(self.h.project);
        result["projectFolder"] = json!(folder);
        result["rooms"] = json!(rooms.len());
        result["readyRooms"] = json!(ready);
        Ok(result)
    }

    fn notify_invalid(&self, event_id: &str, reason: &crate::domain::InvalidText) -> Result<()> {
        use crate::domain::{InvalidText, PRODUCTION_SPEC_BYTES};
        // No free-form input, excerpts, links, role mentions or approval actions.
        let help = match reason {
            InvalidText::Limit(PRODUCTION_SPEC_BYTES) => format!(
                "合成后的 Spec 超过 {PRODUCTION_SPEC_BYTES} 个 UTF-8 字节。请精简需求，必要时请项目维护者缩短提案。"
            ),
            InvalidText::Limit(max) => format!(
                "需求正文最多 {max} 个 UTF-8 字节，约可输入 {} 个常用汉字。请精简内容。",
                max / 3
            ),
            InvalidText::Empty => "请在项目编号后填写有效的需求正文。".to_string(),
            InvalidText::Credential => {
                "检测到疑似凭据。请移除敏感信息，若已泄露请及时撤销。".to_string()
            }
        };
        let room = &self.h.room;
        let key = crate::digest(&("invalid-intake-v1", room, event_id))?;
        let path = format!(
            "/rooms/{}/send/m.room.message/gitfab-invalid-{}",
            encode(room),
            &key[7..]
        );
        let message = json!({"msgtype":"m.notice","body":format!("未创建任务。{help}修改后请另发新消息。"),
            "m.mentions":{"user_ids":[]},
            "m.relates_to":{"rel_type":"m.thread","event_id":event_id,"is_falling_back":true,
                "m.in_reply_to":{"event_id":event_id}}});
        let sent = self.mx(Method::PUT, &path, Some(message))?;
        ensure!(
            txt(&sent, "event_id")?.starts_with('$'),
            "missing rejection notice receipt"
        );
        Ok(())
    }

    pub(super) fn poll_space(&mut self, timeout_ms: u32) -> Result<usize> {
        let mut rooms = self.space_rooms()?;
        rooms.retain(|id| self.h.review_room.as_ref() != Some(id));
        let key = "matrix_space_checkpoint";
        let old: Cursor = self
            .store
            .setting(key)?
            .as_deref()
            .map(serde_json::from_str)
            .transpose()?
            .unwrap_or_default();
        if rooms.is_empty() {
            if old.since.is_some() {
                self.store
                    .put(key, &serde_json::to_string(&Cursor::default())?)?;
            }
            thread::sleep(Duration::from_millis(u64::from(timeout_ms)));
            return Ok(0);
        }
        let sync = self.sync_messages(&rooms, old.since.as_deref(), timeout_ms)?;
        let mut count = 0;
        if let Some(cursor) = old.since.as_deref() {
            for id in &rooms {
                // On registration or re-entry, establish a baseline first. Older
                // messages could have been sent while this room was out of scope.
                if !old.rooms.contains(id) {
                    continue;
                }
                let room = &sync["rooms"]["join"][id];
                if room.is_null() || !sync["rooms"]["leave"][id].is_null() {
                    continue;
                }
                let events = self.timeline(id, room, cursor)?;
                if !events
                    .iter()
                    .any(|e| e["sender"] == self.store.config.owner)
                {
                    continue;
                }
                // split_team already refreshes both rooms and their project bindings.
                if (self.h.review_room.is_none()
                    && (!self.space_rooms()?.contains(id) || !self.origin_ready(id)?))
                    || !self.team_available(id)?
                {
                    continue;
                }
                let origin = self.scoped(id)?;
                for event in events {
                    if receive(&origin.store, id, &event, |root, issue| {
                        origin.notify_invalid(root, issue)
                    })? {
                        count += 1;
                    }
                }
            }
        }
        // A failed API request never advances the cursor. Replayed events are
        // deduplicated by room and root event in the same SQLite transaction.
        let next = Cursor {
            since: Some(txt(&sync, "next_batch")?.to_owned()),
            rooms: rooms
                .into_iter()
                .filter(|id| sync["rooms"]["leave"][id].is_null())
                .collect(),
        };
        self.store.put(key, &serde_json::to_string(&next)?)?;
        Ok(count)
    }
}
