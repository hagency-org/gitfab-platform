//! Signed, read-only inputs. A release and a branch under review represent different commits.
//! Keep both in the response, never infer deployment or Human approval from a passing suite.
mod exercise;
use super::{Board, Target};
use crate::{Project, is_digest, is_sha};
use anyhow::{Context, Result, ensure};
use gitfab_events::{canonical::sha256, evidence, schema, sign::Keyring};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

struct Snapshot<'a> {
    root: &'a Path,
    files: BTreeMap<String, String>,
    signer: Keyring,
    signature: Value,
}

fn read(path: &Path) -> Result<Vec<u8>> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_file() && meta.len() <= 4 * 1024 * 1024,
        "not a regular evidence file"
    );
    Ok(fs::read(path)?)
}

fn verify(ring: &Keyring, id: &str, event: &Value) -> Result<()> {
    let sig = &event["signature"];
    ensure!(
        sig["key_id"] == id && sig["algorithm"] == "ed25519",
        "wrong signer"
    );
    ring.verify(event)?;
    Ok(())
}

impl<'a> Snapshot<'a> {
    fn open(root: &'a Path, keys: &Path) -> Result<Self> {
        let mut signer = Keyring::default();
        let mut trusted = BTreeSet::new();
        for id in ["workshop", "runner"] {
            let text = String::from_utf8(read(&keys.join(format!("{id}.pub")))?)?;
            ensure!(
                trusted.insert(text.trim().to_owned()),
                "signers must be distinct"
            );
            signer.insert(id, text.trim())?;
        }
        let m: Value = serde_json::from_slice(&read(&root.join("manifest.json"))?)?;
        verify(&signer, "workshop", &m)?;
        ensure!(
            m["schema_version"] == "gitfab.manifest.v1"
                && m["algorithm"] == "sha256"
                && evidence::check_manifest(root).is_empty(),
            "changed or incomplete evidence set"
        );
        let mut files = BTreeMap::new();
        for row in m["files"].as_array().context("missing file list")? {
            let path = field(row, "path")?;
            let digest = format!("sha256:{}", field(row, "sha256")?);
            ensure!(
                is_digest(&digest) && files.insert(path.to_owned(), digest).is_none(),
                "duplicate file"
            );
        }
        Ok(Self {
            root,
            files,
            signer,
            signature: m["signature"]["payload_digest"].clone(),
        })
    }

    fn bytes(&self, path: &str) -> Result<Vec<u8>> {
        let expected = self
            .files
            .get(path)
            .context("missing file in signed evidence")?;
        let raw = read(&self.root.join(path))?;
        ensure!(sha256(&raw) == *expected, "file changed while loading");
        Ok(raw)
    }

    fn json(&self, path: &str) -> Result<Value> {
        Ok(serde_json::from_slice(&self.bytes(path)?)?)
    }

    fn deployed(&self, row: &Value, p: &Project) -> Result<Value> {
        let id = &p.id;
        let seed = &row["seed"];
        let sha = field(seed, "sha")?;
        let tag = field(seed, "version")?;
        let image = field(seed, "registry")?;
        let release = format!("{id}-{tag}");
        ensure!(
            id == field(seed, "id")?
                && is_sha(sha)
                && is_digest(image)
                && tag.starts_with('v')
                && tag.len() < 64
                && tag[1..].split('.').count() == 3
                && tag[1..]
                    .split('.')
                    .all(|n| !n.is_empty() && n.bytes().all(|v| v.is_ascii_digit()))
                && seed["release"] == release,
            "invalid running version"
        );
        let receipt = self.json(&format!("{id}/receipt.json"))?;
        verify(&self.signer, "runner", &receipt)?;
        ensure!(
            schema::validate(&receipt)? == schema::RELEASE
                && receipt["release_id"] == release
                && receipt["repo_ref"] == p.repo
                && receipt["git_backend"] == p.backend
                && receipt["task_id"] == field(row, "run")?
                && receipt["artifact_digest"] == image
                && receipt["healthcheck"]["git_sha"] == sha
                && receipt["healthcheck"]["version"] == tag
                && receipt["healthcheck"]["result"] == "passed"
                && receipt["healthcheck"]["exit_code"] == 0,
            "receipt does not match deployment"
        );
        let file = format!("{release}.spdx.json");
        let body = self.bytes(&format!("{id}/{file}"))?;
        let sbom = sha256(&body);
        ensure!(
            seed["sbom"] == sbom
                && serde_json::from_slice::<Value>(&body)?["spdxVersion"] == "SPDX-2.3",
            "invalid SBOM"
        );
        let sig = self.json(&format!("{id}/{file}.sig"))?;
        verify(&self.signer, "runner", &sig)?;
        ensure!(
            sig["schema_version"] == "gitfab.sbom-attestation.v1",
            "unknown SBOM signature"
        );
        for data in [&sig, &receipt] {
            ensure!(
                data["project_id"] == *id
                    && data["tag"] == tag
                    && data["image_digest"] == image
                    && data["commit_sha"] == sha
                    && data["sbom_digest"] == sbom
                    && data["sbom_ref"] == format!("sbom/{file}")
                    && data["runner_id"] == receipt["runner_id"],
                "SBOM and deployed image mismatch"
            );
        }
        let round = row["round"].as_u64().context("missing round")?;
        let report = self.json(&format!("{id}/tests-{round}.json"))?;
        let cases = check_blackbox(&report, p, sha, image, round)?;
        ensure!(seed["report"] == cases, "case count mismatch");
        Ok(
            json!({"tag":tag,"sha":sha,"image":image,"sbom":sbom,"deployed":receipt["deployed_at"],
            "receipt":receipt["signature"]["payload_digest"],"release":release,"cases":cases,
            "run":row["run"],"attestation":sig["signature"]["payload_digest"]}),
        )
    }
}

fn field<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str()
        .filter(|s| !s.is_empty())
        .with_context(|| format!("missing field {k}"))
}

fn check_blackbox(r: &Value, p: &Project, sha: &str, image: &str, round: u64) -> Result<u64> {
    let sections = r["blackbox"]["sections"]
        .as_object()
        .context("missing black box tests")?;
    ensure!(
        r["cases_digest"] == p.tests_digest
            && r["sha"] == sha
            && r["passed"] == true
            && r["exit_code"] == 0
            && r["round"] == round
            && r["platform"] == "linux/amd64"
            && r["tested_image"] == image
            && r["blackbox"]["ok"] == true
            && !sections.is_empty(),
        "historical checks unbound"
    );
    let mut n = 0;
    for section in sections.values() {
        let count = section["passed"].as_u64().context("missing count")?;
        ensure!(
            count <= 100_000 && section["failed"] == json!([]),
            "failed section"
        );
        n += count;
    }
    ensure!(n > 0, "empty report");
    Ok(n)
}

// A blocked pull may have a signed observation, but never a successful Linux proof.
fn linux_observation(enabled: bool, p: &Project, obs: &Value, ci: &Value) -> Result<Option<bool>> {
    if !enabled {
        ensure!(
            obs["gitcode_check"]["schema"] != "gitfab.gitcode-linux.v1"
                && obs["github_check"]["schema"] != "gitfab.gitcode-linux.v1"
                && obs.get("platform_review").is_none(),
            "unexpected independent Linux observation"
        );
        return Ok(None);
    }
    let state = field(obs, "state")?;
    let review = field(obs, "platform_review")?;
    ensure!(
        p.backend == "gitcode"
            && !p.branch.is_empty()
            && p.branch != "main"
            && obs["head"] == p.branch
            && obs["same_sha"] == true
            && obs["ci"].as_array().is_some_and(Vec::is_empty)
            && obs.get("pipeline_status") == Some(&Value::Null)
            && obs.get("github_check").is_none()
            && obs.get("external").is_none()
            && matches!(state, "open" | "merged" | "closed")
            && obs["merged"] == (state == "merged")
            && matches!(
                review,
                "none" | "approved" | "pending" | "changes_requested"
            ),
        "invalid GitCode Linux observation"
    );
    if state == "closed" || matches!(review, "pending" | "changes_requested") {
        ensure!(
            state != "merged" && obs.get("gitcode_check").is_none(),
            "blocked GitCode pull cannot supply a successful check"
        );
        return Ok(Some(false));
    }
    serde_json::from_value::<crate::production::GitCodeCheck>(obs["gitcode_check"].clone())?
        .observed_linux(obs, ci)?;
    Ok(Some(true))
}

fn foundation(p: &Project, ci: &Value, tool: &str, obs: &Value) -> Result<Value> {
    let contract = p.production.as_ref().context("project milestone missing")?;
    contract.validate_for(p)?;
    ensure!(
        is_sha(&p.baseline)
            && is_digest(&p.prd_digest)
            && is_digest(&p.tests_digest)
            && ci["schema"] == "gitfab.project-ci.v1"
            && ci["project"] == p.id
            && ci["repo"] == p.repo
            && ci["baseline"] == p.baseline
            && ci["sha"] == p.baseline
            && ci["spec_digest"].is_null()
            && is_sha(field(ci, "tree")?)
            && is_digest(field(ci, "source_digest")?)
            && is_digest(field(ci, "log_digest")?)
            && ci["agent_spec"] == "2.0.0"
            && ci["proposal_digest"] == contract.proposal_digest
            && ci["protected_digest"] == contract.protected_digest
            && ci["image"] == tool
            && is_digest(tool)
            && ci["platform"] == "linux/amd64",
        "CI revision mismatch"
    );
    contract.check_suite(ci)?;
    let number = obs["pr"].as_u64().context("missing pull request")?;
    let repo = &p.repo;
    ensure!(
        repo.split('/').count() == 2
            && repo.split('/').all(|part| !matches!(part, "" | "." | "..")
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))),
        "invalid repository"
    );
    let link = match p.backend.as_str() {
        "github" => format!("https://github.com/{repo}/pull/{number}"),
        "gitcode" => format!("https://gitcode.com/{repo}/merge_requests/{number}"),
        _ => anyhow::bail!("unsupported forge"),
    };
    ensure!(
        obs["id"] == p.id
            && obs["platform"] == p.backend
            && obs["slug"] == *repo
            && obs["url"] == link
            && obs["target"] == "main"
            && (obs.get("gitcode_check").is_none()
                || (p.backend == "gitcode" && obs["head"] == p.branch))
            && obs["head_confirmed"] == true
            && obs["sha"] == p.baseline
            && obs["merged"].is_boolean()
            && number > 0,
        "pull request mismatch"
    );
    let state = if obs["merged"] == true {
        "merged"
    } else if obs["state"] == "open" {
        "open"
    } else {
        "closed"
    };
    let linux = linux_observation(contract.linux(), p, obs, ci)?;
    let host = if linux.is_some() {
        "missing"
    } else {
        hosted(obs, ci, &p.backend)
    };
    let external = (p.backend == "github")
        .then(|| external_check(obs, number, ci))
        .flatten();
    let bound = if external == Some("success") {
        obs["github_check"]["receipt_digest"].as_str()
    } else if linux == Some(true) || (p.backend == "gitcode" && host == "passed") {
        obs["gitcode_check"]["receipt_digest"].as_str()
    } else {
        None
    };
    let workflow =
        (p.backend == "gitcode" && host == "passed").then_some(&obs["gitcode_check"]["run"]);
    let name = contract
        .proposal
        .lines()
        .next()
        .and_then(|line| line.split_once(" · "))
        .context("title")?
        .1;
    let mut candidate = json!({"pr":number,"url":link,"sha":p.baseline,"state":state,"native":host,"external":external,
        "checkReceipt":bound,"workflow":workflow,"read":field(obs,"last_read")?,"source":ci["source_digest"],"tests":ci["reports"]["delivery"]["items"],
        "agentSpec":ci["agent_spec"],"proposal":contract.proposal,"title":name,
        "digest":contract.proposal_digest,"prd":p.prd_digest,"protected":contract.protected_digest,
        "cases":p.tests_digest,"port":p.port});
    if let Some(verified) = linux {
        candidate["gitcodeLinux"] = json!({"review":obs["platform_review"],"verified":verified});
    }
    Ok(candidate)
}

fn external_check(obs: &Value, number: u64, ci: &Value) -> Option<&'static str> {
    let mut checks = obs["external"].as_array()?.iter().filter(|row| {
        row[0]
            .as_str()
            .is_some_and(|v| v.eq_ignore_ascii_case("gitfab/linux-project"))
    });
    let status = checks.next()?;
    if checks.next().is_some() {
        return Some("unbound");
    }
    Some(match status[1].as_str() {
        Some("success")
            if status[0] == "gitfab/linux-project"
                && crate::production::checks::check(&obs["github_check"], number, ci).is_ok() =>
        {
            "success"
        }
        Some("failure" | "error") => "failure",
        Some("pending") => "pending",
        _ => "unbound",
    })
}

fn hosted(obs: &Value, receipt: &Value, backend: &str) -> &'static str {
    let Some(rows) = obs["ci"].as_array().filter(|rows| !rows.is_empty()) else {
        return "missing";
    };
    if rows.iter().any(|r| r["head_sha"] != receipt["sha"]) {
        return "unbound";
    }
    if backend == "gitcode" {
        if obs["same_sha"] != true {
            return "unknown";
        }
        if let Some(record) = obs.get("gitcode_check") {
            return if rows.len() <= 100
                && serde_json::from_value::<crate::production::GitCodeCheck>(record.clone())
                    .is_ok_and(|check| check.observed(obs, receipt, rows).is_ok())
            {
                "passed"
            } else {
                "unbound"
            };
        }
        let latest = rows.iter().max_by_key(|r| r["run_number"].as_u64());
        if latest.is_some_and(|r| matches!(r["status"].as_str(), Some("FAILED" | "CANCELED"))) {
            return "failed";
        }
        return "unknown";
    }
    if rows.iter().any(|r| {
        matches!(
            r["conclusion"].as_str(),
            Some("failure" | "timed_out" | "cancelled")
        )
    }) {
        return "failed";
    }
    if rows
        .iter()
        .all(|r| r["status"] == "completed" && r["conclusion"] == "success")
    {
        return "passed";
    }
    "unknown"
}

pub(super) fn load(dir: &Path, keys: &Path) -> Result<Board> {
    let snapshot = Snapshot::open(dir, keys)?;
    let input = snapshot.json("index.json")?;
    let projects = input["projects"]
        .as_array()
        .filter(|a| a.len() == 5)
        .context("expected five projects")?;
    let mut targets = BTreeMap::new();
    let mut repos = BTreeSet::new();
    let mut output = Vec::new();
    let office = field(&input, "office")?;
    ensure!(
        office.starts_with('@')
            && office != field(&input, "owner")?
            && !office.contains(char::is_whitespace),
        "invalid coordinator"
    );
    for (index, row) in projects.iter().enumerate() {
        let p: Project = serde_json::from_value(row["project"].clone())?;
        let id = &p.id;
        ensure!(
            *id == format!("DEMO-0{}", index + 1)
                && repos.insert((p.backend.clone(), p.repo.to_lowercase())),
            "wrong project order or duplicate repository"
        );
        let mut base = snapshot.deployed(row, &p)?;
        if input["exercise"] == true {
            base["exercise"] = exercise::load(&snapshot, keys, &p, &base)?;
        }
        let ci = snapshot.json(&format!("{id}/ci.json"))?;
        let mut candidate = foundation(&p, &ci, field(&input, "image")?, &row["observation"])?;
        let path = format!("{id}/before.json");
        if snapshot.files.contains_key(&path) {
            let before = snapshot.json(&path)?;
            let gate = crate::production::increments::definition(id)?;
            gate.control(&before, &ci)?;
            candidate["before"] = before;
            candidate["criteria"] = json!(gate.criteria()?);
        }
        if input["drafts"] == true {
            let draft = snapshot.json(&format!("{id}/preview.json"))?;
            candidate["modulePreview"] = json!(crate::production::preview::check(&p, &draft)?);
            candidate["draft"] = draft;
        }
        if input["negative"] == true {
            let name = format!("{id}/negative.json");
            let raw = snapshot.bytes(&name)?;
            let report: Value = serde_json::from_slice(&raw)?;
            ensure!(
                report["cases_digest"] == p.tests_digest,
                "different test inputs"
            );
            let gate = crate::production::increments::definition(id)?;
            let mut stat = gate.unchanged(&ci, &report)?;
            stat["digest"] = json!(sha256(&raw));
            candidate["negative"] = stat;
        }
        targets.insert(
            id.clone(),
            Target {
                sha: field(&base, "sha")?.to_owned(),
                image: field(&base, "image")?.to_owned(),
                tag: field(&base, "tag")?.to_owned(),
            },
        );
        output.push(
            json!({"id":id,"title":p.title,"backend":p.backend,"repo":p.repo,
            "base":base,"candidate":candidate,"newTask":null}),
        );
    }
    let access = match (
        input.get("accessScope"),
        snapshot.files.contains_key("access.json"),
    ) {
        (None, false) => Value::Null,
        (Some(_), true) => crate::bridge::access::display(&input, snapshot.json("access.json")?)?,
        _ => anyhow::bail!("incomplete signed Space access data"),
    };
    Ok(Board {
        scope: input["accessScope"].as_str().map(str::to_owned),
        live_worker: input
            .get("liveWorker")
            .map(|v| {
                let pin = v
                    .as_str()
                    .filter(|s| is_digest(s))
                    .context("invalid live worker pin")?;
                ensure!(
                    access["production"] == true,
                    "a live worker requires a production Space"
                );
                Ok::<_, anyhow::Error>(pin.to_owned())
            })
            .transpose()?,
        targets,
        view: json!({"office":office,"owner":input["owner"],"room":field(&input,"room")?,"space":field(&input,"space")?,
        "requestBytes":crate::domain::REQUEST_BYTES,
        "observed":field(&input,"observed")?,"access":access,"signature":snapshot.signature,"projects":output}),
    })
}

#[cfg(test)]
mod forge_observations {
    use super::{hosted, json};

    #[test]
    fn gitcode_needs_a_run_and_consistent_pr_state_at_the_current_commit() {
        let sha = "a".repeat(40);
        let ci = json!({"repo":"org/app","sha":sha});
        let mut v =
            json!({"ci":[],"pipeline_status":"passed","same_sha":true,"pr":4,"head":"gitfab/test"});
        assert_eq!(hosted(&v, &ci, "gitcode"), "missing");
        v["ci"] = json!([{"head_sha":sha,"status":"COMPLETED"}]);
        assert_eq!(hosted(&v, &ci, "gitcode"), "unknown");
        assert_eq!(
            hosted(&v, &json!({"sha":"b".repeat(40)}), "gitcode"),
            "unbound"
        );
        let run = json!({"workflow_id":"ci","workflow_run_id":"r8","run_number":8,
             "event":"MR","file_path":".gitcode/workflows/delivery.yml","status":"COMPLETED",
             "head_sha":sha,"head_branch":"gitfab/test"});
        v["ci"] = json!([run]);
        v["gitcode_check"] = json!({"schema":"gitfab.gitcode-check.v1","number":4,
            "base":"main","repo":"org/app","run":run,"pipeline_status":"passed",
            "receipt_digest":crate::production::checks::receipt_digest(&ci).unwrap()});
        assert_eq!(hosted(&v, &ci, "gitcode"), "passed");
        let mut changed = v.clone();
        changed["ci"] = json!([run, run]);
        assert_eq!(hosted(&changed, &ci, "gitcode"), "unbound");
        changed["ci"][1]["run_number"] = json!(9);
        changed["ci"][1]["workflow_run_id"] = json!("r9");
        changed["ci"][1]["status"] = json!("RUNNING");
        assert_eq!(hosted(&changed, &ci, "gitcode"), "unbound");
        changed["ci"][1]["run_number"] = json!(7);
        changed["ci"][1]["status"] = json!("FAILED");
        assert_eq!(hosted(&changed, &ci, "gitcode"), "passed");
        changed["gitcode_check"]["receipt_digest"] = json!(crate::digest(&"other").unwrap());
        assert_eq!(hosted(&changed, &ci, "gitcode"), "unbound");
        v["same_sha"] = json!(false);
        assert_eq!(hosted(&v, &ci, "gitcode"), "unknown");
        v["same_sha"] = json!(true);
        v.as_object_mut().unwrap().remove("gitcode_check");
        v["pipeline_status"] = json!(null);
        assert_eq!(hosted(&v, &ci, "gitcode"), "unknown");
        for (value, expected) in [
            ("FAILED", "failed"),
            ("CANCELED", "failed"),
            ("PAUSED", "unknown"),
            ("RUNNING", "unknown"),
        ] {
            v["ci"][0]["status"] = json!(value);
            assert_eq!(hosted(&v, &ci, "gitcode"), expected);
        }
    }
}
