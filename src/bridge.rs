//! Accept authenticated Matrix events in one approved Space or a legacy room.
//! Outbound writes use stable transaction keys and another Space member verifies each comment.
pub(crate) mod access;
pub(crate) mod agents;
mod anchors;
pub mod mcp;
pub(crate) mod recovery;
mod review;
mod space;
pub(crate) mod subtasks;
pub(crate) use subtasks::child_id;

use crate::{
    Hagency, Mode,
    domain::{Action, Human, Intake, Run, Stage},
    secret,
    store::{Pending, Store},
};
use anyhow::{Context, Result, bail, ensure};
use reqwest::{Method, Url, blocking::Client};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const MATRIX: &str = "/_matrix/client/v3";
const API: &str = "/hagency/api/v1";
#[derive(Clone)]
struct Session {
    bearer: String,
    until: Instant,
}
#[derive(Clone)]
pub struct Bridge {
    h: Hagency,
    store: Store,
    http: Client,
    writer: Option<Session>,
    reader: Option<Session>,
}
fn txt<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str()
        .filter(|s| !s.is_empty())
        .with_context(|| format!("missing {k}"))
}
fn encode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}
fn invoke(
    http: &Client,
    method: Method,
    url: &str,
    token: Option<&str>,
    data: Option<Value>,
) -> Result<Value> {
    let mut req = http.request(method, url);
    if let Some(t) = token {
        req = req.bearer_auth(t);
    }
    if let Some(body) = data {
        req = req.json(&body);
    }
    let r = req.send().map_err(reqwest::Error::without_url)?;
    if !r.status().is_success() {
        let status = r.status().as_u16();
        let v = r.json::<Value>().unwrap_or(Value::Null);
        let code = v["code"]
            .as_str()
            .or(v["errcode"].as_str())
            .unwrap_or("upstream_error");
        bail!(
            "Hagency HTTP {status} {}",
            code.chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
                .take(70)
                .collect::<String>()
        );
    }
    Ok(r.json().map_err(reqwest::Error::without_url)?)
}
impl Bridge {
    /// Set up the Matrix and project board client.
    ///
    /// # Errors
    /// Requires a configured project and valid connection settings.
    pub fn new(store: Store) -> Result<Self> {
        let mut h = store.config.hagency.clone().context("Hagency disabled")?;
        h.base = h.base.trim_end_matches('/').to_string();
        let mut builder = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(30));
        if matches!(
            Url::parse(&h.base)?.host_str(),
            Some("localhost" | "127.0.0.1" | "[::1]")
        ) {
            builder = builder.no_proxy();
        }
        let http = builder.build()?;
        Ok(Self {
            h,
            store,
            http,
            writer: None,
            reader: None,
        })
    }
    fn mx(&self, method: Method, path: &str, data: Option<Value>) -> Result<Value> {
        invoke(
            &self.http,
            method,
            &format!("{}{MATRIX}{path}", self.h.base),
            Some(&credential(&self.http, &self.h.base, &self.h.token_file)?),
            data,
        )
    }
    fn board(&mut self, read: bool, path: &str, data: Option<Value>) -> Result<Value> {
        self.native(read, &format!("/projects/{}{path}", self.h.project), data)
    }
    fn native(&mut self, read: bool, path: &str, data: Option<Value>) -> Result<Value> {
        ensure!(!read || data.is_none(), "read-only member");
        let session = if read {
            &mut self.reader
        } else {
            &mut self.writer
        };
        if session.as_ref().is_none_or(|s| s.until <= Instant::now()) {
            let proof = credential(
                &self.http,
                &self.h.base,
                if read {
                    &self.h.reader_token_file
                } else {
                    &self.h.token_file
                },
            )?;
            let grant = invoke(
                &self.http,
                Method::POST,
                &format!("{}{API}/sessions/pasion", self.h.base),
                None,
                Some(json!({"accessToken":proof})),
            )?;
            let expected = if read {
                &self.store.config.owner
            } else {
                &self.h.coordinator
            };
            ensure!(
                txt(&grant, "mxid")? == expected,
                "unexpected project member"
            );
            let ttl = (grant["validUntilMs"].as_i64().unwrap_or(0)
                - grant["observedAtMs"].as_i64().unwrap_or(0)
                - 10000)
                .clamp(1000, 600_000);
            *session = Some(Session {
                bearer: txt(&grant, "token")?.into(),
                until: Instant::now() + Duration::from_millis(ttl.unsigned_abs()),
            });
        }
        let url = format!("{}{API}{path}", self.h.base);
        let result = invoke(
            &self.http,
            if data.is_some() {
                Method::POST
            } else {
                Method::GET
            },
            &url,
            Some(&session.as_ref().context("session")?.bearer),
            data,
        );
        if result.is_err() {
            *session = None;
        }
        result
    }
    /// Resolve the coordinator and two distinct project members.
    ///
    /// # Errors
    /// Fails if identities, room membership, encryption, or board capabilities are incompatible.
    pub fn check(&mut self) -> Result<Value> {
        let disc = invoke(
            &self.http,
            Method::GET,
            &format!("{}{API}/discovery", self.h.base),
            None,
            None,
        )?;
        ensure!(
            disc["capabilities"]
                .as_array()
                .is_some_and(|a| a.iter().any(|x| x == "project-board-v5")),
            "Hagency project-board-v5 required"
        );
        ensure!(
            self.mx(Method::GET, "/account/whoami", None)?["user_id"] == self.h.coordinator,
            "Matrix coordinator mismatch"
        );
        if self.h.space.is_some() {
            self.space_rooms()?;
        } else {
            let state = self.mx(
                Method::GET,
                &format!("/rooms/{}/state", encode(&self.h.room)),
                None,
            )?;
            let state = state.as_array().context("room state")?;
            ensure!(
                !state.iter().any(|s| s["type"] == "m.room.encryption"),
                "select a dedicated non-encrypted project room"
            );
            for user in [&self.store.config.owner, &self.h.coordinator] {
                ensure!(
                    state.iter().any(|s| s["type"] == "m.room.member"
                        && s["state_key"] == *user
                        && s["content"]["membership"] == "join"),
                    "missing room member"
                );
            }
        }
        for reader in [false, true] {
            let board = self.board(reader, "/board", None)?;
            ensure!(
                board["readOnly"] == false && board["capability"] == "project-board-v5",
                "inactive project board"
            );
        }
        Ok(
            json!({"board":"project-board-v5","project":self.h.project,"coordinator":self.h.coordinator,"reader":self.store.config.owner,"room":self.h.space.is_none().then_some(&self.h.room),"space":self.h.space}),
        )
    }
    /// Publish one revision using stable transaction identifiers.
    ///
    /// # Errors
    /// Fails on a conflicting task, missing reply, or failed independent readback.
    pub fn publish(&mut self, item: &Pending) -> Result<()> {
        let r = &item.run;
        if self.h.space.is_some() {
            return self.authorized_origin(&r.input.room)?.publish(item);
        }
        let key = format!("{}-v{}", r.id, r.version);
        let board_id = if let Some(id) = &item.board_id {
            id.clone()
        } else {
            let fields = json!({"title":format!("{} · {} · {}",r.project.id,r.work_title(),r.id),
                "description":format!("{}\n{}\nThread {}\nHuman {}\n请求 {}\n{}",r.id,r.input.room,r.input.root,r.input.sender,crate::digest(&r.input)?,r.input.request),
                "labels":["GitFab",r.project.id]});
            let cmd =
                json!({"idempotencyKey":format!("{}-create",r.id),"state":"todo","fields":fields});
            let out = self.board(false, "/tasks", Some(cmd))?;
            let id = txt(&out["task"], "id")?.to_string();
            self.store.bind_board(&r.id, &id)?;
            id
        };
        ensure!(
            board_id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_'),
            "malformed board id"
        );
        r.check_modules()?;
        self.sync_modules(item, &board_id)?;
        let path = format!("/tasks/{board_id}");
        let task = self.board(true, &path, None)?;
        let wanted = if r.stage == Stage::Reporting {
            "done"
        } else {
            r.stage.board()
        };
        if task["task"]["state"] != wanted {
            let version = task["task"]["version"]
                .as_i64()
                .context("task version missing")?;
            self.board(false,&format!("{path}/move"),Some(json!({"idempotencyKey":format!("{key}-move-{version}"),"expectedVersion":version,"state":wanted,"position":"append"})))?;
        }
        let body = message(r, &board_id, &item.action, &self.store.config.public_url);
        let comment = board_comment(r, &body);
        let result = self.board(
            false,
            &format!("{path}/comments"),
            Some(json!({"idempotencyKey":format!("{key}-comment"),"body":comment})),
        )?;
        let comment_id = txt(&result["comment"], "id")?;
        let detail = self.board(true, &path, None)?;
        ensure!(
            detail["task"]["id"] == board_id && detail["task"]["state"] == wanted,
            "board state changed"
        );
        let mut cursor = 0;
        loop {
            let page = self.board(
                true,
                &format!("{path}/comments?after={cursor}&limit=100"),
                None,
            )?;
            if page["items"].as_array().is_some_and(|rows| {
                rows.iter().any(|row| {
                    row["id"] == comment_id
                        && row["author"] == self.h.coordinator
                        // Hagency normalizes board comments. Matrix and the signed
                        // milestone must retain every original byte, including LF.
                        && row["body"] == comment.trim()
                })
            }) {
                break;
            }
            let next = page["next"].as_i64().unwrap_or(0);
            ensure!(
                page["hasMore"] == true && next > cursor,
                "independent comment readback failed"
            );
            cursor = next;
        }
        let card = card(r, &board_id, &body)?;
        let target = format!("/rooms/{}/send/m.room.message/{key}", encode(&r.input.room));
        let out = self.mx(Method::PUT, &target, Some(card))?;
        let event_id = txt(&out, "event_id")?;
        self.store.delivered(item.seq, event_id, comment_id)?;
        Ok(())
    }
    fn send_index(&mut self, r: &Run) -> Result<()> {
        use base64::{Engine, engine::general_purpose::STANDARD};
        if self.h.space.is_some() {
            return self.authorized_origin(&r.input.room)?.send_index(r);
        }
        let index = crate::handoff::prepare(&self.store, r)?;
        let key = crate::handoff::key(r);
        let filename = format!("{key}.json");
        let data = STANDARD.encode(serde_json::to_vec_pretty(&index)?);
        let board = txt(&index["report"], "board_id")?;
        ensure!(
            board.starts_with("tsk_")
                && board
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_'),
            "invalid board reference"
        );
        let path = format!("/tasks/{board}/attachments");
        let response = self.board(
            false,
            &path,
            Some(json!({"idempotencyKey":key,"filename":filename,
            "contentType":"application/json","data":data})),
        )?;
        let id = txt(&response, "attachment")?;
        ensure!(
            id.starts_with("att_") && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
            "invalid attachment response"
        );
        let found = self.board(true, &format!("{path}/{id}"), None)?;
        ensure!(
            found["id"] == id
                && found["filename"] == filename
                && found["contentType"] == "application/json"
                && found["data"] == data,
            "attachment readback mismatch"
        );
        let record = json!({"attachment":id,"filename":filename,"index":index});
        self.store.put(&key, &record.to_string())?;
        self.store.notify();
        Ok(())
    }

    // Terminal runs with no matching receipt are the durable queue for evidence attachments.
    // Replaying the deterministic body uses the original Hagency idempotency key.
    fn attach_one(&mut self) -> Result<usize> {
        for r in self.store.runs()? {
            if !r.input.matrix
                || !matches!(r.stage, Stage::Complete | Stage::RolledBack)
                || self.store.pending(&r.id)?
                || self.store.setting(&crate::handoff::key(&r))?.is_some()
                || !self.store.remembered(&r)?
            {
                continue;
            }
            let after = format!("{}-after", crate::handoff::key(&r));
            let now = crate::now_ms();
            if self
                .store
                .setting(&after)?
                .is_some_and(|v| v.parse::<i64>().unwrap_or(0) > now)
            {
                continue;
            }
            if let Err(error) = self.send_index(&r) {
                self.store.put(&after, &(now + 30_000).to_string())?;
                return Err(error);
            }
            return Ok(1);
        }
        Ok(0)
    }

    /// Deliver pending updates and publish the final signed index.
    ///
    /// # Errors
    /// A delivery error leaves the affected work pending for retry.
    pub fn flush(&mut self) -> Result<usize> {
        let mut n = 0;
        while let Some(pending) = self.store.next_delivery()? {
            if let Err(error) = self.publish(&pending) {
                self.store.delivery_error(&pending, &error.to_string())?;
                return Err(error);
            }
            n += 1;
            if n >= 16 {
                break;
            }
        }
        Ok(n + self.attach_one()?)
    }
    /// Consume one incremental Matrix sync, including any timeline gaps.
    ///
    /// # Errors
    /// Rejects truncated history or a failed operation before advancing the cursor.
    pub fn poll(&mut self, timeout_ms: u32) -> Result<usize> {
        if self.h.space.is_some() {
            return self.poll_space(timeout_ms);
        }
        let since = self.store.setting("matrix_since")?;
        let response = self.sync_messages(
            std::slice::from_ref(&self.h.room),
            since.as_deref(),
            timeout_ms,
        )?;
        let room = &response["rooms"]["join"][&self.h.room];
        ensure!(
            response["rooms"]["leave"][&self.h.room].is_null(),
            "coordinator left the room"
        );
        ensure!(
            !room["state"]["events"]
                .as_array()
                .is_some_and(|events| events.iter().any(|e| e["type"] == "m.room.encryption")),
            "room is now encrypted"
        );
        let mut count = 0;
        if let Some(cursor) = since {
            let events = self.timeline(&self.h.room, room, &cursor)?;
            for event in events {
                if process(&self.store, &self.h.room, &event)? {
                    count += 1;
                }
            }
        }
        self.store
            .put("matrix_since", txt(&response, "next_batch")?)?;
        Ok(count)
    }
    fn sync_messages(
        &self,
        rooms: &[String],
        since: Option<&str>,
        timeout_ms: u32,
    ) -> Result<Value> {
        ensure!(!rooms.is_empty(), "refusing unscoped Matrix sync");
        let filter = json!({"presence":{"types":[]},"room":{"rooms":rooms,"timeline":{"types":["m.room.message"],"limit":100},"state":{"types":["m.room.encryption"]},"ephemeral":{"types":[]}}});
        let mut q = url::form_urlencoded::Serializer::new(String::new());
        q.append_pair("filter", &filter.to_string())
            .append_pair("timeout", &timeout_ms.to_string())
            .append_pair("set_presence", "offline");
        if let Some(cursor) = since {
            q.append_pair("since", cursor);
        }

        self.mx(Method::GET, &format!("/sync?{}", q.finish()), None)
    }
    fn timeline(&self, id: &str, room: &Value, cursor: &str) -> Result<Vec<Value>> {
        let timeline = &room["timeline"];
        let mut events = timeline["events"].as_array().cloned().unwrap_or_default();
        if timeline["limited"] == true {
            // Do not silently drop a gap during a long restart.
            let mut end = txt(timeline, "prev_batch")?.to_owned();
            let mut earlier = vec![];
            for n in 0..100 {
                let path = format!(
                    "/rooms/{}/messages?dir=b&limit=100&from={}&to={}",
                    encode(id),
                    encode(&end),
                    encode(cursor)
                );
                let page = self.mx(Method::GET, &path, None)?;
                let chunk = page["chunk"].as_array().context("missing Matrix history")?;
                earlier.extend(chunk.iter().cloned());
                let Some(next) = page["end"].as_str() else {
                    break;
                };
                if next == cursor || chunk.is_empty() {
                    break;
                }
                ensure!(
                    next != end && n < 99,
                    "Matrix history gap, manual reconciliation required"
                );
                next.clone_into(&mut end);
            }
            earlier.reverse();
            earlier.append(&mut events);
            events = earlier;
        }

        Ok(events)
    }
}

pub(crate) fn board_comment(run: &Run, body: &str) -> String {
    if body.len() <= 8192 {
        return body.to_owned();
    }
    // Keep the full original in the room, not a truncated approval or partial URL.
    format!(
        "{} · {} · {} · v{}\nSpec v{} · {}\n长消息请核对原讨论串 {} 的完整内容。\n完整消息摘要 {}",
        run.project.id,
        run.id,
        run.stage.title(),
        run.version,
        run.spec.revision,
        run.spec.digest,
        run.input.root,
        gitfab_events::canonical::sha256(body.as_bytes())
    )
}

pub(crate) fn message(run: &Run, board_id: &str, action: &str, url: &str) -> String {
    use std::fmt::Write as _;
    let mode = match run.mode {
        Mode::Rehearsal => "隔离演练",
        Mode::Live => "验收运行",
    };
    let state = if run.stage == Stage::Reporting && run.restored.is_some() {
        "重新上线成功 · 结果回写"
    } else if run.stage == Stage::Reporting {
        "部署成功 · 结果回写"
    } else {
        run.stage.title()
    };
    let mut out = format!(
        "[{mode}] {} · {} · {state}\n看板 {board_id} · {} · v{} · 返工 {}/2\n{} · Spec v{} · {}\nHuman {} · Token {}\n{}/?run={}",
        run.project.id,
        run.work_title(),
        run.id,
        run.version,
        run.round,
        action,
        run.spec.revision,
        run.spec.digest,
        run.input.sender,
        run.tokens,
        url.trim_end_matches('/'),
        run.id
    );
    if run.stage == Stage::AwaitingSpec {
        let _ = write!(out, "\n\n{}", run.spec.body);
    }
    if let Some(plan) = &run.module_plan {
        for (m, card) in plan.items.iter().zip(run.module_cards()) {
            let _ = write!(
                out,
                "\n{} · {}",
                m.title,
                card["status"].as_str().unwrap_or("等待同步")
            );
        }
    }
    if let Some(b) = &run.build {
        let label = if run.ui_order() {
            "UI 源文件提案（尚未合入）"
        } else if run.mode == Mode::Rehearsal {
            "本地分支差异（未创建 PR）"
        } else {
            "PR"
        };
        let _ = write!(
            out,
            "\n提交 {} {}\n{label} {}\n测试 {} · {} · {}\n平台检查 {} · 审查 {}",
            b.sha,
            b.commit_url,
            b.pr,
            b.tests_passed,
            b.report,
            b.report_digest,
            b.checks,
            b.platform_review
        );
    }
    if let Some(order) = &run.order {
        let _ = write!(
            out,
            "\n实现者 {} · 审查者 {}",
            order.agents.implementer, order.agents.reviewer
        );
        if run.ui_order() {
            out.push_str("\n仅检查 UI 提案，浏览器验收待人工执行。");
        }
    }
    if let Some(v) = &run.review {
        let _ = write!(out, "\nReviewer {:?} · {}", v.verdict, v.reason);
    }
    if let Some(r) = &run.release {
        let _ = write!(out, "\nRelease {} {}", r.tag, r.url);
    }
    if let Some(d) = run.current_deployment() {
        let _ = write!(
            out,
            "\n部署 {} · {}\n镜像 {}\nSBOM {}\n签名、账本与证据 {}/?view=audit&run={}",
            d.tag,
            d.receipt_id,
            d.image_ref,
            d.sbom_digest,
            url.trim_end_matches('/'),
            run.id
        );
    }
    if let Some(guide) = recovery::help(run) {
        let _ = write!(out, "\n{guide}");
    }
    if let Some(reason) = &run.reason {
        let _ = write!(out, "\n处理说明 {reason}");
    }
    out
}
/// Render a task revision and its optional approval request.
///
/// # Errors
/// An out-of-range expiry cannot be represented in Matrix.
pub fn card(run: &Run, board_id: &str, body: &str) -> Result<Value> {
    let mut c = json!({"msgtype":"m.text","body":body,"m.relates_to":{"rel_type":"m.thread","event_id":run.input.root,
        "is_falling_back":true,"m.in_reply_to":{"event_id":run.input.root}},
        "m.mentions":{"user_ids":[]},
        "io.gitfab.task.v1":{"task_id":run.id,"board_id":board_id,"project":run.project.id,"stage":run.stage,"round":run.round,
            "owner":run.input.sender,"supervisor":"GitFab","spec":run.spec.digest,"tokens":run.tokens,"version":run.version}});
    if let Some(plan) = &run.module_plan {
        c["io.gitfab.task.v1"]["module_plan"] = json!(crate::digest(plan)?);
        c["io.gitfab.task.v1"]["modules"] = json!(run.module_cards());
    }
    if let Some(d) = run
        .current_deployment()
        .filter(|_| run.project.production.is_some() || run.restored.is_some())
    {
        c["io.gitfab.task.v1"]["active_receipt"] = json!(d.receipt_id);
        c["io.gitfab.task.v1"]["active_sha"] = json!(d.sha);
        c["io.gitfab.task.v1"]["active_version"] = json!(d.tag);
    }
    if run.stage == Stage::AwaitingSpec {
        let expires = chrono::DateTime::from_timestamp_millis(run.spec.expires_ms)
            .context("approval expiry")?;
        c["org.octos.approval_request"] = json!({"request_id":run.request_id(),"tool_name":"gitfab.confirm_spec",
            "title":format!("确认 {}{} Spec v{}",run.project.id,if run.ui_order(){" UI"}else{""},run.spec.revision),"summary":run.spec.body,
            "tool_args_digest":run.spec.digest,"authorized_approvers":[run.input.sender],"risk_level":"normal",
            "on_timeout":"notify","expires_at":expires.to_rfc3339()});
        c["org.octos.actions"] = json!([{"id":"approve","label":"确认并派工","style":"primary"},{"id":"deny","label":"退回修改","style":"danger"}]);
    }
    Ok(c)
}
fn process_decision(
    store: &Store,
    room: &str,
    event_id: &str,
    content: &Value,
    answer: &Value,
) -> Result<bool> {
    let cfg = store
        .config
        .hagency
        .as_ref()
        .context("missing room config")?;
    let Some(source) = answer["source_event_id"].as_str() else {
        return Ok(false);
    };
    if content["m.relates_to"]["m.in_reply_to"]["event_id"] != source
        || content["org.octos.target_user_id"] != cfg.coordinator
    {
        return Ok(false);
    }
    let Some(original) = store.request_for(source)? else {
        return Ok(false);
    };
    let run = store.run(&original.id)?;
    if run.version != original.version
        || run.stage != Stage::AwaitingSpec
        || run.input.room != room
        || answer["request_id"] != run.request_id()
        || answer["tool_args_digest"] != run.spec.digest
        || crate::now_ms() >= run.spec.expires_ms
    {
        return Ok(false);
    }
    let approve = match answer["decision"].as_str() {
        Some("approve") => true,
        Some("deny") => false,
        _ => return Ok(false),
    };
    store.apply(
        &run.id,
        run.version,
        &store.config.owner,
        event_id,
        Action::Human(Human::Decide {
            approve,
            revision: run.spec.revision,
            spec_digest: run.spec.digest,
        }),
    )?;
    Ok(true)
}

/// Returns false for non-requests and invalid/stale approvals. No client-submitted MXID is trusted.
///
/// # Errors
/// Propagates storage and state transition errors for authenticated messages.
pub fn process(store: &Store, room: &str, event: &Value) -> Result<bool> {
    receive(store, room, event, |_, _| Ok(()))
}

fn receive(
    store: &Store,
    room: &str,
    event: &Value,
    notify: impl FnOnce(&str, &crate::domain::InvalidText) -> Result<()>,
) -> Result<bool> {
    let cfg = store
        .config
        .hagency
        .as_ref()
        .context("missing room config")?;
    let content = &event["content"];
    if cfg.space.is_some()
        || cfg.room != room
        || event.get("room_id").is_some_and(|r| r != room)
        || event["sender"] != store.config.owner
        || event["type"] != "m.room.message"
        || content["msgtype"] != "m.text"
        || event.get("state_key").is_some()
        || event["unsigned"].get("redacted_because").is_some()
        || event["unsigned"]["m.relations"].get("m.replace").is_some()
        || content["m.relates_to"]["rel_type"] == "m.replace"
        || content.get("m.new_content").is_some()
    {
        return Ok(false);
    }
    let Some(event_id) = event["event_id"]
        .as_str()
        .filter(|id| id.starts_with('$') && id.len() < 255)
    else {
        return Ok(false);
    };
    if let Some(answer) = content.get("org.octos.approval_response") {
        return process_decision(store, room, event_id, content, answer);
    }
    let Some(text) = content["body"].as_str().map(str::trim) else {
        return Ok(false);
    };
    if !content["m.relates_to"].is_null() {
        return recovery::process(store, room, event_id, content);
    }
    let short = cfg.coordinator.split(':').next().unwrap_or_default();
    let mut parts = text.split_whitespace();
    let Some(address) = parts
        .next()
        .map(|s| s.trim_end_matches([':', ',', '，', '：']))
    else {
        return Ok(false);
    };
    let mention = &content["m.mentions"];
    if mention["room"] == true {
        return Ok(false);
    }
    let targeted = mention["user_ids"]
        .as_array()
        .is_some_and(|ids| ids.len() == 1 && ids[0] == cfg.coordinator);
    if !mention["user_ids"].is_null()
        && !targeted
        && !mention["user_ids"].as_array().is_some_and(Vec::is_empty)
    {
        return Ok(false);
    }
    // With an authenticated Matrix mention the visible name may differ from the MXID.
    if !targeted && address != cfg.coordinator && address != short {
        return Ok(false);
    }
    let Some(demo) = parts.next() else {
        return Ok(false);
    };
    let Ok(project) = store.config.project(demo) else {
        return Ok(false);
    };
    let production = project.production.is_some();
    let body = text
        .split_once(char::is_whitespace)
        .and_then(|(_, rest)| rest.trim_start().strip_prefix(demo))
        .unwrap_or("")
        .trim();
    if (!production && crate::domain::validate_text(body, crate::domain::REQUEST_BYTES).is_err())
        || (crate::orders::is_ui(body) && (cfg.agents.is_none() || production))
        || (cfg.ui_only && !crate::orders::is_ui(body))
    {
        return Ok(false);
    }
    let result = store.submit(Intake {
        matrix: true,
        project: demo.into(),
        room: room.into(),
        root: event_id.into(),
        sender: store.config.owner.clone(),
        request: body.into(),
    });
    // The submitted body can fit even though the fully assembled Spec does not.
    // Reject only typed input errors. Storage and transport failures must retry.
    if let Err(err) = result {
        if production && let Some(reason) = err.downcast_ref::<crate::domain::InvalidText>() {
            notify(event_id, reason)?;
            return Ok(false);
        }
        return Err(err);
    }
    Ok(true)
}

/// A configured token file may hold either a managed access token or an OAuth refresh grant.
/// Only this process rotates grants. Issuer pinning prevents credential forwarding on reconfiguration.
fn credential(client: &Client, base: &str, path: &std::path::Path) -> Result<String> {
    use std::{fs, io::Write, os::unix::fs::OpenOptionsExt};
    let lock_path = path.with_extension("lock");
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(lock_path)?;
    fs2::FileExt::lock_exclusive(&lock)?;
    let raw = secret(path)?;
    if !raw.starts_with('{') {
        return Ok(raw);
    }
    let mut grant: Value = serde_json::from_str(&raw)?;
    ensure!(
        grant["base"] == base,
        "token file belongs to another server"
    );
    let now = chrono::Utc::now().timestamp();
    if grant["expires_at"].as_i64().unwrap_or(0) > now + 30 {
        return Ok(txt(&grant, "access_token")?.into());
    }
    let resp = client
        .post(format!("{base}/auth/oauth2/token"))
        .form(&[
            ("grant_type", "refresh_token"),
            ("client_id", txt(&grant, "client_id")?),
            ("refresh_token", txt(&grant, "refresh_token")?),
        ])
        .send()
        .map_err(reqwest::Error::without_url)?;
    ensure!(
        resp.status().is_success(),
        "OAuth grant refresh refused ({})",
        resp.status().as_u16()
    );
    let reply: Value = resp.json().map_err(reqwest::Error::without_url)?;
    let token = txt(&reply, "access_token")?.to_string();
    grant["access_token"] = json!(token);
    grant["expires_at"] = json!(now + reply["expires_in"].as_i64().unwrap_or(300));
    if let Some(v) = reply["refresh_token"].as_str() {
        grant["refresh_token"] = json!(v);
    }
    let tmp = path.with_extension(format!("tmp-{}", uuid::Uuid::new_v4()));
    let mut f = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&tmp)?;
    f.write_all(&serde_json::to_vec(&grant)?)?;
    f.sync_all()?;
    fs::rename(tmp, path)?;
    Ok(token)
}
