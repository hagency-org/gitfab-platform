//! Private operations and deployment evidence. The browser never receives credentials,
//! Linux addresses, a forge token, an upstream session id or a write-capable generic RPC.
mod monitor;
mod promotion;
mod proof;
mod readings;
pub use readings::record_access;
mod timing;
pub use promotion::{accept, capture, materialize, plan};
pub use timing::timings_report;
#[cfg(test)]
mod tests;
use anyhow::{Context, Result, ensure};
use chrono::Utc;
use reqwest::{Certificate, Client, Identity, redirect::Policy};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    net::{Ipv4Addr, SocketAddrV4},
    path::Path,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;

struct Target {
    sha: String,
    tag: String,
    image: String,
}

struct Board {
    scope: Option<String>,
    live_worker: Option<String>,
    targets: BTreeMap<String, Target>,
    view: Value,
}

impl Board {
    fn accepted(&self, id: &str) -> &Value {
        self.view["projects"]
            .as_array()
            .and_then(|rows| rows.iter().find(|p| p["id"] == id))
            .map_or(&Value::Null, |p| &p["newTask"])
    }

    fn operation(&self, mut raw: Value) -> Result<Operation> {
        // Bind a browser tab to the displayed deployment even if a restore reuses a SHA.
        let displayed = raw
            .as_object_mut()
            .context("invalid request")?
            .remove("revision");
        let current = raw["id"]
            .as_str()
            .map(|id| self.accepted(id))
            .filter(|v| !v.is_null())
            .map(|v| v["revision"].clone());
        ensure!(displayed == current, "expired deployment view");
        Ok(serde_json::from_value(raw)?)
    }
}

#[derive(Default)]
struct History {
    success: BTreeMap<String, i64>,
}

impl History {
    fn project(&mut self, id: &str, t: &Target, observed: Option<&Value>, now: i64) -> Value {
        let r = observed.unwrap_or(&Value::Null);
        // Do not use an agent clock to timestamp the overall status. A small amount of
        // skew is expected on private runner hosts. The TLS request is always fresh.
        let fresh = r["checked"]
            .as_i64()
            .is_some_and(|ts| ts.abs_diff(now) <= 300_000);
        let state = if observed.is_none() {
            "unreachable"
        } else if !fresh {
            "clock"
        } else if r["online"] != true {
            "offline"
        } else if r["sha"] != t.sha || r["tag"] != t.tag || r["image"] != t.image {
            "mismatch"
        } else {
            self.success.insert(id.to_owned(), now);
            "matched"
        };
        json!({"id":id,"state":state,"checked":now,"lastSuccess":self.success.get(id),
            "sha":r["sha"],"tag":r["tag"],"image":r["image"],"runnerTime":r["checked"]})
    }

    fn check(&mut self, board: &Board, observed: &Value, now: i64) -> Value {
        let rows = observed["projects"]
            .as_array()
            .filter(|a| a.len() == board.targets.len());
        let mut items = Vec::new();
        for (id, t) in &board.targets {
            let found = rows.and_then(|a| {
                let mut it = a.iter().filter(|r| r["id"] == *id);
                let r = it.next()?;
                (it.next().is_none() && r["revision"] == board.accepted(id)["revision"])
                    .then_some(r)
            });
            items.push(self.project(id, t, found, now));
        }
        json!({"ok":true,"items":items,"checked":now})
    }
}

struct Session {
    remote: String,
    until: Instant,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Task {
    Start {},
    View { filter: Filter },
    List {},
    Add { text: String },
    Get { id: u64 },
    Complete { id: u64 },
    Delete { id: u64 },
    Close {},
}

#[derive(Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum Filter {
    All,
    Open,
    Done,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum InvalidInput {
    Conflict,
    Tampered,
    Float,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Operation {
    Status {},
    Board {},
    Compare {
        id: String,
        sha: String,
        previous: bool,
    },
    Inspect {
        id: String,
        sha: String,
    },
    Tasks {
        id: String,
        sha: String,
        task: Task,
    },
    Document {
        id: String,
        sha: String,
    },
    Check {
        id: String,
        sha: String,
        text: String,
    },
    Notes {
        id: String,
        sha: String,
    },
    Ledger {
        id: String,
        sha: String,
        repeat: bool,
    },
    Reject {
        id: String,
        sha: String,
        sample: InvalidInput,
    },
}

impl Operation {
    fn payload(self, board: &Board, active: Option<&Session>) -> Result<Value> {
        let (id, sha, expect, mut msg) = match self {
            Self::Compare { id, sha, previous } => (
                id,
                sha,
                "DEMO-01",
                json!({"op":if previous{"compare_previous"}else{"compare"}}),
            ),
            Self::Inspect { id, sha } => (id, sha, "DEMO-01", json!({"op":"example"})),
            Self::Tasks { id, sha, task } => (id, sha, "DEMO-02", task.message(active)?),
            Self::Document { id, sha } => (id, sha, "DEMO-03", json!({"op":"document"})),
            Self::Check { id, sha, text } => {
                ensure!(
                    !text.is_empty() && text.len() <= 8192 && !text.contains('\0'),
                    "invalid text length"
                );
                (id, sha, "DEMO-03", json!({"op":"example","text":text}))
            }
            Self::Notes { id, sha } => (id, sha, "DEMO-04", json!({"op":"notes"})),
            Self::Ledger { id, sha, repeat } => (
                id,
                sha,
                "DEMO-05",
                json!({"op":if repeat{"repeat"}else{"ledger"}}),
            ),
            Self::Reject { id, sha, sample } => {
                let name = match sample {
                    InvalidInput::Conflict => "conflict",
                    InvalidInput::Tampered => "tampered",
                    InvalidInput::Float => "float",
                };
                (id, sha, "DEMO-05", json!({"op":"example","sample":name}))
            }
            Self::Status {} | Self::Board {} => anyhow::bail!("unsupported action"),
        };
        ensure!(
            id == expect && board.targets.get(&id).is_some_and(|t| t.sha == sha),
            "unapproved target"
        );
        let live = board.accepted(&id);
        let advanced = !live.is_null() && live["state"] != "rolled_back";
        if msg["op"] == "compare" || msg["op"] == "compare_previous" || msg["task"]["op"] == "view"
        {
            ensure!(advanced, "current release does not offer this action");
        }
        if !live.is_null() {
            msg["revision"] = live["revision"].clone();
        }
        msg["id"] = json!(id);
        msg["sha"] = json!(sha);
        Ok(msg)
    }
}

impl Task {
    fn message(self, session: Option<&Session>) -> Result<Value> {
        let mut payload = json!({"op":"example"});
        let mut task = match self {
            Self::Start {} => {
                ensure!(session.is_none(), "session already open");
                payload["task"] = json!({"op":"start"});
                return Ok(payload);
            }
            Self::Add { text } => {
                let title = text.trim();
                ensure!(
                    (1..=200).contains(&title.chars().count()) && !title.contains(char::is_control),
                    "invalid title"
                );
                payload["text"] = json!(title);
                json!({"op":"add"})
            }
            Self::Get { id } => json!({"op":"get","id":id}),
            Self::Complete { id } => json!({"op":"complete","id":id}),
            Self::Delete { id } => json!({"op":"delete","id":id}),
            Self::List {} => json!({"op":"list"}),
            Self::View { filter } => json!({"op":"view","filter":filter}),
            Self::Close {} => json!({"op":"close"}),
        };
        if let Some(id) = task["id"].as_u64() {
            ensure!((1..1 << 53).contains(&id), "invalid item");
        }
        task["session"] = json!(session.context("expired session")?.remote);
        payload["task"] = task;
        Ok(payload)
    }
}

/// A fixed, authenticated private connection. The public serving socket is loopback only.
pub struct Delivery {
    client: Client,
    endpoint: String,
    board: Board,
    monitor: Option<monitor::Reader>,
    access: Option<readings::Feed>,
    history: Mutex<History>,
    sessions: Mutex<BTreeMap<String, Session>>,
}

fn private_ip(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    ip.is_loopback() || (a == 100 && (64..128).contains(&b))
}

impl Delivery {
    /// Checks all signed files before binding the HTTP socket.
    ///
    /// # Errors
    /// Refuses untrusted keys, altered reports, stale candidate bindings and unrestricted addresses.
    #[allow(
        clippy::verbose_bit_mask,
        reason = "preserve octal Unix permission mask"
    )]
    pub fn open(home: &Path, worker: SocketAddrV4) -> Result<Self> {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            private_ip(*worker.ip()) && worker.port() >= 1024,
            "private worker address required"
        );
        let config = home.join("config");
        let mut board = proof::load(&home.join("board"), &config)?;
        promotion::load(home, &mut board)?;
        timing::attach(&mut board)?;
        let key = config.join("client.key");
        let m = fs::symlink_metadata(&key)?;
        ensure!(
            m.is_file() && m.permissions().mode() & 0o077 == 0,
            "private TLS key required"
        );
        let mut pem = fs::read(config.join("client.crt"))?;
        pem.push(b'\n');
        pem.extend_from_slice(&fs::read(key)?);
        let client = Client::builder()
            .https_only(true)
            .redirect(Policy::none())
            .no_proxy()
            .identity(Identity::from_pem(&pem)?)
            .tls_certs_only([Certificate::from_pem(&fs::read(
                config.join("service.crt"),
            )?)?])
            .connect_timeout(Duration::from_secs(4))
            .timeout(Duration::from_secs(60))
            .build()?;
        Ok(Self {
            client,
            endpoint: format!("https://{worker}/v1/inspect"),
            access: readings::Feed::open(home, &board)?,
            board,
            monitor: None,
            history: Mutex::default(),
            sessions: Mutex::default(),
        })
    }

    /// Associate the signed delivery board with the existing production journal.
    /// The operator supplies the path locally. Browsers cannot select profiles.
    ///
    /// # Errors
    /// Fails on a mismatched workspace, source profile, keys, or repository.
    pub fn with_monitor(mut self, home: &Path, profile: &Path) -> Result<Self> {
        self.monitor = Some(monitor::Reader::open(home, &self.board, profile)?);
        Ok(self)
    }

    /// Read only the selected project's task metadata, optionally at a signed revision.
    ///
    /// # Errors
    /// Returns an error for invalid, stale, or unverifiable monitor requests.
    pub fn monitor(&self, request: Value) -> Result<Value> {
        monitor::query(&self.board, self.monitor.as_ref(), request)
    }

    async fn request(&self, msg: &Value) -> Result<Value> {
        let mut reply = self.client.post(&self.endpoint).json(msg).send().await?;
        ensure!(reply.status() == 200, "operation unavailable");
        let mut bytes = Vec::new();
        while let Some(chunk) = reply.chunk().await? {
            ensure!(bytes.len() + chunk.len() <= 262_144, "response too large");
            bytes.extend_from_slice(&chunk);
        }
        Ok(serde_json::from_slice(&bytes)?)
    }

    async fn status(&self) -> Value {
        let mut history = self.history.lock().await;
        let progress = self
            .monitor
            .clone()
            .map(|source| tokio::task::spawn_blocking(move || source.progress()));
        let observed = match tokio::time::timeout(
            Duration::from_secs(9),
            self.request(&json!({"op":"status"})),
        )
        .await
        {
            Ok(Ok(value)) => value,
            Ok(Err(e)) => {
                eprintln!("health probe failed: {e:#}");
                Value::Null
            }
            Err(_) => Value::Null,
        };
        let mut status = history.check(&self.board, &observed, Utc::now().timestamp_millis());
        drop(history);
        if let Some(work) = progress {
            status["live"] = match work.await {
                Ok(Ok(rows)) => json!({"board":self.board.view["signature"],"items":rows}),
                _ => Value::Null,
            };
        }
        status
    }

    /// Accept a typed, tab-scoped operation. Session handles never pass through the browser.
    ///
    /// # Errors
    /// Refuses any other request, mismatched project, expired session or invalid response.
    pub async fn post(&self, tab: &str, raw: Value) -> Result<Value> {
        ensure!(uuid::Uuid::parse_str(tab).is_ok(), "missing tab");
        let op = self.board.operation(raw)?;
        let reply = match op {
            Operation::Board {} => Some(json!({"ok":true,"board":self.board.view})),
            Operation::Status {} => Some(self.status().await),
            _ => None,
        };
        if let Some(mut data) = reply {
            if let Some(feed) = &self.access {
                feed.attach(&self.board, &mut data);
            }
            return Ok(data);
        }
        let tasks = matches!(op, Operation::Tasks { .. });
        let mut sessions = if tasks {
            Some(self.sessions.lock().await)
        } else {
            None
        };
        if let Some(map) = sessions.as_mut() {
            map.retain(|_, v| v.until > Instant::now());
        }
        let msg = op.payload(&self.board, sessions.as_ref().and_then(|m| m.get(tab)))?;
        let mut data = self.request(&msg).await?;
        ensure!(
            data["id"] == msg["id"]
                && data["sha"] == msg["sha"]
                && data["result"].is_object()
                && data["revision"] == msg["revision"],
            "unbound result"
        );
        if let Some(mut map) = sessions.take() {
            let result = data["result"]
                .as_object_mut()
                .context("invalid task response")?;
            match msg["task"]["op"].as_str() {
                Some("start") => {
                    let key = result.remove("session").context("missing session")?;
                    let remote = key
                        .as_str()
                        .filter(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                        .context("bad session")?;
                    let lifetime = result
                        .get("lifetime_secs")
                        .and_then(Value::as_u64)
                        .filter(|n| (1..=900).contains(n))
                        .context("bad lifetime")?;
                    map.insert(
                        tab.to_owned(),
                        Session {
                            remote: remote.to_owned(),
                            until: Instant::now() + Duration::from_secs(lifetime),
                        },
                    );
                }
                Some("close") => {
                    ensure!(
                        result.get("closed") == Some(&Value::Bool(true)),
                        "unexpected close"
                    );
                    map.remove(tab);
                }
                _ => ensure!(!result.contains_key("session"), "session leak"),
            }
        }
        data["ok"] = Value::Bool(true);
        Ok(data)
    }
}
