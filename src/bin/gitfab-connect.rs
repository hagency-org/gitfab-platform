//! Local-only Topcoat front end for a trusted, operator-installed workspace controller.
//! The controller is a fixed script. Browser data is JSON on stdin, never arguments.
use anyhow::ensure;
use clap::Parser;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{fs, path::PathBuf, process::Stdio, sync::Arc, time::Duration};
use tokio::{io::AsyncWriteExt, process::Command, sync::Mutex, time::timeout};
use topcoat::{
    Result,
    context::{Cx, context},
    router::{
        Body, BodyLimit,
        content::Json,
        error::{bad_request, forbidden},
        module_router,
        request::headers,
        response::Response,
        route,
    },
};

#[derive(Parser)]
struct Args {
    #[arg(long)]
    controller: PathBuf,
    #[arg(long)]
    key_file: PathBuf,
    #[arg(long, default_value_t = 17908)]
    port: u16,
}

#[derive(Clone)]
struct Portal {
    controller: PathBuf,
    host: String,
    bearer: String,
    busy: Arc<Mutex<()>>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Role {
    Owner,
    Coordinator,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    State,
    Start {
        role: Role,
    },
    Poll {
        role: Role,
    },
    Cancel {
        role: Role,
    },
    Forget {
        role: Role,
    },
    Spaces,
    Team {
        space: String,
        project: String,
    },
    Enable {
        space: String,
        project: String,
        implementer: String,
        reviewer: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        review_room: Option<String>,
    },
    Stop {
        space: String,
    },
}

fn authorized(cx: &Cx, write: bool) -> Result<Portal> {
    let portal = context::<Portal>(cx);
    let value = |name: &str| {
        headers(cx)
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
    };
    if value("host") != portal.host
        || (write
            && (value("origin") != format!("http://{}", portal.host)
                || value("authorization") != portal.bearer
                || value("x-gitfab-setup") != "1"))
    {
        return Err(forbidden().into());
    }
    Ok(portal.clone())
}

fn response(mime: &str, body: impl Into<Body>) -> Result<Response> {
    Ok(Response::builder()
        .header("Content-Type",mime)
        .header("Cache-Control","no-store")
        .header("Referrer-Policy","no-referrer")
        .header("X-Content-Type-Options","nosniff")
        .header("Content-Security-Policy","default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src data:; form-action 'none'; frame-ancestors 'none'; base-uri 'none'")
        .body(body.into())?)
}

#[route(GET)]
async fn index(cx: &Cx) -> Result<Response> {
    authorized(cx, false)?;
    response(
        "text/html; charset=utf-8",
        include_str!("../../ui/connect/index.html"),
    )
}
#[route(GET "./connect.js")]
async fn script(cx: &Cx) -> Result<Response> {
    authorized(cx, false)?;
    response(
        "text/javascript; charset=utf-8",
        include_str!("../../ui/connect/connect.js"),
    )
}
#[route(GET "./connect.css")]
async fn style(cx: &Cx) -> Result<Response> {
    authorized(cx, false)?;
    response(
        "text/css; charset=utf-8",
        include_str!("../../ui/connect/connect.css"),
    )
}

#[route(GET "./orders.json")]
async fn orders(cx: &Cx) -> Result<Response> {
    authorized(cx, false)?;
    response("application/json", include_str!("../../ui/orders.json"))
}

async fn invoke(portal: &Portal, action: &Action) -> anyhow::Result<Value> {
    let mut process = Command::new("/usr/bin/python3")
        .args(["-I", "-B"])
        .arg(&portal.controller)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let mut input = process
        .stdin
        .take()
        .ok_or_else(|| anyhow::anyhow!("stdin unavailable"))?;
    input.write_all(&serde_json::to_vec(action)?).await?;
    drop(input);
    let out = process.wait_with_output().await?;
    ensure!(
        out.status.success() && out.stdout.len() <= 512 * 1024,
        "controller response"
    );
    let value: Value = serde_json::from_slice(&out.stdout)?;
    ensure!(value["ok"].is_boolean(), "invalid reply");
    Ok(value)
}

#[route(POST "./api/connect")]
async fn connect(cx: &Cx, Json(action): Json<Action>) -> Result<Response> {
    let portal = authorized(cx, true)?;
    let _guard = portal
        .busy
        .try_lock()
        .map_err(|_| bad_request("operation in progress"))?;
    let result = match timeout(Duration::from_secs(200), invoke(&portal, &action)).await {
        Ok(Ok(reply)) => reply,
        _ => json!({"ok":false,"error":"配置服务暂时不可用，请刷新并检查 mini 上的连接。"}),
    };
    response("application/json", result.to_string())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let key = fs::read_to_string(&args.key_file)?;
    let key = key.trim();
    ensure!(
        key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit()),
        "expected a private 32-byte hex key"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = fs::symlink_metadata(&args.key_file)?;
        #[allow(
            clippy::verbose_bit_mask,
            reason = "keep Unix group and other mode bits in octal"
        )]
        let private = meta.permissions().mode() & 0o077 == 0;
        ensure!(meta.is_file() && private, "expected private key file");
    }
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", args.port)).await?;
    let portal = Portal {
        controller: args.controller.canonicalize()?,
        host: listener.local_addr()?.to_string(),
        bearer: format!("Bearer {key}"),
        busy: Arc::default(),
    };
    let app = module_router!()
        .with(portal)
        .with(BodyLimit::max(8192))
        .build();
    topcoat::serve(listener, app).await?;
    Ok(())
}
