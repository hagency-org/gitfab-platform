//! Local operator queries only. No inbound socket, arbitrary room, prompt, private key or write tool.
use super::{Bridge, Store, Value, json};
use crate::{Mode, digest, domain::Run, is_digest, now_ms};
use anyhow::{Context, Result, ensure};
use rmcp::{
    ErrorData, RoleServer, ServerHandler, ServiceExt,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, Implementation, ListToolsResult,
        PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool, ToolAnnotations,
    },
    service::RequestContext,
    transport::{async_rw::AsyncRwTransport, stdio_pipes},
};
use std::{path::Path, sync::Arc};
use tokio::sync::Semaphore;

const SPACE: &str = "gitfab_space";
const TASK: &str = "gitfab_task";

#[derive(Clone)]
struct Monitor {
    store: Store,
    run: Option<String>,
    binding: String,
    permits: Arc<Semaphore>,
}

fn binding(home: &Path) -> Result<String> {
    Ok(gitfab_events::canonical::sha256(&std::fs::read(
        home.join("config.json"),
    )?))
}

impl Monitor {
    fn open(home: &Path, run: Option<String>) -> Result<Self> {
        let pinned = binding(home)?;
        let store = Store::open_read_only(home)?;
        let config = &store.config;
        ensure!(
            config.mode == Mode::Live
                && config.hagency.as_ref().is_some_and(|h| h.space.is_some())
                && binding(&store.home)? == pinned,
            "live Space required"
        );
        if let Some(id) = &run {
            let r = store.run(id)?;
            ensure!(
                r.id == *id
                    && r.id == Run::id_for(&r.input)?
                    && r.project.production.is_some()
                    && !r.ui_order()
                    && !config.ui_only()
                    && r.order.is_some()
                    && r.spec.approval_event.is_some()
                    && r.module_plan.is_some(),
                "approved production order required"
            );
        }
        Ok(Self {
            store,
            run,
            binding: pinned,
            permits: Arc::new(Semaphore::new(1)),
        })
    }

    fn read(&self, name: &str) -> Result<Value> {
        // Reload the current credentials for each query. A changed profile needs a new session.
        ensure!(
            binding(&self.store.home)? == self.binding,
            "changed profile"
        );
        let mut bridge = Bridge::new(self.store.clone())?;
        let result = match (name, self.run.as_deref()) {
            (SPACE, _) => {
                let data = bridge.access()?;
                let mut summary = json!({"schema":"gitfab.mcp-space.v1","at":data["at"],
                    "production":data["production"],"rooms":data["rooms"]});
                // A separate review channel can be ready with no same-room pair.
                if let Some(route) = data.get("reviewRoute") {
                    let ready = route["ready"].as_bool().context("invalid review route")?;
                    summary["reviewRoute"] = json!({"ready":ready});
                }
                summary
            }
            (TASK, Some(id)) => bridge.monitor_task(id)?,
            _ => anyhow::bail!("unavailable"),
        };
        ensure!(
            binding(&self.store.home)? == self.binding,
            "changed profile"
        );
        Ok(result)
    }

    fn tools(&self) -> Vec<Tool> {
        let mut tools = vec![tool(
            SPACE,
            "Recheck room counts and any configured review route in the Hagency Space. Readiness does not grant access or approve work.",
        )];
        if self.run.is_some() {
            tools.push(tool(
                TASK,
                "Verify the pinned task against its Matrix approval, active roles and signed subtasks. Return progress.",
            ));
        }
        tools
    }
}

impl Bridge {
    pub(crate) fn monitor_task(&mut self, id: &str) -> Result<Value> {
        let snapshot = self.store.snapshot(id)?;
        let r = &snapshot.run;
        let cfg = &self.store.config;
        let plan = r.module_plan.as_ref().context("missing modules")?;
        let parent = snapshot.board_id.as_deref().context("missing parent")?;
        ensure!(
            self.store.observer()
                && self.h.space.is_some()
                && cfg.mode == Mode::Live
                && r.mode == Mode::Live
                && !cfg.ui_only()
                && !r.ui_order()
                && r.input.matrix
                && r.order.is_some()
                && r.spec.approval_event.is_some()
                && r.id == id
                && r.id == Run::id_for(&r.input)?
                && r.input.sender == cfg.owner
                && r.project.production.is_some()
                && r.project == *cfg.project(&r.project.id)?
                && snapshot.pending == 0
                && is_digest(&r.spec.digest),
            "not a settled Space order"
        );
        r.check_order(self.h.agents.as_ref(), self.h.review_room.as_deref())?;
        r.check_modules()?;
        self.store.verify(id)?;
        self.check()?;
        let mut origin = self.authorized_origin(&r.input.room)?;
        self.verify_team(&mut origin)?;
        origin.check_assignment_approval(r)?;
        origin.verify_modules(r, parent)?;
        let latest = self.store.snapshot(id)?;
        ensure!(
            latest.pending == 0
                && latest.board_id == snapshot.board_id
                && digest(&latest.run)? == digest(r)?,
            "task changed while reading"
        );
        let held = self.store.module_view(&latest, false, None)?["held"]
            .as_bool()
            .context("unknown module hold")?;
        // Never forward message text, role names, event IDs, tool arguments or links.
        let deps = plan
            .items
            .iter()
            .map(|m| (m.key.name(), &m.requires))
            .collect::<std::collections::BTreeMap<_, _>>();
        Ok(
            json!({"schema":"gitfab.mcp-task.v1","at":now_ms(),"project":r.project.id,
            "stage":r.stage,"version":r.version,"round":r.round,
            "revision":r.spec.revision,"specDigest":r.spec.digest,"planDigest":digest(plan)?,
            "modules":r.module_cards(),"requires":deps,"executionHeld":held}),
        )
    }
}

fn tool(name: &'static str, description: &'static str) -> Tool {
    let schema = serde_json::Map::from_iter([
        ("type".to_owned(), json!("object")),
        ("properties".to_owned(), json!({})),
        ("additionalProperties".to_owned(), json!(false)),
    ]);
    Tool::new(name, description, schema).with_annotations(
        ToolAnnotations::new()
            .read_only(true)
            .destructive(false)
            .idempotent(true)
            .open_world(true),
    )
}

impl ServerHandler for Monitor {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build()).with_server_info(
            Implementation::new("gitfab-matrix", env!("CARGO_PKG_VERSION")),
        )
    }

    fn list_tools(
        &self,
        request: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ListToolsResult, ErrorData>> + Send {
        std::future::ready(if request.is_some_and(|r| r.cursor.is_some()) {
            Err(ErrorData::invalid_params("No additional tools", None))
        } else {
            Ok(ListToolsResult::with_all_items(self.tools()))
        })
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        if request.arguments.is_some_and(|args| !args.is_empty())
            || request.input_responses.is_some()
            || request.request_state.is_some()
            || !self.tools().iter().any(|t| t.name == request.name)
        {
            return Err(ErrorData::invalid_params(
                "Expected a listed tool without arguments",
                None,
            ));
        }
        let Ok(permit) = self.permits.clone().try_acquire_owned() else {
            return Ok(CallToolResult::structured_error(json!({"error":"busy"})).into());
        };
        let service = self.clone();
        // reqwest's blocking client and every session grant remain off Tokio worker threads.
        let response = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            service.read(&request.name)
        })
        .await;
        Ok(match response {
            Ok(Ok(body)) => CallToolResult::structured(body),
            _ => CallToolResult::structured_error(json!({"error":"verification_unavailable"})),
        }
        .into())
    }
}

/// Serve bounded MCP requests over local standard input and output.
///
/// # Errors
/// Refuses an uninitialized profile, an unapproved task or a failed transport.
pub fn serve(home: &Path, run: Option<String>) -> Result<()> {
    let monitor = Monitor::open(home, run)?;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let (read, write) = stdio_pipes();
            let transport =
                AsyncRwTransport::new_server(read, write).with_max_line_length(32 * 1024);
            let session = monitor.serve(transport).await?;
            session.waiting().await?;
            Ok(())
        })
}
