//! Publication stores the exact generated page and a separate version history.
//! Neither previews nor changing a configuration activate a version.
use super::{Source, metrics, observations, plan};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::Utc;
use gitfab_events::canonical::sha256;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;

const CSS: &str = include_str!("../../ui/observatory/charts.css");
const JS: &str = include_str!("../../ui/observatory/charts.js");
const START: &str = "生成三平台运营大屏，展示近 30 天全部指标，连续 7 天无提交标红。";

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Operation {
    Open,
    Draft(Edit),
    Publish { digest: String },
    Activate { digest: String, head: i64 },
    Read { version: String },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    text: String,
    previous: Option<String>,
    selection: Option<Selection>,
}

// An optional assertion about what the editor displayed, never a source of permissions.
// Resolve the text against the current signed catalogue before writing the draft.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    sources: Vec<Source>,
    fields: Vec<String>,
    window: u32,
    threshold: u32,
    dark: bool,
}

impl Selection {
    fn matches(&self, p: &plan::Plan) -> bool {
        self.sources == p.sources
            && self.fields == p.fields
            && self.window == p.window
            && self.threshold == p.threshold
            && self.dark == p.dark
    }
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Spec {
    plan: plan::Plan,
    revision: i64,
    previous: Option<String>,
    head: i64,
    engine: String,
    created: i64,
}

impl Spec {
    fn hash(&self) -> Result<String> {
        crate::digest(self)
    }
    fn view(&self) -> Result<Value> {
        let mut data = serde_json::to_value(self)?;
        data["digest"] = self.hash()?.into();
        Ok(data)
    }
}

fn engine() -> String {
    sha256(format!("gitfab.observatory.v1\n{CSS}\n{JS}").as_bytes())
}

fn page(spec: &Spec, metrics: &Value, published: i64) -> Result<String> {
    ensure!(
        spec.engine == engine() && !JS.contains("</script") && !CSS.contains("</style"),
        "changed generator"
    );
    let settings = json!({"spec":spec.view()?,"data":metrics,"published":published});
    let payload = STANDARD.encode(serde_json::to_vec(&settings)?);
    let code_hash = STANDARD.encode(Sha256::digest(JS.as_bytes()));
    let style_hash = STANDARD.encode(Sha256::digest(CSS.as_bytes()));
    let theme = if spec.plan.dark { "dark" } else { "light" };
    let days = spec.plan.window;
    let alert = spec.plan.threshold;
    let title = spec
        .plan
        .sources
        .iter()
        .map(|s| s.name.as_str())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>()
        .join(" / ");
    Ok(format!(
        r#"<!doctype html>
<html lang="zh-Hans" data-theme="{theme}"><head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'sha256-{code_hash}'; style-src 'sha256-{style_hash}'; connect-src 'self'; img-src data:; object-src 'none'; base-uri 'none'; form-action 'none'">
<title>{title} · 近 {days} 天项目运营</title><link rel="icon" href="data:,">
<style>{CSS}</style></head>
<body><main id="report" class="report" data-threshold="{alert}"><h1>{title}</h1><noscript>请在支持 JavaScript 的浏览器中查看运营指标。</noscript></main>
<template id="gitfab-program">{payload}</template><script>{JS}</script>
</body></html>"#
    ))
}

fn db(home: &Path) -> Result<Connection> {
    let path = home.join("observatory/studio.sqlite");
    let c = Connection::open(path)?;
    c.busy_timeout(std::time::Duration::from_secs(3))?;
    c.execute_batch("PRAGMA foreign_keys=ON;
        PRAGMA trusted_schema=OFF;
        CREATE TABLE IF NOT EXISTS drafts(
            tab TEXT PRIMARY KEY, digest TEXT NOT NULL, updated INTEGER NOT NULL, spec TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS versions(
            digest TEXT PRIMARY KEY, approved INTEGER NOT NULL, spec TEXT NOT NULL, html TEXT NOT NULL, checksum TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS switches(
            id INTEGER PRIMARY KEY, digest TEXT NOT NULL REFERENCES versions, changed INTEGER NOT NULL
        );")?;
    Ok(c)
}

fn head(c: &Connection) -> Result<(i64, String)> {
    Ok(c.query_row(
        "SELECT id,digest FROM switches ORDER BY id DESC LIMIT 1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()?
    .unwrap_or_default())
}

fn decode(hash: &str, text: &str) -> Result<Spec> {
    let spec: Spec = serde_json::from_str(text)?;
    ensure!(spec.hash()? == hash, "invalid version");
    Ok(spec)
}

fn current_draft(c: &Connection, tab: &str, now: i64) -> Result<Option<Spec>> {
    let row: Option<(String, String)> = c
        .query_row(
            "SELECT digest,spec FROM drafts WHERE tab=? AND updated>=?",
            params![tab, now - 3600],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    row.map(|(hash, text)| decode(&hash, &text)).transpose()
}

fn version(c: &Connection, hash: &str) -> Result<Spec> {
    ensure!(crate::is_digest(hash), "invalid requested version");
    let text: String = c.query_row("SELECT spec FROM versions WHERE digest=?", [hash], |r| {
        r.get(0)
    })?;
    decode(hash, &text)
}

fn history(c: &Connection) -> Result<Value> {
    let (id, active) = head(c)?;
    let mut versions = vec![];
    let mut sql=c.prepare("SELECT v.digest,v.approved,v.spec,MAX(s.id) FROM versions v JOIN switches s ON v.digest=s.digest
        GROUP BY v.digest ORDER BY MAX(s.id) DESC LIMIT 30")?;
    let mut rows = sql.query([])?;
    while let Some(row) = rows.next()? {
        let key: String = row.get(0)?;
        let spec = decode(&key, &row.get::<_, String>(2)?)?;
        versions.push(
            json!({"digest":key,"text":spec.plan.text,"revision":spec.revision,
            "active":active==key,"published":row.get::<_,i64>(1)?,"last":row.get::<_,i64>(3)?}),
        );
    }
    Ok(json!({"head":id,"active":active,"versions":versions}))
}

fn ok_draft(c: &Connection, home: &Path, spec: &Spec, now: i64, saved: bool) -> Result<Value> {
    let data = observations(
        &metrics::load(home, now)?,
        &spec.plan.sources,
        now,
        spec.plan.threshold,
    )?;
    Ok(
        json!({"ok":true,"draft":spec.view()?,"saved":saved,"catalogue":metrics::approved(home)?,
        "data":data,"history":history(c)?}),
    )
}

fn default_plan(scope: &[Source]) -> String {
    if scope
        .iter()
        .map(|s| &s.host)
        .collect::<std::collections::BTreeSet<_>>()
        .len()
        == 3
    {
        START.into()
    } else {
        START.replace("三平台", "项目")
    }
}

fn draft(
    home: &Path,
    c: &mut Connection,
    tab: &str,
    now: i64,
    edited: Option<&Edit>,
) -> Result<Value> {
    let catalogue = metrics::approved(home)?;
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let previous = current_draft(&tx, tab, now)?;
    let (text, selection) = if let Some(edit) = edited {
        ensure!(
            edit.previous == previous.as_ref().map(Spec::hash).transpose()?,
            "stale draft"
        );
        (edit.text.clone(), edit.selection.as_ref())
    } else if let Some(spec) = previous {
        return ok_draft(&tx, home, &spec, now, true);
    } else {
        (default_plan(&catalogue), None)
    };
    let plan = match plan::parse(&text, &catalogue) {
        Ok(p) => p,
        Err(error) => return Ok(json!({"ok":false,"error":error})),
    };
    if selection.is_some_and(|s| !s.matches(&plan)) {
        return Ok(
            json!({"ok":false,"error":"仓库或指标与所选范围不一致。请刷新来源，重新选择后再生成。"}),
        );
    }
    let save = edited.is_some();
    let spec = Spec {
        plan,
        head: head(&tx)?.0,
        engine: engine(),
        created: now,
        revision: previous.as_ref().map_or(1, |s| s.revision + 1),
        previous: previous.as_ref().map(Spec::hash).transpose()?,
    };
    if save {
        tx.execute("DELETE FROM drafts WHERE updated<?", [now - 3600])?;
        tx.execute(
            "INSERT OR REPLACE INTO drafts(tab,digest,updated,spec) VALUES(?,?,?,?)",
            params![tab, spec.hash()?, now, serde_json::to_string(&spec)?],
        )?;
        ensure!(
            tx.query_row("SELECT count(*) FROM drafts", [], |r| r.get::<_, i64>(0))? <= 128,
            "too many drafts"
        );
    }
    let view = ok_draft(&tx, home, &spec, now, save)?;
    tx.commit()?;
    Ok(view)
}

fn activate(
    home: &Path,
    c: &mut Connection,
    tab: &str,
    now: i64,
    key: &str,
    old_head: Option<i64>,
) -> Result<Value> {
    ensure!(crate::is_digest(key), "invalid version");
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (head, current) = head(&tx)?;
    if let Some(expected) = old_head {
        ensure!(head == expected && current != key, "active version changed");
        let spec = version(&tx, key)?;
        observations(
            &metrics::load(home, now)?,
            &spec.plan.sources,
            now,
            spec.plan.threshold,
        )?;
        document(&tx, key)?;
    } else {
        let spec = current_draft(&tx, tab, now)?.context("no current draft")?;
        ensure!(spec.head == head && spec.hash()? == key, "preview changed");
        let parsed =
            plan::parse(&spec.plan.text, &metrics::approved(home)?).map_err(anyhow::Error::msg)?;
        ensure!(spec.plan == parsed, "scope changed");
        let data = observations(
            &metrics::load(home, now)?,
            &spec.plan.sources,
            now,
            spec.plan.threshold,
        )?;
        let available = data["items"].as_array().is_some_and(|items| {
            items
                .iter()
                .any(|row| matches!(row["state"].as_str(), Some("active" | "stalled" | "empty")))
        });
        if !available {
            return Ok(json!({"ok":false,"error":"所选数据源都未能更新，请等待采集恢复后发布。"}));
        }
        let html = page(&spec, &data, now)?;
        let checksum = sha256(html.as_bytes());
        tx.execute(
            "INSERT INTO versions(digest,approved,spec,html,checksum) VALUES(?,?,?,?,?)",
            params![key, now, serde_json::to_string(&spec)?, html, checksum],
        )?;
    }
    tx.execute("DELETE FROM drafts WHERE tab=?", [tab])?;
    tx.execute(
        "INSERT INTO switches(digest,changed) VALUES (?,?)",
        params![key, now],
    )?;
    let result = history(&tx)?;
    let spec = version(&tx, key)?;
    let data = observations(
        &metrics::load(home, now)?,
        &spec.plan.sources,
        now,
        spec.plan.threshold,
    )?;
    tx.commit()?;
    Ok(json!({"ok":true,"history":result,"version":key,"spec":spec.view()?,"data":data}))
}

fn document(c: &Connection, key: &str) -> Result<String> {
    let spec = version(c, key)?;
    let (html, checksum): (String, String) = c.query_row(
        "SELECT html,checksum FROM versions WHERE digest=?",
        [key],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    ensure!(
        sha256(html.as_bytes()) == checksum && spec.hash()? == key,
        "published page changed"
    );
    Ok(html)
}

/// Serve a previously published version. The live alias follows explicit activation decisions.
///
/// # Errors
/// Refuses unknown page versions, corrupt records and revoked sources.
pub fn published(home: &Path, key: &str) -> Result<String> {
    let c = db(home)?;
    let hash = if key == "latest" {
        head(&c)?.1
    } else {
        key.to_owned()
    };
    let spec = version(&c, &hash)?;
    let scope = metrics::approved(home)?;
    ensure!(
        spec.plan.sources.iter().all(|s| scope.contains(s)),
        "source revoked"
    );
    document(&c, &hash)
}

/// Execute a bounded studio request in an authenticated operator session.
///
/// # Errors
/// A missing snapshot, stale revision or changed approval results in no writes.
pub fn post(home: &Path, tab: &str, data: Value) -> Result<Value> {
    let op: Operation = serde_json::from_value(data)?;
    let now = Utc::now().timestamp();
    let mut c = db(home)?;
    match op {
        Operation::Open => draft(home, &mut c, tab, now, None),
        Operation::Draft(edit) => draft(home, &mut c, tab, now, Some(&edit)),
        Operation::Publish { digest } => activate(home, &mut c, tab, now, &digest, None),
        Operation::Activate { digest, head } => {
            activate(home, &mut c, tab, now, &digest, Some(head))
        }
        Operation::Read { version: key } => {
            let spec = version(&c, &key)?;
            let report = metrics::load(home, now)?;
            let series = observations(&report, &spec.plan.sources, now, spec.plan.threshold)?;
            Ok(json!({"ok":true,"data":series,"active":head(&c)?.1==key}))
        }
    }
}
