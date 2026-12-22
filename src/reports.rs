//! Offline, read-only Topcoat endpoint for the original links in completed Matrix tasks.
//! All files are verified and pinned in memory before binding the socket.
use crate::{Mode, bundle, domain::Run, handoff, web::check_origin};
use anyhow::{Context, ensure};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};
use topcoat::{
    Result,
    context::{Cx, context},
    router::{
        Body, BodyLimit,
        error::{bad_request, not_found},
        module_router, page,
        request::uri,
        response::Response,
        route,
    },
    view::{Unescaped, View, view},
};

struct Report {
    run: Run,
    board: String,
    blackbox: u64,
    pairs: usize,
    tests: Vec<u8>,
    archive: Option<Vec<u8>>,
    digest: String,
}

#[derive(Clone)]
struct Library {
    port: u16,
    reports: Arc<BTreeMap<String, Arc<Report>>>,
}

fn port_for(url: &str, path: &str) -> anyhow::Result<u16> {
    let port = url::Url::parse(url)?
        .port()
        .context("missing report port")?;
    ensure!(
        port >= 1024 && url == format!("http://127.0.0.1:{port}{path}"),
        "expected the original loopback report URL"
    );
    Ok(port)
}

fn load(dir: &Path, keys: &Path, with_bundles: bool) -> anyhow::Result<(u16, Report)> {
    let index: Value = serde_json::from_slice(&bundle::bytes(&dir.join("handoff.json"))?)?;
    let anchors = serde_json::from_slice(&bundle::bytes(&dir.join("matrix-anchors.json"))?)?;
    handoff::validate_anchors(&anchors, &index, keys)?;
    let data = bundle::bytes(&dir.join("delivery.tar.gz"))?;
    let (summary, mut files) = handoff::verified_contents(&index, keys, &data)?;
    let mut task: Value = serde_json::from_slice(files.get("task.json").context("missing task")?)?;
    let run: Run = serde_json::from_value(task["run"].take())?;
    let id = &run.id;
    ensure!(
        id.len() == 23 && id.starts_with("gf-") && id[3..].bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid task ID"
    );
    let build = run.build.as_ref().context("missing build")?;
    let release = run.release.as_ref().context("missing release")?;
    let name = format!("tests-{}.json", run.round);
    let port = port_for(
        &build.report,
        &format!("/api/artifact?run={id}&name={name}"),
    )?;
    let origin = format!("http://127.0.0.1:{port}");
    ensure!(
        index["tests"] == build.report
            && index["pr"] == build.pr
            && index["release"] == release.url
            && index["revision"] == run.version
            && index["spec"] == run.spec.digest
            && index["audit"] == format!("{origin}/?view=audit&run={id}")
            && index["download"]
                == format!("{origin}/api/bundle?run={id}&revision={}", run.version),
        "links differ from the signed task"
    );
    let tests = files.remove(&name).context("missing tests")?;
    ensure!(
        bundle::bytes(&dir.join("test-report.json"))? == tests,
        "test report differs from signed bytes"
    );
    let board = summary["board_id"]
        .as_str()
        .context("missing board item")?
        .to_string();
    let digest = index["bundle_digest"]
        .as_str()
        .context("missing archive digest")?
        .to_string();
    let blackbox = summary["blackbox"].as_u64().context("missing case count")?;
    let pairs = anchors["events"]
        .as_array()
        .context("missing room events")?
        .len();
    Ok((
        port,
        Report {
            run,
            board,
            blackbox,
            pairs,
            tests,
            archive: with_bundles.then_some(data),
            digest,
        },
    ))
}

impl Library {
    fn open(keys: &Path, cases: &[PathBuf], with_bundles: bool) -> anyhow::Result<Self> {
        let mut reports = BTreeMap::new();
        let mut port = None;
        let mut retained = 0;
        for dir in cases {
            let (p, report) = load(dir, keys, with_bundles)
                .with_context(|| format!("could not verify {}", dir.display()))?;
            ensure!(
                port.is_none_or(|previous| previous == p),
                "cases use different ports"
            );
            port = Some(p);
            retained += report.tests.len() + report.archive.as_ref().map_or(0, Vec::len);
            ensure!(
                retained <= 256 * 1024 * 1024,
                "select a smaller set of cases"
            );
            ensure!(
                reports
                    .insert(report.run.id.clone(), Arc::new(report))
                    .is_none(),
                "duplicate task"
            );
        }
        Ok(Self {
            port: port.context("no cases selected")?,
            reports: Arc::new(reports),
        })
    }
}

/// Verify all inputs, then start a loopback-only reader. This never opens a live store.
///
/// # Errors
/// Returns an error if any case or link fails verification, or the original port is unavailable.
pub fn serve(keys: &Path, cases: &[PathBuf], with_bundles: bool) -> anyhow::Result<()> {
    let library = Library::open(keys, cases, with_bundles)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async move {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", library.port)).await?;
        println!(
            "GitFab · {} verified reports · http://{}",
            library.reports.len(),
            listener.local_addr()?
        );
        let app = module_router!()
            .with(library)
            .with(BodyLimit::max(1024))
            .build();
        topcoat::serve(listener, app).await?;
        Ok(())
    })
}

fn request(cx: &Cx, allowed: &[&str]) -> Result<(Library, BTreeMap<String, String>)> {
    let lib = context::<Library>(cx);
    check_origin(cx, lib.port)?;
    let mut args = BTreeMap::new();
    for (key, value) in url::form_urlencoded::parse(uri(cx).query().unwrap_or_default().as_bytes())
    {
        if !allowed.contains(&key.as_ref())
            || args.insert(key.into_owned(), value.into_owned()).is_some()
        {
            return Err(bad_request("invalid query").into());
        }
    }
    Ok((lib.clone(), args))
}

fn file(cx: &Cx, bundle: bool) -> Result<Response> {
    let key = if bundle { "revision" } else { "name" };
    let (lib, args) = request(cx, &["run", key])?;
    let report = args
        .get("run")
        .and_then(|id| lib.reports.get(id))
        .ok_or_else(not_found)?;
    let mut response = Response::builder()
        .header("Cache-Control", "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .header("Content-Security-Policy", "default-src 'none'; sandbox")
        .header("Cross-Origin-Resource-Policy", "same-origin");
    let bytes = if bundle {
        if args.get(key) != Some(&report.run.version.to_string()) {
            return Err(not_found().into());
        }
        response = response.header("Content-Type", "application/gzip").header(
            "Content-Disposition",
            format!(
                "attachment; filename=\"{}-v{}.tar.gz\"",
                report.run.id, report.run.version
            ),
        );
        report.archive.as_ref().ok_or_else(not_found)?
    } else {
        if args.get(key) != Some(&format!("tests-{}.json", report.run.round)) {
            return Err(not_found().into());
        }
        response = response.header("Content-Type", "application/json; charset=utf-8");
        &report.tests
    };
    Ok(response.body(Body::from(bytes.clone()))?)
}

#[route(GET "./api/artifact")]
async fn artifact(cx: &Cx) -> Result<Response> {
    file(cx, false)
}

#[route(GET "./api/bundle")]
async fn archive(cx: &Cx) -> Result<Response> {
    file(cx, true)
}

fn external(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|target| {
        target.scheme() == "https"
            && target.username().is_empty()
            && target.password().is_none()
            && target.port().is_none()
            && matches!(target.host_str(), Some("github.com" | "gitcode.com"))
    })
}

#[page]
async fn report_page(cx: &Cx) -> Result<impl View> {
    let (lib, query) = request(cx, &["run", "view"])?;
    let selected = query.get("run");
    let single = selected.is_some();
    if query.get("view").is_some_and(|v| v != "audit")
        || selected.is_some_and(|id| !lib.reports.contains_key(id))
    {
        return Err(not_found().into());
    }
    let mut entries: Vec<_> = lib
        .reports
        .values()
        .filter(|r| selected.is_none_or(|id| *id == r.run.id))
        .cloned()
        .collect();
    entries.sort_by(|a, b| {
        (&a.run.project.id, a.run.started_ms).cmp(&(&b.run.project.id, b.run.started_ms))
    });
    Ok(view! {
      <!DOCTYPE html>
      <html lang="zh-CN">
      <head>
        <meta charset="utf-8">
        <meta name="viewport" content="width=device-width, initial-scale=1">
        <meta name="referrer" content="no-referrer">
        <meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'">
        <title>"GitFab · 交付报告复核"</title>
        <style>(Unescaped::new_unchecked(include_str!("../ui/reports.css")))</style>
      </head>
      <body><main>
        <nav><a href="/">"GitFab / 报告复核"</a><span>"只读 · 已核对签名与房间记录"</span></nav>
        <h1>if single {"任务交付记录"} else {"项目交付记录"}</h1>
        <p>"共 "(entries.len())" 份封存报告。以下为执行时的记录，审批身份与验收结论须另行确认。"</p>
        <section>
        for r in entries {
          if let (Some(build),Some(release))=(&r.run.build,&r.run.release) {
            <article>
              <div class="meta"><strong>(r.run.project.id.as_str())</strong>
                if r.run.mode==Mode::Rehearsal {<span>"隔离演练"</span>} else {<span>"外部仓库"</span>}
                <em>if r.run.restored.is_some() {"已重新上线"} else if r.run.rollback.is_some() {"已回退"} else {"部署完成"}</em>
              </div>
              <h2><a href=(format!("/?run={}",r.run.id))>(r.run.project.title.as_str())</a></h2>
              <div class="number">(release.tag.as_str())
                if let Some(restored) = &r.run.rollback { " → "(restored.tag.as_str()) }
                if let Some(restored) = &r.run.restored { " → "(restored.tag.as_str()) }
              </div>
              <div class="stats">
                <span>"黑盒通过 "(r.blackbox)" 项"</span>
                <span>"消息与评论 "(r.pairs)" 对"</span>
                <span>"账本 "(r.run.tokens)" tokens"</span>
              </div>
              <dl>
                <dt>"任务"</dt><dd>(r.run.id.as_str())</dd>
                <dt>"看板"</dt><dd>(r.board.as_str())</dd>
                <dt>"提交"</dt><dd>(build.sha.as_str())</dd>
                <dt>"报告摘要"</dt><dd>(build.report_digest.as_str())</dd>
                <dt>"交付包摘要"</dt><dd>(r.digest.as_str())</dd>
              </dl>
              <footer>
                <a class="primary" href=(build.report.as_str())>"测试报告"</a>
                if external(&build.pr) {<a href=(build.pr.as_str()) rel="noreferrer">"PR ↗"</a>}
                if external(&release.url) {<a href=(release.url.as_str()) rel="noreferrer">"Release ↗"</a>}
                if r.archive.is_some() {
                  <a href=(format!("/api/bundle?run={}&revision={}",r.run.id,r.run.version))>"下载交付包"</a>
                }
              </footer>
            </article>
          }
        }
        </section>
      </main></body></html>
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn use_only_original_unprivileged_loopback_urls() {
        let path = "/api/artifact?run=a&name=tests-0.json";
        assert_eq!(
            port_for(&format!("http://127.0.0.1:17875{path}"), path).unwrap(),
            17875
        );
        for origin in [
            "http://127.0.0.1:443",
            "http://localhost:17875",
            "https://127.0.0.1:17875",
            "http://127.0.0.1:17875@example.org:17875",
            "http://0.0.0.0:17875",
            "http://127.0.0.1:17875/..",
        ] {
            assert!(port_for(&format!("{origin}{path}"), path).is_err());
        }
        assert!(port_for(&format!("http://127.0.0.1:17875{path}&run=b"), path).is_err());
    }

    #[test]
    fn links_only_target_supported_forges() {
        for url in [
            "https://github.com/a/b/pull/1",
            "https://gitcode.com/a/b/merge_requests/1",
        ] {
            assert!(external(url));
        }
        for url in [
            "javascript:void(0)",
            "http://github.com/a",
            "https://github.com.example.org/",
            "https://x@github.com/",
            "https://gitcode.com:1234/a",
            "file:///a",
        ] {
            assert!(!external(url));
        }
    }

    #[test]
    fn fail_before_opening_a_workshop_or_binding_a_port() {
        let temporary = tempfile::tempdir().unwrap();
        let path = temporary.path();
        assert!(Library::open(path, &[], false).is_err());
        assert!(Library::open(path, &[path.to_owned()], true).is_err());
        assert_eq!(path.read_dir().unwrap().count(), 0);
    }
}
