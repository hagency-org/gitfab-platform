//! Compute display data from the selected signed prefix. Node probes are separate,
//! short-lived observations, never evidence of a task transition or charge.
use super::{Context, Result, Snapshot, Store, Value, digest, ensure, json};
use crate::{Config, Mode, domain::Run, is_digest};
use base64::{Engine, engine::general_purpose::STANDARD};
use gitfab_events::canonical::sha256;
use serde::{Deserialize, Serialize};
use std::fs;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Pane {
    session: u32,
    pane: u32,
}
impl Pane {
    fn valid(&self) -> bool {
        self.session < 100_000_000 && self.pane < 100_000_000
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Linux {
    tmux: Option<Pane>,
    elapsed: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Probe {
    schema: String,
    scope: String,
    at: i64,
    roundtrip: u32,
    worker: Option<Pane>,
    linux: Option<Linux>,
}

fn parse(raw: &[u8], scope: &str, now: i64) -> Result<Value> {
    let probe: Probe = serde_json::from_slice(raw)?;
    ensure!(
        probe.schema == "gitfab.probe.v1"
            && probe.scope == scope
            && is_digest(scope)
            && probe.at > 0
            && now >= probe.at
            && probe.roundtrip <= 20_000
            && probe.worker.as_ref().is_none_or(Pane::valid)
            && probe
                .linux
                .as_ref()
                .is_none_or(|r| r.elapsed <= 15_000 && r.tmux.as_ref().is_none_or(Pane::valid)),
        "invalid or untrusted probe"
    );
    if now - probe.at > 45_000 {
        return Ok(json!({"state":"stale","at":probe.at}));
    }
    Ok(
        json!({"state":"recent","at":probe.at,"roundtrip":probe.roundtrip,
              "worker":probe.worker,"linux":probe.linux}),
    )
}

fn scope(c: &Config, image: &str, workshop: &str, runner: &str) -> Result<String> {
    ensure!(
        is_digest(image) && is_digest(workshop) && is_digest(runner) && workshop != runner,
        "different deployment trust"
    );
    let h = c.hagency.as_ref().context("no linked Space")?;
    let mut value = json!({"owner":c.owner,"platform":c.platform,"projects":c.projects,
        "mode":c.mode,"registry":c.registry,"timeout_secs":c.timeout_secs,"public_url":c.public_url,
        "hagency":{"base":h.base,"space":h.space,"project":h.project,"coordinator":h.coordinator,"agents":h.agents},
        "nodes":{"image":image,"workshop":workshop,"runner":runner}});
    if let Some(room) = h.review_room.as_ref() {
        value["hagency"]["review_room"] = json!(room);
    }
    digest(&value)
}

impl Store {
    // Polling a single project should not deserialize the requests and results
    // of every other project in the Space.
    pub(crate) fn latest_project_revision(&self, project: &str) -> Result<Option<(String, u32)>> {
        use rusqlite::OptionalExtension;
        Ok(self
            .conn()?
            .query_row(
                "SELECT id,version FROM runs WHERE json_extract(snapshot,'$.project.id')=?1
             ORDER BY updated DESC,id LIMIT 1",
                [project],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    fn recent_nodes(&self, now: i64, image: &str) -> Result<Value> {
        use std::os::unix::fs::PermissionsExt;
        let path = self.home.join("probe.json");
        if !path.try_exists()? {
            return Ok(json!({"state":"unknown"}));
        }
        let meta = fs::symlink_metadata(&path)?;
        ensure!(
            meta.is_file() && meta.len() <= 2048 && meta.permissions().mode().trailing_zeros() >= 6,
            "unexpected probe path or permissions"
        );
        let trusted = fs::read_to_string(self.home.join("keys/runner.pub"))?;
        let a = sha256(&STANDARD.decode(self.public_key.trim())?);
        let b = sha256(&STANDARD.decode(trusted.trim())?);
        let expected = scope(&self.config, image, &a, &b)?;
        parse(&fs::read(path)?, &expected, now)
    }

    pub(crate) fn nodes(&self, replay: bool) -> Value {
        if replay {
            return json!({"state":"replay"});
        }
        if self.config.mode != Mode::Live
            || self.config.projects.iter().any(|p| p.production.is_none())
        {
            return json!({"state":"unconfigured"});
        }
        self.nodes_for_image(
            std::env::var("GITFAB_PROJECT_CI_IMAGE")
                .as_deref()
                .unwrap_or(""),
        )
    }

    pub(crate) fn nodes_for_image(&self, image: &str) -> Value {
        self.recent_nodes(crate::now_ms(), image)
            .unwrap_or_else(|_| json!({"state":"invalid"}))
    }

    /// Check the selected task journal, including signatures and accounting, before rendering.
    ///
    /// # Errors
    /// Rejects an invalid signature, missing observation, wrong event sequence or unrelated revision.
    pub fn monitoring(&self, s: &Snapshot) -> Result<Value> {
        let r = &s.run;
        let (summary, events, _) = self.verify_history(&r.id, Some(r))?;
        let signed: Vec<Value> = events
            .lines()
            .map(serde_json::from_str)
            .collect::<serde_json::Result<Vec<_>>>()?;
        let mut pairs = signed
            .iter()
            .filter(|e| e["schema_version"] != gitfab_events::schema::IDENTITY);
        ensure!(
            s.events.len() == r.version as usize,
            "incorrect version count"
        );
        for e in &s.events {
            let t = pairs.next().context("missing task")?;
            let m = pairs.next().context("missing memory")?;
            ensure!(
                t["event_id"] == e["event_id"]
                    && t["signature"]["payload_digest"] == e["digest"]
                    && t["timestamp"] == e["at"]
                    && t["phase"] == e["phase"]
                    && t["actor_id"] == e["actor"]
                    && t["status"] == e["status"]
                    && m["token_delta"] == e["delta"]
                    && m["action"] == e["action"],
                "displayed event differs from journal"
            );
        }
        ensure!(pairs.next().is_none(), "unexpected evidence");
        let rows = self.observations(r)?;
        let stats = timing(r, &s.events)?;
        Ok(
            json!({"verified":true,"records":rows,"timing":stats,"ledger":summary["ledger_digest"],
           "tokens":summary["token_total"]}),
        )
    }
}

fn timing(r: &Run, events: &[Value]) -> Result<Value> {
    let mut by_phase = std::collections::BTreeMap::<String, i64>::new();
    let mut released = None;
    let mut deployed = None;
    let mut marked = None;
    let mut elapsed = None;
    let mut previous = None;
    for (index, e) in events.iter().enumerate() {
        let revision = u32::try_from(index + 1)?;
        ensure!(e["revision"] == revision, "unordered events");
        let k = e["phase"].as_str().context("unknown phase")?;
        let value = by_phase.entry(k.to_owned()).or_default();
        *value = value
            .checked_add(e["delta"].as_i64().context("invalid measurement")?)
            .context("out of range")?;
        let ts = chrono::DateTime::parse_from_rfc3339(e["at"].as_str().context("unknown time")?)?
            .timestamp_millis();
        if matches!(previous,Some(n) if n>ts) {
            return Ok(json!({"clock":"inconsistent"}));
        }
        previous = Some(ts);
        match e["action"].as_str() {
            Some("spec_approved") => marked = Some(ts),
            Some("release_issued") => released = Some(ts),
            Some("deployed") => deployed = Some(ts),
            _ => {}
        }
    }
    if let (Some(a), Some(b)) = (released, deployed) {
        elapsed = Some(b - a);
    }
    let end = r.updated_ms;
    ensure!(previous == Some(end), "wrong event time");
    Ok(
        json!({"clock":"ok","releaseMs":elapsed,"elapsedMs":end-r.started_ms,
        "confirmedMs":marked.map(|v|v-r.started_ms),"byPhase":by_phase}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn monitor_and_transport_use_the_same_scope_and_public_key_fingerprints() {
        let mut sample: Value =
            serde_json::from_str(include_str!("../../config/space.example.json")).unwrap();
        sample["mode"] = json!("live");
        sample["platform"] = json!("linux/amd64");
        sample["registry"] = json!("127.0.0.1:15001/demo");
        sample["hagency"]["ui_only"] = json!(false);
        let proposal = "# DEMO-01 · 核对当前版本\n\n保留原有用例。\n";
        sample["projects"] = json!([{
            "id":"DEMO-01","title":"版本核对","backend":"github","repo":"team/demo",
            "branch":"main","baseline":"1".repeat(40),"port":19001,
            "prd_digest":sha256(b"prd"),"tests_digest":sha256(b"suite"),
            "production":{
                "schema":"gitfab.project.v1","proposal":proposal,"proposal_digest":sha256(proposal.as_bytes()),
                "protected_digest":sha256(b"protected"),"suites":{"delivery":["probe"]}
            }
        }]);
        let mut profile: Config = serde_json::from_value(sample.clone()).unwrap();
        let image = sha256(b"test image");
        let workshop = sha256(&[1_u8; 32]);
        let runner = sha256(&[2_u8; 32]);
        let out = Command::new("python3")
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .env("GITFAB_PROJECT_CI_IMAGE", &image)
            .args([
                "-B",
                "-c",
                r#"
import base64, json, sys, tempfile
from pathlib import Path
sys.path.insert(0, "scripts")
from courier import node_scope, encode, sha
with tempfile.TemporaryDirectory() as directory:
    home = Path(directory)
    (home / "keys").mkdir()
    for index, name in enumerate(("workshop", "runner"), 1):
        path = home / "keys" / (name + ".pub")
        path.write_bytes(base64.b64encode(bytes([index]) * 32))
    print(sha(encode(node_scope(home, json.loads(sys.argv[1])))))
"#,
                &sample.to_string(),
            ])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let expected = String::from_utf8(out.stdout).unwrap();
        let expected = expected.trim();
        assert_eq!(
            scope(&profile, &image, &workshop, &runner).unwrap(),
            expected
        );
        assert_ne!(
            scope(&profile, &image, &runner, &workshop).unwrap(),
            expected
        );
        profile.projects[0].baseline = "2".repeat(40);
        assert_ne!(
            scope(&profile, &image, &workshop, &runner).unwrap(),
            expected
        );
        assert!(scope(&profile, &image, &workshop, &workshop).is_err());
    }

    // @spec: monitoring/nodes
    #[test]
    fn probes_reject_obsolete_or_foreign_status_and_hide_terminal_details() {
        let expected = sha256(b"scope");
        let mut sample = json!({"schema":"gitfab.probe.v1","at":1200,"roundtrip":110,
          "scope":expected,"worker":{"pane":5,"session":2},"linux":{"elapsed":45,"tmux":null}});
        let check = |v: &Value, now| parse(&serde_json::to_vec(v).unwrap(), &expected, now);
        assert_eq!(check(&sample, 1300).unwrap()["linux"]["elapsed"], 45);
        let stale = check(&sample, 50000).unwrap();
        assert_eq!(stale, json!({"state":"stale","at":1200}));
        assert!(check(&sample, 1199).is_err());
        sample["worker"]["name"] = json!("not allowed");
        assert!(check(&sample, 1500).is_err());
        sample["worker"] = json!(null);
        sample["scope"] = json!(sha256(b"other"));
        assert!(check(&sample, 1400).is_err());
        let out = Command::new("python3")
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args(["-B", "tests/test_node_status.py"])
            .output()
            .unwrap();
        let details = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success() && !details.contains("Ran 0 tests"),
            "{details}"
        );
    }
}
