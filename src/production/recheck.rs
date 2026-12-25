//! Post-review observations have a separate signer and never stand in for the
//! Reviewer. An existing approval stays in the journal, including after a failure.
use crate::{
    Mode, digest,
    domain::{Action, Change, Job, Run, Stage},
    is_digest,
    store::Store,
};
use anyhow::{Context, Result, ensure};
use gitfab_events::{
    canonical::{canonical, sha256},
    sign::Keyring,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{fs, path::Path};

const ACTOR: &str = "system/browser";
const PROBE: &[u8] = include_bytes!("../../tests/ledger-reimport.cjs");

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hold {
    pub(crate) sha: String,
    samples: [Sample; 2],
    image: String,
    fixture: String,
    public_key: String,
    signer: String,
    probe: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Sample {
    width: u16,
    before: [u8; 2],
    after: [u8; 2],
    cleared: bool,
    errors: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    schema: String,
    revision: u32,
    project: String,
    task: String,
    round: u8,
    spec: String,
    sha: String,
    report: String,
    image: String,
    probe: String,
    fixture: String,
    public_key: String,
    chromium: String,
    samples: [Sample; 2],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    signer: String,
    manifest: Value,
    receipt: Receipt,
}

fn regular(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let m = fs::symlink_metadata(path)?;
    ensure!(
        m.is_file() && (1..=limit).contains(&m.len()),
        "invalid evidence file"
    );
    Ok(fs::read(path)?)
}

fn trusted(home: &Path) -> Result<String> {
    let dir = home.join("browser-trust");
    ensure!(
        fs::symlink_metadata(&dir)?.is_dir(),
        "browser trust not configured"
    );
    let key = String::from_utf8(regular(&dir.join("workshop.pub"), 128)?)?;
    for id in ["workshop", "runner"] {
        let text = String::from_utf8(regular(&home.join(format!("keys/{id}.pub")), 128)?)?;
        ensure!(key.trim() != text.trim(), "browser key must be independent");
    }
    Ok(key.trim().into())
}

impl Evidence {
    pub(crate) fn round(&self) -> u8 {
        self.receipt.round
    }
    fn read(home: &Path, path: &Path) -> Result<Self> {
        ensure!(
            fs::symlink_metadata(path)?.is_dir() && fs::read_dir(path)?.count() == 2,
            "expected manifest and receipt"
        );
        let raw = regular(&path.join("receipt.json"), 4096)?;
        let receipt: Receipt = serde_json::from_slice(&raw)?;
        ensure!(
            canonical(&json!(receipt))?.as_bytes() == raw,
            "noncanonical browser observation"
        );
        Ok(Self {
            signer: trusted(home)?,
            manifest: serde_json::from_slice(&regular(&path.join("manifest.json"), 4096)?)?,
            receipt,
        })
    }

    fn request(&self) -> Result<String> {
        Ok(format!("browser/{}", digest(self)?))
    }

    pub(crate) fn verify_report(&self, data: &[u8]) -> Result<()> {
        let r = &self.receipt;
        let report: Value = serde_json::from_slice(data)?;
        ensure!(
            sha256(data) == r.report
                && report["sha"] == r.sha
                && report["round"] == r.round
                && report["spec_digest"] == r.spec
                && report["execution_mode"] == "live"
                && report["platform"] == "linux/amd64"
                && report["passed"] == true
                && report["tested_image"] == r.image,
            "browser output does not match the original Linux report"
        );
        Ok(())
    }

    pub(crate) fn verify_local(&self, home: &Path, run: &Run) -> Result<()> {
        ensure!(trusted(home)? == self.signer, "browser trust mismatch");
        let path = home
            .join("artifacts")
            .join(&run.id)
            .join(format!("tests-{}.json", run.round));
        self.verify_report(&regular(&path, 4 * 1024 * 1024)?)
    }

    fn signature(&self) -> Result<()> {
        let mut ring = Keyring::default();
        ring.insert("workshop", &self.signer)?;
        let m = &self.manifest;
        ring.verify(m)?;
        let raw = canonical(&json!(self.receipt))?;
        ensure!(
            m["schema_version"] == "gitfab.manifest.v1"
                && m["algorithm"] == "sha256"
                && m["signature"]["algorithm"] == "ed25519"
                && m["signature"]["key_id"] == "workshop"
                && m["signature"]["public_key_ref"] == "keys/workshop.pub"
                && m["files"]
                    == json!([{"path":"receipt.json","size":raw.len(),"sha256":&sha256(raw.as_bytes())[7..]}])
                && m.as_object().is_some_and(|o| o.len() == 6)
                && m["signature"].as_object().is_some_and(|o| o.len() == 5)
                && m["acceptance_run_id"]
                    .as_str()
                    .is_some_and(|s| !s.is_empty()
                        && s.len() <= 80
                        && s.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)))
                && m["generated_at"]
                    .as_str()
                    .is_some_and(|s| chrono::DateTime::parse_from_rfc3339(s).is_ok()),
            "unexpected signed browser file set"
        );
        Ok(())
    }

    pub(crate) fn apply(&self, run: &mut Run, actor: &str, source: &str) -> Result<Change> {
        let r = &self.receipt;
        ensure!(
            actor == ACTOR
                && source == self.request()?
                && run.mode == Mode::Live
                && run.project.production.is_some()
                && run.project.id == "DEMO-05"
                && run.input.matrix
                && run.stage == Stage::Manual
                && run.release.is_none()
                && run.deployment.is_none()
                && run.spec.approved_by.as_ref() == Some(&run.input.sender)
                && run.order.as_ref().is_some_and(|o| o.review_room.is_some()),
            "not a reviewed, unpublished ledger task"
        );
        run.confirm_review()?;
        let build = run.build.as_ref().context("no tested build")?;
        ensure!(
            r.schema == "gitfab.ledger-reimport.v1"
                && r.project == run.project.id
                && r.task == run.id
                && r.revision == run.version
                && r.round == run.round
                && r.spec == run.spec.digest
                && r.sha == build.sha
                && r.report == build.report_digest
                && [r.image.as_str(), &r.fixture, &r.public_key]
                    .into_iter()
                    .all(is_digest)
                && r.probe == sha256(PROBE)
                && r.chromium.split('.').count() == 4
                && r.chromium.split('.').all(|s| !s.is_empty()
                    && s.len() <= 6
                    && s.bytes().all(|b| b.is_ascii_digit()))
                && r.samples.each_ref().map(|s| s.width) == [1280, 390]
                && r.samples
                    .iter()
                    .all(|s| s.before == [1, 1] && s.after.iter().all(|n| *n <= 1)),
            "incomplete or stale browser observation"
        );
        self.signature()?;
        let signer = sha256(self.signer.as_bytes());
        let passed = r
            .samples
            .iter()
            .all(|s| s.cleared && s.after == [0, 0] && s.errors == 0);
        if let Some(hold) = &run.browser_hold {
            ensure!(
                run.retry.is_none()
                    && hold.sha != r.sha
                    && hold.image != r.image
                    && hold.fixture == r.fixture
                    && hold.probe == r.probe
                    && hold.public_key == r.public_key
                    && hold.signer == signer,
                "retest requires a new reviewed image and the same probe, inputs and signer"
            );
        } else {
            ensure!(
                !passed && run.retry == Some(Job::Release),
                "no open regression to clear"
            );
        }
        if passed {
            run.browser_hold = None;
            run.retry = Some(Job::Release);
            run.reason=Some("新提交已通过独立审查和同一浏览器用例。请合入当前 PR，再由原需求人回复本卡片请求发布。".into());
            return Ok(Change::new("test", "succeeded", "browser_passed", 0));
        }
        run.browser_hold = Some(Hold {
            sha: r.sha.clone(),
            samples: r.samples.clone(),
            image: r.image.clone(),
            fixture: r.fixture.clone(),
            public_key: r.public_key.clone(),
            signer,
            probe: r.probe.clone(),
        });
        run.retry = None;
        if run.round >= 2 {
            run.reason = Some("浏览器复测仍未通过。已达到两次返工上限，停止自动执行。".into());
            return Ok(Change::new(
                "test",
                "manual_intervention",
                "browser_failed",
                0,
            ));
        }
        run.round += 1;
        run.stage = Stage::Queued;
        run.reason=Some("发布前浏览器复测失败。请修复「再次导入」的文件清空、结果清除和脚本错误，重新测试并独立审查。".into());
        Ok(Change::new("test", "failed", "browser_failed", 0))
    }
}

/// Verify a signed, locally trusted browser report before accepting a rework or retest.
///
/// # Errors
/// Fails closed on stale revisions, changed inputs, a pending readback or failed verification.
pub fn observe(store: &Store, id: &str, revision: u32, dir: &Path, dry_run: bool) -> Result<Value> {
    let mut run = store.run(id)?;
    ensure!(
        run.version == revision && !store.pending(id)?,
        "wrong revision or pending delivery"
    );
    store.verify(id)?;
    let evidence = Evidence::read(&store.home, dir)?;
    evidence.verify_local(&store.home, &run)?;
    let request = evidence.request()?;
    let action = Action::BrowserCheck(Box::new(evidence));
    if dry_run {
        let at = run.updated_ms;
        run.advance(&action, ACTOR, &request, at)?;
    } else {
        run = store.apply(id, revision, ACTOR, &request, action)?;
    }
    Ok(
        json!({"task":id,"revision":run.version,"round":run.round,"stage":run.stage,
        "dry_run":dry_run,"held":run.browser_hold.is_some(),"retry":run.retry}),
    )
}
