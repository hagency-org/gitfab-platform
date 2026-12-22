//! Native Topcoat portal for five independently verified deployments. Only local
//! clients (or an authenticated SSH tunnel ending at loopback) can reach this service.
use clap::Parser;
use gitfab_platform::delivery::Delivery;
use serde_json::{Value, json};
use std::{net::SocketAddrV4, path::PathBuf, sync::Arc};
use topcoat::{
    Result,
    context::{Cx, context},
    router::{
        Body, BodyLimit, content::Json, error::forbidden, module_router, request::headers,
        response::Response, route,
    },
};

#[derive(Parser)]
struct Args {
    #[arg(long)]
    home: PathBuf,
    #[arg(long)]
    worker: SocketAddrV4,
    #[arg(long, default_value_t = 17912)]
    port: u16,
}

#[derive(Clone)]
struct Portal {
    service: Arc<Delivery>,
    host: String,
}

fn authorized(cx: &Cx, api: bool) -> Result<(Portal, String)> {
    let portal = context::<Portal>(cx);
    let get = |name: &str| {
        headers(cx)
            .get(name)
            .and_then(|h| h.to_str().ok())
            .unwrap_or("")
    };
    let tab = get("x-gitfab-tab");
    if get("host") != portal.host
        || !matches!(get("sec-fetch-site"), "" | "none" | "same-origin")
        || (api
            && (get("origin") != format!("http://{}", portal.host)
                || get("content-type") != "application/json"
                || tab.len() != 36
                || uuid::Uuid::parse_str(tab).is_err()))
    {
        return Err(forbidden().into());
    }
    Ok((portal.clone(), tab.to_owned()))
}

fn response(mime: &str, body: impl Into<Body>) -> Result<Response> {
    Ok(Response::builder()
        .header("Content-Type",mime)
        .header("Cache-Control","no-store")
        .header("X-Content-Type-Options","nosniff")
        .header("Cross-Origin-Resource-Policy","same-origin")
        .header("Cross-Origin-Opener-Policy","same-origin")
        .header("Referrer-Policy","no-referrer")
        .header("Content-Security-Policy","default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src data:; form-action 'none'; frame-ancestors 'none'; base-uri 'none'")
        .body(body.into())?)
}
#[route(GET)]
async fn index(cx: &Cx) -> Result<Response> {
    authorized(cx, false)?;
    response(
        "text/html; charset=utf-8",
        include_str!("../../ui/delivery/index.html"),
    )
}
#[route(GET "./delivery.css")]
async fn style(cx: &Cx) -> Result<Response> {
    authorized(cx, false)?;
    response(
        "text/css; charset=utf-8",
        include_str!("../../ui/delivery/delivery.css"),
    )
}
#[route(GET "./delivery.js")]
async fn script(cx: &Cx) -> Result<Response> {
    authorized(cx, false)?;
    response(
        "text/javascript; charset=utf-8",
        include_str!("../../ui/delivery/delivery.js"),
    )
}
#[route(POST "./api/delivery")]
async fn delivery(cx: &Cx, Json(data): Json<Value>) -> Result<Response> {
    let (portal, tab) = authorized(cx, true)?;
    let result = portal.service.post(&tab, data).await.unwrap_or_else(|_| {
        json!({
            "ok":false,"error":"请求未完成。请核对运行版本和输入，临时清单过期后可重新开始。"
        })
    });
    response("application/json", result.to_string())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let service = Arc::new(Delivery::open(&args.home.canonicalize()?, args.worker)?);
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", args.port)).await?;
    let host = listener.local_addr()?.to_string();
    let app = module_router!()
        .with(Portal { service, host })
        .with(BodyLimit::max(12000))
        .build();
    topcoat::serve(listener, app).await?;
    Ok(())
}
