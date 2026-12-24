//! Redacted Matrix anchors read independently of the coordinator after publication.
use super::{Bridge, MATRIX, card, credential, encode, invoke, message, txt};
use crate::{
    domain::{Run, Stage},
    handoff,
};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::Method;
use serde_json::{Value, json};
use std::collections::BTreeMap;

impl Bridge {
    pub(super) fn observed(&self, event: &str, sender: &str) -> Result<(Value, Value)> {
        let endpoint = format!(
            "{}{MATRIX}/rooms/{}/event/{}",
            self.h.base,
            encode(&self.h.room),
            encode(event)
        );
        let token = credential(&self.http, &self.h.base, &self.h.reader_token_file)?;
        let v = invoke(&self.http, Method::GET, &endpoint, Some(&token), None)?;
        ensure!(
            v["event_id"] == event
                && v["sender"] == sender
                && v["room_id"] == self.h.room
                && v["type"] == "m.room.message"
                && v.get("state_key").is_none()
                && v["unsigned"].get("redacted_because").is_none()
                && v["unsigned"]["m.relations"].get("m.replace").is_none()
                && v["content"].get("m.new_content").is_none()
                && v["content"]["m.relates_to"]["rel_type"] != "m.replace"
                && v["origin_server_ts"].as_i64().is_some_and(|ms| ms > 0),
            "unreadable or unexpected Matrix anchor"
        );
        Ok((
            json!({"event_id":event,"sender":sender,"origin_server_ts":v["origin_server_ts"]}),
            v["content"].clone(),
        ))
    }

    fn comments(&mut self, task: &str) -> Result<BTreeMap<String, Value>> {
        let mut cursor = 0;
        let mut messages = BTreeMap::new();
        loop {
            let page = self.board(
                true,
                &format!("{task}/comments?limit=100&after={cursor}"),
                None,
            )?;
            for c in page["items"].as_array().context("invalid comment list")? {
                ensure!(
                    messages
                        .insert(txt(c, "id")?.to_owned(), c.clone())
                        .is_none(),
                    "duplicate comment ID"
                );
            }
            if page["hasMore"] == false {
                return Ok(messages);
            }
            let next = page["next"].as_i64().context("invalid next cursor")?;
            ensure!(
                next > cursor && messages.len() < 100_000,
                "invalid pagination"
            );
            cursor = next;
        }
    }

    fn read_index(&mut self, run: &Run, task: &str) -> Result<Value> {
        let record =
            handoff::readback(&self.store, &run.id, run.version)?.context("no read-back index")?;
        let id = txt(&record, "attachment")?;
        ensure!(
            id.starts_with("att_") && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'),
            "invalid attachment id"
        );
        let attachment = self.board(true, &format!("{task}/attachments/{id}"), None)?;
        let data = STANDARD.decode(txt(&attachment, "data")?)?;
        ensure!(
            attachment["filename"] == record["filename"]
                && attachment["id"] == id
                && serde_json::from_slice::<Value>(&data)? == record["index"],
            "attachment content mismatch"
        );
        let _ = handoff::download(&self.store, &run.id, run.version)?;
        Ok(record)
    }

    fn observed_decision(&self, run: &Run) -> Result<(Value, Value, String)> {
        let (root, initial) = self.observed(&run.input.root, &run.input.sender)?;
        ensure!(
            txt(&initial, "body")?.contains(&run.project.id),
            "project does not match room root"
        );
        let (approval, reply) = self.observed(
            run.spec.approval_event.as_deref().context("no approval")?,
            &run.input.sender,
        )?;
        let answer = &reply["org.octos.approval_response"];
        let source = txt(answer, "source_event_id")?;
        ensure!(
            reply["org.octos.target_user_id"] == self.h.coordinator
                && reply["m.relates_to"]["m.in_reply_to"]["event_id"] == source
                && answer["request_id"] == run.request_id()
                && answer["decision"] == "approve"
                && answer["tool_args_digest"] == run.spec.digest,
            "approval content differs"
        );
        Ok((root, approval, source.to_owned()))
    }

    /// Check the approval with a second member before disclosing any input to a role.
    pub(super) fn check_assignment_approval(&self, run: &Run) -> Result<()> {
        let (_, _, source) = self.observed_decision(run)?;
        let submitted = self
            .store
            .request_for(&source)?
            .context("unknown approval card")?;
        let (_, content) = self.observed(&source, &self.h.coordinator)?;
        let expected = card(&submitted, "", "")?;
        ensure!(
            submitted.id == run.id
                && submitted.stage == Stage::AwaitingSpec
                && submitted.spec.digest == run.spec.digest
                && submitted.spec.body == run.spec.body
                && submitted.order == run.order
                && content["io.gitfab.task.v1"]["task_id"] == run.id
                && content["m.relates_to"]["rel_type"] == "m.thread"
                && content["m.relates_to"]["event_id"] == run.input.root
                && content["org.octos.approval_request"] == expected["org.octos.approval_request"],
            "approval card does not match this Spec"
        );
        Ok(())
    }

    /// Read the task, room events and attachment through a second member. Sign only references and times.
    ///
    /// # Errors
    /// Returns an error if the task has changed, any record is missing, or the readers disagree.
    pub fn anchors(&mut self, id: &str) -> Result<Value> {
        if let Some(space) = self.h.space.clone() {
            let run = self.store.run(id)?;
            self.review_binding(&run)?;
            return self
                .authorized_origin(&run.input.room)?
                .anchors_for(id, Some(&space));
        }
        self.anchors_for(id, None)
    }

    fn anchors_for(&mut self, id: &str, space: Option<&str>) -> Result<Value> {
        self.check()?;
        let state = self.store.snapshot(id)?;
        let run = &state.run;
        ensure!(
            run.input.matrix
                && run.input.room == self.h.room
                && state.pending == 0
                && matches!(run.stage, Stage::Complete | Stage::RolledBack),
            "expected a published task in this room"
        );
        let board = state.board_id.context("no task card")?;
        ensure!(super::child_id(&board), "invalid task id");
        let path = format!("/tasks/{board}");
        let detail = self.board(true, &path, None)?;
        ensure!(
            detail["task"]["state"] == "done"
                && detail["task"]["id"] == board
                && detail["task"]["createdBy"] == self.h.coordinator
                && txt(&detail["task"], "description")?.contains(&run.input.root),
            "wrong task"
        );
        let mut comments = self.comments(&path)?;
        let record = self.read_index(run, &path)?;
        let (root, approval, source) = self.observed_decision(run)?;
        let mut events = vec![];
        let mut matched = false;
        for entry in state
            .events
            .iter()
            .filter(|e| e["action"] != "readback_verified")
        {
            let event = txt(entry, "thread")?;
            let comment = txt(entry, "comment")?;
            let version = u32::try_from(entry["revision"].as_u64().context("missing revision")?)?;
            let saved = self.store.view_at(id, version)?;
            let (mut anchor, content) = self.observed(event, &self.h.coordinator)?;
            let linked = comments.remove(comment).context("missing task comment")?;
            let body = message(
                &saved,
                &board,
                txt(entry, "action")?,
                &self.store.config.public_url,
            );
            let expected = card(&saved, &board, &body)?;
            ensure!(
                linked["author"] == self.h.coordinator
                    && linked["body"] == super::board_comment(&saved, &body).trim()
                    && content["body"] == body
                    && content["io.gitfab.task.v1"] == expected["io.gitfab.task.v1"]
                    && content["m.relates_to"]["rel_type"] == "m.thread"
                    && content["m.relates_to"]["event_id"] == run.input.root,
                "Hagency task and Matrix thread differ at revision {version}"
            );
            if event == source {
                ensure!(
                    saved.stage == Stage::AwaitingSpec
                        && saved.spec.digest == run.spec.digest
                        && content["org.octos.approval_request"]
                            == expected["org.octos.approval_request"],
                    "approved request no longer matches"
                );
                matched = true;
            }
            anchor["revision"] = json!(version);
            anchor["action"] = entry["action"].clone();
            anchor["comment_id"] = json!(comment);
            events.push(anchor);
        }
        ensure!(
            matched && self.store.run(id)?.version == run.version,
            "approval absent or task changed during audit"
        );
        let mut evidence = json!({"schema_version":"gitfab.anchors.v1","run":id,"revision":run.version,
            "mode":run.mode,"project":run.project.id,"room":self.h.room,"board_id":board,"root":root,
            "coordinator":self.h.coordinator,"approval":approval,"request_event_id":source,"spec":run.spec.digest,
            "events":events,"attachment":record["attachment"],"bundle_digest":record["index"]["bundle_digest"]});
        if run.project.production.is_some() {
            evidence["origin"] = json!({"base":self.h.base,"project":self.h.project,
                 "space":space.context("production requires a verified Space origin")?});
        }
        if let Some(plan) = &run.module_plan {
            let ids = self.verify_modules(run, &board)?;
            evidence["module_plan"] = json!(crate::digest(plan)?);
            evidence["subtasks"] = json!(ids);
        }
        let observation = self.store.sign_manifest(&evidence)?;
        handoff::validate_anchors(
            &observation,
            &record["index"],
            &self.store.home.join("keys"),
        )?;
        self.store.put(
            &format!("{}-v{}-anchors", run.id, run.version),
            &observation.to_string(),
        )?;
        Ok(observation)
    }
}
