//! Loopback Topcoat application. Read-only dashboard and authenticated control plane.
use crate::{
    bridge::Bridge,
    domain::{Action, Human, Intake, Run},
    store::Store,
    worker,
};
use anyhow::ensure;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{fs, path::Path, thread, time::Duration};
use topcoat::{
    Result,
    context::{Cx, context},
    router::{
        Body, BodyLimit,
        content::{
            Json,
            websocket::{Message, WebSocketUpgrade},
        },
        error::{bad_request, forbidden, not_found},
        module_router, page,
        request::{headers, uri},
        response::Response,
        route,
    },
    view::{Unescaped, View, emit, live, view},
};
use uuid::Uuid;

#[derive(Clone)]
struct App {
    store: Store,
    operator: String,
}

fn note(store: &Store, key: &str, text: &str) {
    if store.setting(key).ok().flatten().as_deref() != Some(text) && store.put(key, text).is_ok() {
        store.notify();
    }
}
fn supervise(store: &Store, index: usize) {
    let status = if index == 0 {
        "worker".to_owned()
    } else {
        format!("worker_{index}")
    };
    loop {
        let result = (if index == 0 {
            store.remember_new()
        } else {
            Ok(())
        })
        .and_then(|()| worker::work_one(store));
        match result {
            Ok(more) => {
                note(store, &status, "ready");
                if more.is_none() {
                    thread::sleep(Duration::from_millis(450));
                }
            }
            Err(e) => {
                eprintln!("worker: {e}");
                note(store, &status, "error");
                thread::sleep(Duration::from_secs(4));
            }
        }
    }
}
fn listen(store: &Store) {
    loop {
        let result = (|| -> anyhow::Result<()> {
            let mut bridge = Bridge::new(store.clone())?;
            bridge.check()?;
            loop {
                let synced = bridge.flush();
                if let Err(ref error) = synced {
                    eprintln!("Hagency delivery delayed: {error}");
                }
                bridge.poll(1200)?;
                note(
                    store,
                    "matrix",
                    if synced.is_ok() { "ready" } else { "retrying" },
                );
                thread::sleep(Duration::from_millis(120));
            }
        })();
        if let Err(e) = result {
            eprintln!("Hagency: {e}");
            note(store, "matrix", "error");
            thread::sleep(Duration::from_secs(12));
        }
    }
}
/// Run the loopback Topcoat service and its bounded supervisor.
///
/// # Errors
/// Fails on invalid operator credentials, failed recovery, or a listener error.
pub fn serve(store: Store) -> anyhow::Result<()> {
    let operator = crate::secret(&store.home.join("operator.token"))?;
    serve_with(store, operator)
}

/// Serve an existing rehearsal on a separate port. No worker, signing key, Matrix
/// connection or write access to the workshop database is needed for these views.
///
/// # Errors
/// Fails for a live profile, incorrect binding, invalid operator file or occupied port.
pub fn showcase(home: &Path, port: u16, token_file: &Path) -> anyhow::Result<()> {
    let store = Store::open_profile(home, Some(port))?;
    let operator = crate::secret(token_file)?;
    serve_with(store, operator)
}

fn serve_with(store: Store, operator: String) -> anyhow::Result<()> {
    ensure!(operator.len() >= 32, "operator key is too short");
    let workers = if store.observer() {
        0
    } else {
        worker::parallelism()?.min(store.config.projects.len())
    };
    if !store.observer() {
        worker::reconcile(&store)?;
    }
    let daemon = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    daemon.block_on(async move {
        let addr = ("127.0.0.1", store.config.bind_port);
        let listener = tokio::net::TcpListener::bind(addr).await?;
        if !store.observer() {
            if store.config.hagency.is_some() {
                note(&store, "matrix", "connecting");
                let copy = store.clone();
                thread::spawn(move || listen(&copy));
            }
            note(&store, "worker", "ready");
            for index in 0..workers {
                let copy = store.clone();
                thread::spawn(move || supervise(&copy, index));
            }
        }
        println!(
            "GitFab • http://{} • {:?}",
            listener.local_addr()?,
            store.config.mode
        );
        let app = module_router!()
            .with(App { store, operator })
            .with(BodyLimit::max(32 * 1024))
            .build();
        topcoat::serve(listener, app).await?;
        Ok(())
    })
}

fn app(cx: &Cx) -> Result<App> {
    let app = context::<App>(cx);
    check_origin(cx, app.store.config.bind_port)?;
    Ok(app.clone())
}
pub(crate) fn check_origin(cx: &Cx, port: u16) -> Result<()> {
    let host = headers(cx)
        .get("host")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let good = host == format!("127.0.0.1:{port}") || host == format!("localhost:{port}");
    if !good {
        return Err(forbidden().into());
    }
    if let Some(origin) = headers(cx).get("origin")
        && origin != format!("http://{host}").as_str()
    {
        return Err(forbidden().into());
    }
    Ok(())
}
fn authed(cx: &Cx) -> Result<App> {
    let app = operator_app(cx)?;
    if app.store.observer() {
        return Err(forbidden().into());
    }
    Ok(app)
}

fn operator_app(cx: &Cx) -> Result<App> {
    let app = app(cx)?;
    let token = headers(cx)
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "));
    if token != Some(app.operator.as_str()) {
        return Err(forbidden().into());
    }
    Ok(app)
}
fn query(cx: &Cx, key: &str) -> Option<String> {
    url::form_urlencoded::parse(uri(cx).query().unwrap_or_default().as_bytes())
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
}
fn param(cx: &Cx, key: &str) -> Result<String> {
    query(cx, key).ok_or_else(|| bad_request("missing parameter").into())
}

async fn perform<F>(f: F) -> Result<Json<Value>>
where
    F: FnOnce() -> anyhow::Result<Value> + Send + 'static,
{
    let result = tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| bad_request("服务繁忙，请重试"))?;
    match result {
        Ok(v) => Ok(Json(v)),
        Err(error) => {
            eprintln!("operation refused: {error}");
            Err(bad_request("请求被拒绝，请检查当前状态、输入和凭据").into())
        }
    }
}

#[page]
async fn dashboard(cx: &Cx) -> Result<impl View> {
    let app = app(cx)?;
    let primary = app.store.clone();
    let selected = query(cx, "run");
    let mode = match app.store.config.mode {
        crate::Mode::Rehearsal if app.store.observer() => "应用演示",
        crate::Mode::Rehearsal => "隔离演练",
        crate::Mode::Live if app.store.config.ui_only() => "仅 UI 提案",
        crate::Mode::Live => "真实接入",
    };
    Ok(view! {
      <!DOCTYPE html>
      <html lang="zh-CN">
        <head>
          <meta charset="utf-8">
          <meta name="viewport" content="width=device-width, initial-scale=1">
          <meta name="referrer" content="no-referrer">
          <title>"GitFab · 软件工坊"</title>
          <link rel="icon" href="data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 32 32'%3E%3Crect width='32' height='32' fill='%23354fc7' rx='7'/%3E%3Cpath d='M8 24L13 8H25M11 16h10' stroke='white' fill='none' stroke-width='4'/%3E%3C/svg%3E">
          <style>(Unescaped::new_unchecked(include_str!("../ui/app.css")))</style>
        </head>
        <body>
          <header>
             <div class="bar shell">
                <a class="logo" href="/"> <span class="mark" aria-hidden="true"></span> "GitFab"</a>
                <span class="mode">(mode)</span>
                <nav id="nav">
                  <button data-view="studio" class="active">"软件工坊"</button>
                  <button data-action="applications">"演示应用"</button>
                  <button data-view="agents">"Agent 与派工"</button>
                  <button data-view="monitor">"监控大屏"</button>
                  <button data-view="audit">"证据与账本"</button>
                  <button data-view="acceptance">"验收清单"</button>
                </nav>
                <button id="role" class="btn">"只读 · 登录"</button>
             </div>
          </header>
          <main class="shell">
            <div id="headline"></div>
            <div id="content" aria-live="polite">
                (live! {
                    // A first paint from the same durable state remains readable without JS.
                    let available=tokio::task::spawn_blocking(move||primary.runs()).await;
                    let rows=available.ok().and_then(std::result::Result::ok);
                    let failed=rows.is_none();
                    let rows=rows.unwrap_or_default();
                    let first=selected.and_then(|id|rows.iter().position(|r|r.id==id)).unwrap_or(0);
                    emit!{
                        <section class="panel slab initial">
                            <div class="kicker">"GITFAB　/　SNAPSHOT"</div>
                            if failed {
                                <h2>"无法读取任务快照"</h2>
                            } else if rows.is_empty() {
                                <h2>"准备发起第一条需求"</h2>
                            } else {
                                <h2>(rows[first].project.title.clone())</h2>
                                <p>(rows[first].input.request.clone())</p>
                                <pre>(rows[first].stage.title())" · Spec v"(rows[first].spec.revision)" · Open Token "(rows[first].tokens)</pre>
                                for row in rows.iter().take(20) {
                                    <div class="file">
                                      <a href=(format!("/?run={}",row.id))>(row.id.clone())</a>
                                      <b>(row.project.title.clone())</b>
                                      <small>(row.stage.title())</small>
                                    </div>
                                }
                            }
                            <noscript>"启用 JavaScript 以实时更新、操作任务和导出证据。"</noscript>
                        </section>
                    }
                })
            </div>
          </main>
          <dialog id="modal"></dialog>
          <div id="toast" role="status"></div>
          <script>(Unescaped::new_unchecked(include_str!("../ui/checklist.js")))</script>
          <script>(Unescaped::new_unchecked(include_str!("../ui/runtime.js")))</script>
          <script>(Unescaped::new_unchecked(include_str!("../ui/agents.js")))</script>
          <script>(Unescaped::new_unchecked(include_str!("../ui/modules.js")))</script>
          <script>(Unescaped::new_unchecked(include_str!("../ui/monitor-signals.js")))</script>
          <script>(Unescaped::new_unchecked(include_str!("../ui/monitor.js")))</script>
          <script>(Unescaped::new_unchecked(include_str!("../ui/app.js")))</script>
        </body>
      </html>
    })
}
#[derive(Default)]
struct DeliveryChecks {
    summary: Value,
    files: std::collections::BTreeMap<String, Vec<u8>>,
}

// Expose only the checks belonging to the selected revision. During a rework the last
// build can still belong to the previous round. Never pick the newest file by name.
fn delivery_checks(home: &Path, run: &Run) -> anyhow::Result<DeliveryChecks> {
    use anyhow::Context;
    use gitfab_events::canonical::sha256;
    let Some(build) = run.build.as_ref().filter(|_| run.order.is_some()) else {
        return Ok(DeliveryChecks::default());
    };
    let round = build
        .agent
        .as_ref()
        .and_then(|call| call.room.as_ref())
        .context("missing implementer receipt")?
        .round;
    let dir = home.join("artifacts").join(&run.id);
    let read = |name: &str, digest: &str| -> anyhow::Result<Vec<u8>> {
        let path = dir.join(name);
        let meta = path.symlink_metadata()?;
        ensure!(
            meta.is_file() && meta.len() <= 8_000_000,
            "invalid evidence"
        );
        let bytes = fs::read(path)?;
        ensure!(sha256(&bytes) == digest, "changed evidence");
        Ok(bytes)
    };
    let mut result = DeliveryChecks::default();
    let name = format!("tests-{round}.json");
    let bytes = read(&name, &build.report_digest)?;
    let report: Value = serde_json::from_slice(&bytes)?;
    result.files.insert(name, bytes);
    let gate = &report["agent_spec"];
    ensure!(
        gate["spec_digest"] == run.spec.digest
            && gate["sha"] == build.sha
            && gate["body_digest"] == sha256(run.spec.body.as_bytes())
            && gate["report"]["items"].is_array(),
        "different milestone"
    );
    if run.ui_order() {
        let name = format!("delivery-v{}.md", run.spec.revision);
        let body = read(
            &name,
            gate["body_digest"]
                .as_str()
                .context("missing Spec digest")?,
        )?;
        result.files.insert(name, body);
        for (name, field) in [
            (format!("proposal-{round}.json"), "proposal_digest"),
            (format!("changes-{round}.diff"), "diff_digest"),
        ] {
            let data = read(
                &name,
                report[field].as_str().context("missing proposal digest")?,
            )?;
            result.files.insert(name, data);
        }
    }
    result.summary = json!({"round":round,"version":gate["version"],"items":gate["report"]["items"],
              "manual_pending":gate["manual_pending"],"automatic_passed":gate["automatic_passed"]});
    Ok(result)
}

// A link from the timeline can refer to an earlier proposal. Never serve a loose
// replacement file for a proposal that was validated at a different revision.
fn proposal_file(store: &Store, current: &Run, file: &str) -> anyhow::Result<Vec<u8>> {
    let mut snapshot = current.clone();
    loop {
        if let Some(round) = snapshot
            .build
            .as_ref()
            .and_then(|b| b.agent.as_ref())
            .and_then(|a| a.room.as_ref())
            .map(|room| room.round)
            && [
                format!("tests-{round}.json"),
                format!("changes-{round}.diff"),
                format!("proposal-{round}.json"),
                format!("delivery-v{}.md", snapshot.spec.revision),
            ]
            .iter()
            .any(|name| name == file)
        {
            return delivery_checks(&store.home, &snapshot)?
                .files
                .remove(file)
                .ok_or_else(|| anyhow::anyhow!("unverified proposal"));
        }
        ensure!(
            snapshot.version > 1 && snapshot.build.is_some(),
            "unknown proposal"
        );
        snapshot = store.view_at(&current.id, snapshot.version - 1)?;
    }
}

#[route(GET "./apps")]
async fn applications(cx: &Cx) -> Result<Response> {
    app(cx)?;
    Ok(Response::builder()
        .header("Content-Type", "text/html; charset=utf-8")
        .header("Cache-Control", "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .header("Content-Security-Policy", "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src data:; form-action 'none'; frame-ancestors 'none'; base-uri 'none'")
        .body(Body::from(include_str!("../ui/apps/index.html")))?)
}

#[route(GET "./apps-file")]
async fn application_asset(cx: &Cx) -> Result<Response> {
    app(cx)?;
    let name = param(cx, "name")?;
    let content = match name.as_str() {
        "styles" => include_str!("../ui/apps/styles.css"),
        "workspace" => include_str!("../ui/apps/workspace.js"),
        "DEMO-01" => include_str!("../ui/apps/demo_01.js"),
        "DEMO-02" => include_str!("../ui/apps/demo_02.js"),
        "DEMO-03" => include_str!("../ui/apps/demo_03.js"),
        "DEMO-04" => include_str!("../ui/apps/demo_04.js"),
        "DEMO-05" => include_str!("../ui/apps/demo_05.js"),
        _ => return Err(not_found().into()),
    };
    let mime = if name == "styles" {
        "text/css; charset=utf-8"
    } else {
        "text/javascript; charset=utf-8"
    };
    Ok(Response::builder()
        .header("Content-Type", mime)
        .header("Cache-Control", "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .body(Body::from(content))?)
}

#[route(GET "./api/state")]
async fn state(cx: &Cx) -> Result<Json<Value>> {
    let store = app(cx)?.store;
    let selected = query(cx, "run");
    let monitor = query(cx, "monitor").as_deref() == Some("1");
    let revision = query(cx, "revision")
        .map(|s| s.parse::<u32>())
        .transpose()
        .map_err(|_| bad_request("bad revision"))?;
    perform(move||{
        let all=store.runs()?;
        let mut list=Vec::new();
        for r in &all{
            list.push(json!({"id":r.id,"project":r.project.id,"title":r.project.title,"stage":r.stage,"version":r.version,
                "status":r.stage.title(),"input":r.input.request.chars().take(100).collect::<String>(),"updated":r.updated_ms,
                "tokens":r.tokens,"pending":store.pending(&r.id)?,"mode":r.mode,"round":r.round,"ui":r.ui_order()}));
        }
        let id=selected.as_deref().or_else(||all.first().map(|r|r.id.as_str()));
        let detail=if let Some(id)=id{
            let mut s=store.snapshot(id)?;
            if let Some(version)=revision{
                s.run=store.view_at(id,version)?;
                s.events.truncate(version as usize);

            }
            Some(s)
        }else{None};
        let replay=revision.is_some() && monitor;
        let activity=detail.as_ref().filter(|_|monitor).map(|s|
            store.monitoring(s).unwrap_or_else(|_|json!({"verified":false,"records":[]})));
        let module_view=detail.as_ref().map(|s|store.module_view(s,revision.is_some(),activity.as_ref())
            .unwrap_or_else(|_|json!({"verified":false})));
        let nodes=if monitor {store.nodes(replay)}else{Value::Null};
        let fleet=detail.as_ref().filter(|_|monitor).map(|s|store.fleet_view(&s.run,replay)
            .unwrap_or_else(|_|json!({"verified":false})));
        if replay && let Some(s)=&detail{
            let r=&s.run;
            list=vec![json!({"id":r.id,"project":r.project.id,"title":r.project.title,
                "stage":r.stage,"version":r.version,"status":r.stage.title(),"mode":r.mode,
                "round":r.round,"ui":r.ui_order(),"updated":r.updated_ms,"tokens":r.tokens,
                "input":r.input.request.chars().take(100).collect::<String>()})];
        }
        let checks=detail.as_ref().filter(|_|!replay).map(|s|delivery_checks(&store.home,&s.run)
            .map_or_else(|_|json!({"unavailable":true}),|c|c.summary));
        // Board comments, pending work and delivery status belong to the current
        // projection and are not evidence for an earlier task revision.
        let selected=if replay{
            detail.as_ref().map(|s| {
                let mut events=s.events.clone();
                for event in &mut events {
                    if let Some(fields)=event.as_object_mut() {
                        fields.remove("thread");
                        fields.remove("comment");
                    }
                }
                json!({"run":s.run,"events":events})
            })
        } else {detail.as_ref().map(|s|json!(s))};
        let h=store.config.hagency.as_ref();
        Ok(json!({"fleet":fleet,"module_view":module_view,"activity":activity,"nodes":nodes,"projects":store.config.projects,"mode":store.config.mode,"owner":store.config.owner,"worker":if replay{None}else{store.setting("worker")?},
            "matrix":if h.is_some()&&!replay{store.setting("matrix")?}else{None},"coordinator":h.map(|c|&c.coordinator),
            "agents":store.config.agents(),"review_room":store.config.review_room(),"ui_only":store.config.ui_only(),"orders":crate::orders::briefs()?,
            "delivery_checks":checks,"showcase":store.observer(),
            "native_demo":store.config.mode==crate::Mode::Rehearsal && std::env::var("GITFAB_NATIVE_DEMO").as_deref()==Ok("1"),
            "space":h.and_then(|c|c.space.as_ref()),"hagency_project":h.map(|c| &c.project),
            "room":h.filter(|c| c.space.is_none()).map(|c|&c.room),"runs":list,"selected":selected,"now":crate::now_ms()}))
    }).await
}
#[route(POST "./api/agents/check")]
async fn check_agents(cx: &Cx) -> Result<Json<Value>> {
    let store = authed(cx)?.store;
    perform(move || {
        let mut bridge = Bridge::new(store)?;
        let result=bridge.check().and_then(|_| bridge.roster());
        Ok(match result {
            Ok(agents)=>json!({"ok":true,"agents":agents,"checked_ms":crate::now_ms()}),
            Err(err)=>json!({"ok":false,"reason":err.to_string().chars().take(180).collect::<String>(),"checked_ms":crate::now_ms()}),
        })
    }).await
}
#[route(GET "./api/acceptance")]
async fn acceptance(cx: &Cx) -> Result<Json<Value>> {
    let store = app(cx)?.store;
    perform(move || crate::checklist::snapshot(&store)).await
}
#[route(GET "./api/runtime")]
async fn runtime(cx: &Cx) -> Result<Json<Value>> {
    let store = app(cx)?.store;
    let id = param(cx, "run")?;
    perform(move || crate::runtime::inspect(&store, &id)).await
}

#[route(POST "./api/samples")]
async fn samples(cx: &Cx, Json(request): Json<crate::runtime::Example>) -> Result<Json<Value>> {
    let store = operator_app(cx)?.store;
    perform(move || crate::runtime::exercise(&store, &request)).await
}
#[route(POST "./api/acceptance")]
async fn annotation(
    cx: &Cx,
    Json(data): Json<crate::checklist::Annotation>,
) -> Result<Json<Value>> {
    let store = authed(cx)?.store;
    perform(move || crate::checklist::save(&store, &data)).await
}
#[route(POST "./api/login")]
async fn login(cx: &Cx) -> Result<Json<Value>> {
    let a = operator_app(cx)?;
    Ok(Json(json!({"owner":a.store.config.owner})))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    project: String,
    request: String,
    key: String,
}

#[route(POST "./api/tasks")]
async fn create(cx: &Cx, Json(data): Json<Create>) -> Result<Json<Value>> {
    let store = authed(cx)?.store;
    let root = format!(
        "web-{}",
        Uuid::parse_str(&data.key).map_err(|_| bad_request("request ID"))?
    );
    perform(move || {
        let r = store.submit(Intake {
            matrix: false,
            project: data.project,
            room: "workbench".into(),
            root,
            sender: store.config.owner.clone(),
            request: data.request.trim().to_string(),
        })?;
        Ok(json!({"id":r.id,"version":r.version}))
    })
    .await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    run: String,
    version: u32,
    key: String,
    action: Human,
}
#[route(POST "./api/decision")]
async fn decide(cx: &Cx, Json(data): Json<Change>) -> Result<Json<Value>> {
    let store = authed(cx)?.store;
    let key = format!(
        "web-{}",
        Uuid::parse_str(&data.key).map_err(|_| bad_request("request ID"))?
    );
    perform(move || {
        let run = store.run(&data.run)?;
        // A local operator credential cannot stand in for a Matrix approver.
        ensure!(
            !(run.input.matrix && matches!(data.action, Human::Decide { .. })),
            "confirm from the original room"
        );
        let r = store.apply(
            &run.id,
            data.version,
            &store.config.owner,
            &key,
            Action::Human(data.action),
        )?;
        Ok(json!({"id":r.id,"stage":r.stage,"version":r.version}))
    })
    .await
}

#[route(GET "./changes")]
async fn changes(cx: &Cx, upgrade: WebSocketUpgrade) -> Result<Response> {
    let mut rx = app(cx)?.store.changed.subscribe();
    upgrade.on_upgrade(move |mut socket| async move {
        let mut tick = tokio::time::interval(Duration::from_secs(18));
        loop {
            let notice = tokio::select! {
               val=socket.recv()=>{if val.is_none()||matches!(val,Some(Err(_))){break}continue},
               ok=rx.changed()=>{if ok.is_err(){break} "changed"},
               _=tick.tick()=>"refresh",
            };
            if socket.send(Message::text(notice)).await.is_err() {
                break;
            }
        }
    })
}

fn allowed(name: &str) -> bool {
    name.len() < 130
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
        && [".json", ".diff", ".md", ".sh", ".tar.gz", ".sha256", ".sig"]
            .iter()
            .any(|s| name.ends_with(s))
}
fn artifacts(path: &Path) -> anyhow::Result<Vec<String>> {
    let mut files = vec![];
    if path.exists() {
        for e in fs::read_dir(path)? {
            let e = e?;
            let n = e.file_name().to_string_lossy().into_owned();
            if e.file_type()?.is_file() && allowed(&n) {
                files.push(n);
            }
        }
    }
    files.sort();
    Ok(files)
}
// Resolve the matching record before verifying it with the index and archive.
fn stored_observations(
    store: &Store,
    id: &str,
    revision: u32,
    handoff: &Value,
) -> anyhow::Result<Value> {
    let Some(value) = store.setting(&format!("{id}-v{revision}-anchors"))? else {
        return Ok(Value::Null);
    };
    let observations: Value = serde_json::from_str(&value)?;
    ensure!(
        observations["run"] == id
            && observations["revision"] == revision
            && observations["attachment"] == handoff["attachment"],
        "wrong observation"
    );
    Ok(observations)
}
#[route(GET "./api/evidence")]
async fn evidence(cx: &Cx) -> Result<Json<Value>> {
    let store = app(cx)?.store;
    let id = param(cx, "run")?;
    perform(move || {
        let (ledger, events, context) = store.verify(&id)?;
        let dir = store.home.join("artifacts").join(&id);
        let files = artifacts(&dir)?;
        let synced = store.git_matches(&id, &events, &context)?;
        let snap = store.snapshot(&id)?;
        let ready = matches!(
            snap.run.stage,
            crate::domain::Stage::Complete | crate::domain::Stage::RolledBack
        ) && snap.pending == 0
            && synced;
        let handoff=crate::handoff::readback(&store,&id,snap.run.version)?;
        let mut provenance=Value::Null;
        let mut anchors=Value::Null;
        let verify=||->anyhow::Result<(Value,Value,Value)> {
            let (verified, observation)=if let Some(ref item)=handoff{
                let archive=crate::bundle::archive(&store,&id)?;
                let observed=stored_observations(&store,&id,snap.run.version,item)?;
                let record=(!observed.is_null()).then_some(&observed);
                let (report,_)=crate::handoff::verified_contents(&item["index"],&store.home.join("keys"),&archive,record)?;
                ensure!(report["run"]==id && item["index"]["revision"]==snap.run.version,"different run revision");
                (report,observed)
            }else { (crate::bundle::inspect(&store,&id)?, Value::Null) };
            let bytes=crate::bundle::bytes(&dir.join(format!("tests-{}.json",snap.run.round)))?;
            ensure!(snap.run.build.as_ref().is_some_and(|b| b.report_digest==gitfab_events::canonical::sha256(&bytes)),"test report changed");
            let t:Value=serde_json::from_slice(&bytes)?;
            let source=json!({"engine":t["runner"],"image_platform":t["image_platform"],"rustc":t["rustc"],
                   "cargo_packages":t["cargo"]["packages"].as_array().map(Vec::len),
                   "dependencies":t["cargo"]["relationships"].as_array().map(Vec::len),
                   "unknown":t["cargo"]["noassertion"],"command":t["command"]});
            Ok((verified,observation,source))
        };
        let bundle = if ready {
            match verify() {
                Ok((v,a,p)) => { anchors=a;provenance=p;v },
                Err(e) => {
                    eprintln!("bundle failed verification for {id}: {e}");
                    json!({"ok":false})
                }
            }
        } else {
            Value::Null
        };
        Ok(
            json!({"ledger":ledger,"files":files,"verified":true,"git_synced":synced,"run":id,
            "event_count":events.lines().count(),"bundle":bundle,"handoff":handoff,"observation":anchors,"provenance":provenance}),
        )
    })
    .await
}
#[route(GET "./api/bundle")]
async fn bundle_download(cx: &Cx) -> Result<Response> {
    let store = app(cx)?.store;
    let id = param(cx, "run")?;
    let run = id.clone();
    let revision = query(cx, "revision")
        .map(|s| s.parse::<u32>())
        .transpose()
        .map_err(|_| bad_request("bad revision"))?;
    let bytes = tokio::task::spawn_blocking(move || match revision {
        Some(v) => crate::handoff::download(&store, &run, v),
        None => crate::bundle::archive(&store, &run),
    })
    .await
    .map_err(|_| not_found())?
    .map_err(|_| bad_request("archive incomplete"))?;
    Ok(Response::builder()
        .header("Cache-Control", "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .header(
            "Content-Disposition",
            format!(r#"attachment; filename="{id}.tar.gz""#),
        )
        .header("Content-Type", "application/gzip")
        .body(Body::from(bytes))?)
}

#[route(GET "./api/search")]
async fn search(cx: &Cx) -> Result<Json<Value>> {
    let store = app(cx)?.store;
    let id = param(cx, "run")?;
    let module = query(cx, "module");
    let spec = query(cx, "spec");
    let contributor = query(cx, "contributor");
    perform(move||Ok(json!({"records":store.search(&id,module.as_deref(),spec.as_deref(),contributor.as_deref())?}))).await
}

#[route(GET "./api/artifact")]
async fn artifact(cx: &Cx) -> Result<Response> {
    let store = app(cx)?.store;
    let id = param(cx, "run")?;
    let name = param(cx, "name")?;
    let file = name.clone();
    let data = tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<u8>> {
        let r = store.run(&id)?;
        if r.ui_order()
            && ["changes-", "proposal-", "delivery-v", "tests-"]
                .iter()
                .any(|p| file.starts_with(p))
        {
            return proposal_file(&store, &r, &file);
        }
        let path = match file.as_str() {
            "handoff.json" | "matrix-anchors.json" => {
                let item = crate::handoff::readback(&store, &id, r.version)?
                    .ok_or_else(|| anyhow::anyhow!("missing handoff"))?;
                let observation = (file == "matrix-anchors.json")
                    .then(|| stored_observations(&store, &id, r.version, &item))
                    .transpose()?;
                ensure!(
                    !observation.as_ref().is_some_and(Value::is_null),
                    "no observation"
                );
                crate::handoff::checked_download(
                    &store,
                    &id,
                    r.version,
                    &item["index"],
                    observation.as_ref(),
                )?;
                let result = observation.as_ref().unwrap_or(&item["index"]);
                return Ok(serde_json::to_vec_pretty(result)?);
            }
            "workshop.pub" | "runner.pub" => store.home.join("keys").join(&file),
            "events.jsonl" | "context.jsonl" => store.home.join("memory").join(r.id).join(&file),
            s if allowed(s) => store.home.join("artifacts").join(r.id).join(s),
            _ => anyhow::bail!("unknown artifact"),
        };
        let meta = path.symlink_metadata()?;
        ensure!(
            meta.is_file() && meta.len() < 64 * 1024 * 1024,
            "unsupported artifact"
        );
        Ok(fs::read(path)?)
    })
    .await
    .map_err(|_| not_found())?
    .map_err(|_| not_found())?;
    let mut builder = Response::builder()
        .header("Cache-Control", "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .header("Content-Security-Policy", "default-src 'none'; sandbox");
    if name.ends_with(".tar.gz")
        || Path::new(&name)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("sh"))
        || query(cx, "download").is_some()
    {
        builder = builder
            .header(
                "Content-Disposition",
                format!("attachment; filename=\"{name}\""),
            )
            .header("Content-Type", "application/octet-stream");
    } else {
        builder = builder.header("Content-Type", "text/plain; charset=utf-8");
    }
    Ok(builder.body(Body::from(data))?)
}
