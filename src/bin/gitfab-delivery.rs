//! Native Topcoat portal for five independently verified deployments. Only local
//! clients (or an authenticated SSH tunnel ending at loopback) can reach this service.
use clap::Parser;
use gitfab_platform::{delivery::Delivery, observatory};
use serde_json::{Value, json};
use std::{net::SocketAddrV4, path::PathBuf, sync::Arc};
use topcoat::{
    Result,
    context::{Cx, context},
    router::{
        Body, BodyLimit,
        content::Json,
        error::{forbidden, not_found},
        module_router,
        request::{headers, uri},
        response::Response,
        route,
    },
};

#[derive(Parser)]
struct Args {
    #[arg(long)]
    home: PathBuf,
    #[arg(long)]
    worker: Option<SocketAddrV4>,
    /// Read signed task history from the matching live Space. No keys or dispatch.
    #[arg(long, requires = "worker")]
    coordinator_home: Option<PathBuf>,
    /// Inspect a verified private case and append it to the local release history. No sockets.
    #[arg(long,conflicts_with_all=["worker","plan"])]
    accept: Option<PathBuf>,
    /// Print a verified, non-secret worker deployment summary. No sockets.
    #[arg(long, conflicts_with = "worker")]
    plan: bool,
    /// Collect delivery references and, only for DEMO-05, the signed data for its approved sources.
    #[arg(long, conflicts_with_all=["accept","worker","plan"])]
    materialize: Option<PathBuf>,
    /// Offline private report from the five verified initial deliveries. No sockets.
    #[arg(long,conflicts_with_all=["accept","worker","plan","materialize"])]
    timings: bool,
    /// Read one Space access summary from stdin and sign it locally. No sockets.
    #[arg(long,value_name="PRIVATE_KEY",conflicts_with_all=["worker","accept","plan","timings","materialize"])]
    record_access: Option<PathBuf>,
    #[arg(long, default_value_t = 17912)]
    port: u16,
}

#[derive(Clone)]
struct Portal {
    service: Option<Arc<Delivery>>,
    home: PathBuf,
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
fn studio_page(workshop: bool) -> String {
    let link = if workshop {
        r#"<a href="/">软件工坊</a>"#
    } else {
        ""
    };
    include_str!("../../ui/observatory/index.html").replace("<!--workshop-link-->", link)
}

fn workshop_page(show_monitor: bool) -> String {
    let (html, section) = if show_monitor {
        (include_str!("../../ui/delivery/monitor.html"), "monitor")
    } else {
        (include_str!("../../ui/delivery/index.html"), "delivery")
    };
    let header = include_str!("../../ui/delivery/header.html").replace(
        &format!(r#"data-section="{section}""#),
        r#"aria-current="page""#,
    );
    html.replace("<!--workshop-header-->", &header)
}

#[route(GET)]
async fn index(cx: &Cx) -> Result<Response> {
    if authorized(cx, false)?.0.service.is_none() {
        return response("text/html; charset=utf-8", studio_page(false));
    }
    response("text/html; charset=utf-8", workshop_page(false))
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
        concat!(
            include_str!("../../ui/delivery/shared.js"),
            "\n",
            include_str!("../../ui/delivery/delivery.js")
        ),
    )
}
#[route(POST "./api/delivery")]
async fn delivery(cx: &Cx, Json(data): Json<Value>) -> Result<Response> {
    let (portal, tab) = authorized(cx, true)?;
    let result = portal
        .service
        .ok_or_else(forbidden)?
        .post(&tab, data)
        .await
        .unwrap_or_else(|_| {
            json!({
                "ok":false,"error":"请求未完成。请核对运行版本和输入，临时清单过期后可重新开始。"
            })
        });
    response("application/json", result.to_string())
}

fn workshop(cx: &Cx) -> Result<Arc<Delivery>> {
    authorized(cx, false)?
        .0
        .service
        .ok_or_else(|| not_found().into())
}

#[route(GET "./monitor")]
async fn monitor(cx: &Cx) -> Result<Response> {
    workshop(cx)?;
    response("text/html; charset=utf-8", workshop_page(true))
}

#[route(GET "./signals.js")]
async fn signals_js(cx: &Cx) -> Result<Response> {
    workshop(cx)?;
    response(
        "text/javascript; charset=utf-8",
        include_str!("../../ui/monitor-signals.js"),
    )
}

#[route(GET "./monitor.js")]
async fn monitor_js(cx: &Cx) -> Result<Response> {
    workshop(cx)?;
    response(
        "text/javascript; charset=utf-8",
        concat!(
            include_str!("../../ui/delivery/shared.js"),
            "\n",
            include_str!("../../ui/delivery/monitor.js")
        ),
    )
}

#[route(GET "./monitor.css")]
async fn monitor_css(cx: &Cx) -> Result<Response> {
    workshop(cx)?;
    response(
        "text/css; charset=utf-8",
        include_str!("../../ui/delivery/monitor.css"),
    )
}

#[route(POST "./api/monitor")]
async fn read_monitor(cx: &Cx, Json(data): Json<Value>) -> Result<Response> {
    let (portal, _) = authorized(cx, true)?;
    let service = portal.service.ok_or_else(forbidden)?;
    let result = tokio::task::spawn_blocking(move || service.monitor(data))
        .await?
        .unwrap_or_else(|_| json!({"ok":false,"error":"任务记录未能核验，请检查项目和工作空间。"}));
    response("application/json", result.to_string())
}

#[route(GET "./insights")]
async fn studio(cx: &Cx) -> Result<Response> {
    let (portal, _) = authorized(cx, false)?;
    response(
        "text/html; charset=utf-8",
        studio_page(portal.service.is_some()),
    )
}

#[route(GET "./studio.js")]
async fn studio_js(cx: &Cx) -> Result<Response> {
    authorized(cx, false)?;
    response(
        "text/javascript; charset=utf-8",
        include_str!("../../ui/observatory/studio.js"),
    )
}

#[route(GET "./studio.css")]
async fn studio_css(cx: &Cx) -> Result<Response> {
    authorized(cx, false)?;
    response(
        "text/css; charset=utf-8",
        include_str!("../../ui/observatory/studio.css"),
    )
}

#[route(GET "./charts.js")]
async fn charts_js(cx: &Cx) -> Result<Response> {
    authorized(cx, false)?;
    response(
        "text/javascript; charset=utf-8",
        include_str!("../../ui/observatory/charts.js"),
    )
}

#[route(GET "./charts.css")]
async fn charts_css(cx: &Cx) -> Result<Response> {
    authorized(cx, false)?;
    response(
        "text/css; charset=utf-8",
        include_str!("../../ui/observatory/charts.css"),
    )
}

#[route(POST "./api/insights")]
async fn operations(cx: &Cx, Json(data): Json<Value>) -> Result<Response> {
    let (portal, tab) = authorized(cx, true)?;
    let result=tokio::task::spawn_blocking(move||observatory::post(&portal.home,&tab,data))
        .await?.unwrap_or_else(|_|json!({"ok":false,"error":"快照、草稿或发布版本已变化。请重新载入并核对来源与版本。"}));
    response("application/json", result.to_string())
}

#[route(GET "./published")]
async fn published(cx: &Cx) -> Result<Response> {
    let (portal, _) = authorized(cx, false)?;
    let value = url::form_urlencoded::parse(uri(cx).query().unwrap_or_default().as_bytes())
        .find(|(k, _)| k == "v")
        .map_or_else(|| "latest".to_owned(), |(_, v)| v.into_owned());
    let page = tokio::task::spawn_blocking(move || observatory::published(&portal.home, &value))
        .await?
        .map_err(|_| not_found())?;
    // The generated page embeds exact hashes for its immutable inline script and stylesheet.
    Ok(Response::builder()
        .header("Content-Type", "text/html; charset=utf-8")
        .header("Cache-Control", "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .header("Cross-Origin-Resource-Policy", "same-origin")
        .header("Cross-Origin-Opener-Policy", "same-origin")
        .header("Referrer-Policy", "no-referrer")
        .header(
            "Content-Security-Policy",
            "frame-ancestors 'none'; base-uri 'none'; form-action 'none'",
        )
        .body(page.into())?)
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let home = args.home.canonicalize()?;
    if let Some(key) = args.record_access {
        println!(
            "{}",
            gitfab_platform::delivery::record_access(&home, &key, std::io::stdin().lock())?
        );
        return Ok(());
    }
    if let Some(dir) = args.accept {
        println!("{}", gitfab_platform::delivery::accept(&home, &dir)?);
        return Ok(());
    }
    if let Some(output) = args.materialize {
        println!(
            "{}",
            gitfab_platform::delivery::materialize(&home, &output)?
        );
        return Ok(());
    }
    if args.timings {
        println!("{}", gitfab_platform::delivery::timings_report(&home)?);
        return Ok(());
    }
    if args.plan {
        println!("{}", gitfab_platform::delivery::plan(&home)?);
        return Ok(());
    }
    let service = args
        .worker
        .map(|worker| {
            let service = Delivery::open(&home, worker)?;
            match args.coordinator_home.as_deref() {
                Some(profile) => service.with_monitor(&home, profile),
                None => Ok(service),
            }
            .map(Arc::new)
        })
        .transpose()?;
    if service.is_none() {
        observatory::current(&home)?;
    }
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", args.port)).await?;
    let host = listener.local_addr()?.to_string();
    let app = module_router!()
        .with(Portal {
            service,
            home,
            host,
        })
        .with(BodyLimit::max(12000))
        .build();
    topcoat::serve(listener, app).await?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;

    // @spec: workspace/navigation
    #[test]
    fn the_two_entry_points_follow_the_installed_services() {
        assert!(!studio_page(false).contains("软件工坊</a>"));
        assert!(studio_page(true).contains(r#"<a href="/">软件工坊</a>"#));
        for monitoring in [true, false] {
            let html = workshop_page(monitoring);
            assert!(html.contains(r#"<a href="/insights">开源运营</a>"#));
            assert!(html.contains(r#"<span aria-current="page">软件工坊</span>"#));
            assert!(html.contains(r#"href="/" id="deliveryLink""#));
            assert!(html.contains(r#"href="/monitor" id="monitorLink""#));
            let active = if monitoring {
                "monitorLink"
            } else {
                "deliveryLink"
            };
            assert!(html.contains(&format!(r#"id="{active}" aria-current="page""#)));
            assert!(!html.contains("<!--workshop-header-->"));
        }
        let html = workshop_page(false);
        for pane in ["app", "spec", "proof"] {
            assert!(html.contains(&format!(r#"data-pane="{pane}""#)));
        }
        assert!(
            Args::try_parse_from(["portal", "--home", "/", "--coordinator-home", "/x"]).is_err()
        );
    }
}
