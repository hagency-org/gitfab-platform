//! Build and independently verify a flat, signed archive.
//! The verifier never extracts files and never accepts a key from its untrusted input.
use crate::{
    Mode, digest,
    domain::{Action, Decision, Deployment, Job, Run, Stage},
    is_digest, is_sha,
    store::Store,
};
use anyhow::{Context, Result, bail, ensure};
use flate2::{Compression, bufread::GzDecoder, write::GzEncoder};
use gitfab_events::{canonical, identity, ledger::Ledger, schema, sign::Keyring};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Read, Write},
    path::Path,
};

const LIMIT: usize = 64 * 1024 * 1024;
const FORMAT: &str = "gitfab.evidence.v1";
pub(crate) type Files = BTreeMap<String, Vec<u8>>;

#[cfg(test)]
mod tests;

fn check_name(name: &str) -> Result<()> {
    ensure!(
        !name.starts_with('.')
            && !name.is_empty()
            && name.len() < 155
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b)),
        "unsupported filename"
    );
    Ok(())
}
pub(crate) fn bytes(path: &Path) -> Result<Vec<u8>> {
    let m = path.symlink_metadata()?;
    ensure!(
        m.is_file() && m.len() <= LIMIT as u64,
        "not a regular evidence file"
    );
    Ok(fs::read(path)?)
}
fn get<'a>(files: &'a Files, name: &str) -> Result<&'a [u8]> {
    files
        .get(name)
        .map(Vec::as_slice)
        .with_context(|| format!("missing {name}"))
}
fn read(files: &Files, name: &str) -> Result<Value> {
    Ok(serde_json::from_slice(get(files, name)?)?)
}
fn put(files: &mut Files, name: &str, json: &Value) -> Result<()> {
    files.insert(
        name.into(),
        (canonical::canonical(json)? + "\n").into_bytes(),
    );
    Ok(())
}
fn manifest_files(files: &Files) -> Value {
    Value::Array(
        files
            .iter()
            .filter(|(n, _)| n.as_str() != "manifest.json")
            .map(
                |(name, raw)| json!({"path":name,"size":raw.len(),"sha256":canonical::sha256(raw)}),
            )
            .collect(),
    )
}
fn keyring(keys: &Path, who: &str) -> Result<Keyring> {
    let mut ring = Keyring::default();
    ring.insert(
        who,
        std::str::from_utf8(&bytes(&keys.join(format!("{who}.pub")))?)?.trim(),
    )?;
    Ok(ring)
}

fn verify_transition(
    before: Option<Run>,
    state: &Value,
    now: &Run,
    t: &Value,
    m: &Value,
) -> Result<()> {
    let actor = t["actor_id"].as_str().context("actor")?;
    let n = now.version;
    if now.module_plan.is_some() {
        ensure!(
            t["modules"] == json!(now.module_cards()),
            "inconsistent module progress"
        );
    }

    if let Some(mut before) = before {
        let action: Action = serde_json::from_value(state["operation"].clone())?;
        let change = before.advance(
            &action,
            actor,
            t["request_id"].as_str().context("request")?,
            now.updated_ms,
        )?;
        ensure!(
            json!(before) == state["state"]
                && change.delta == m["token_delta"]
                && change.action == m["action"]
                && change.phase == t["phase"]
                && change.status == t["status"],
            "invalid transition at revision {n}"
        );
    } else {
        ensure!(
            now.stage == Stage::AwaitingSpec
                && now.spec.approved_by.is_none()
                && now.spec.revision == 1
                && now.tokens == 1
                && now.input.sender == actor
                && now.id == Run::id_for(&now.input)?
                && state["operation"] == json!(now.input)
                && m["action"] == "task_created"
                && m["token_delta"] == 1,
            "invalid start"
        );
    }
    Ok(())
}

fn check_ledger(files: &Files, run: &Run, events: &str) -> Result<Value> {
    let mut ledger = Ledger::default();
    ensure!(
        ledger.read(events, 1).is_empty() && ledger.duplicates == 0,
        "invalid event lines"
    );
    let summary = ledger
        .summary()
        .map_err(|_| anyhow::anyhow!("invalid ledger"))?;
    ensure!(
        summary == read(files, "ledger.json")? && summary["token_total"] == run.tokens,
        "ledger does not reconcile"
    );
    Ok(summary)
}

fn check_context(now: &Run, run: &Run, n: u32) -> Result<()> {
    ensure!(
        now.id == run.id
            && now.version == n
            && now.mode == run.mode
            && now.order == run.order
            && now.input == run.input
            && now.project == run.project,
        "context changed at revision {n}"
    );
    ensure!(
        now.spec.digest == digest(&(&now.id, &now.project, now.spec.revision, &now.spec.body))?,
        "Spec digest mismatch"
    );
    let order = run.order.as_ref();
    now.check_order(
        order.map(|o| &o.agents),
        order.and_then(|o| o.review_room.as_deref()),
    )?;
    Ok(())
}

// Only the signed task/memory pair determines which action happened at a
// revision. In particular a snapshot must not hide a published change as
// an internal readback, even if the observation list omits the same change.
fn check_event_row(row: &Value, revision: u32, task: &Value, memory: &Value) -> Result<()> {
    ensure!(
        row["revision"] == revision
            && row["event_id"] == task["event_id"]
            && row["action"] == memory["action"]
            && row["delta"] == memory["token_delta"]
            && row["phase"] == task["phase"]
            && row["status"] == task["status"]
            && row["at"] == task["timestamp"]
            && row["actor"] == task["actor_id"]
            && row["digest"] == task["signature"]["payload_digest"]
            && row["signature"] == task["signature"]["signature_base64"]
            && row["key_event"] == json!(schema::key_event_type(task)),
        "task event index differs from signed history at revision {revision}"
    );
    Ok(())
}

fn check_history(files: &Files, run: &Run, ring: &Keyring, history: &[Value]) -> Result<Value> {
    let events = std::str::from_utf8(get(files, "events.jsonl")?)?;
    let context = std::str::from_utf8(get(files, "context.jsonl")?)?;
    let summary = check_ledger(files, run, events)?;
    let rows: Vec<Value> = events
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<_, _>>()?;
    let mut iter = rows.iter();
    let mut previous = run.project.prd_digest.clone();
    let mut seen = BTreeSet::new();
    let mut last: Option<Run> = None;
    let mut n = 0u32;
    for line in context.lines() {
        n += 1;
        let state: Value = serde_json::from_str(line)?;
        let now: Run = serde_json::from_value(state["state"].clone())?;
        check_context(&now, run, n)?;
        if let Some(observation) = state["operation"].get("browser_check") {
            let evidence: crate::production::recheck::Evidence =
                serde_json::from_value(observation.clone())?;
            evidence.verify_report(get(files, &format!("tests-{}.json", evidence.round()))?)?;
        }
        let output = digest(&state)?;
        let t = iter.next().context("missing task event")?;
        let m = iter.next().context("missing memory event")?;
        ensure!(
            t["schema_version"] == schema::TASK && m["schema_version"] == schema::MEMORY,
            "invalid history order"
        );
        let id = format!("{}-{n}", run.id);
        ensure!(
            t["event_id"] == id
                && m["event_id"] == format!("{id}-memory")
                && t["actor_id"] == m["contributor"]
                && t["project_id"] == run.project.id
                && m["project"] == run.project.id
                && t["spec_ref"] == now.spec.digest
                && t["spec_revision"] == now.spec.revision
                && t["matrix_room_id"] == run.input.room
                && t["matrix_thread_event_id"] == run.input.root
                && m["spec"] == now.spec.digest
                && t["phase"] == m["module"]
                && t["timestamp"] == m["timestamp"],
            "wrong task binding at {n}"
        );
        for e in [t, m] {
            ring.verify(e)?;
            ensure!(
                e["task_id"] == run.id
                    && e["input_digest"] == previous
                    && e["output_digest"] == output,
                "chain failed at revision {n}"
            );
        }
        let entry = history
            .get((n - 1) as usize)
            .context("missing task revision")?;
        check_event_row(entry, n, t, m)?;
        let actor = t["actor_id"].as_str().context("actor")?;
        let mut batch = vec![t, m];
        if let Some(event) = schema::key_event_type(t) {
            let identity = iter.next().context("missing identity record")?;
            let role = if actor == run.input.sender {
                "human"
            } else if actor.starts_with("agent/") {
                "agent"
            } else {
                "system"
            };
            let expected = identity::for_event(
                t,
                &format!("{id}-identity"),
                t["timestamp"].as_str().context("date")?,
                role,
            );
            ensure!(
                expected.as_ref() == Some(identity),
                "identity binding mismatch"
            );
            seen.insert(event);
            batch.push(identity);
        }
        previous = digest(&batch)?;
        verify_transition(last.take(), &state, &now, t, m)?;
        last = Some(now);
    }
    ensure!(
        iter.next().is_none() && n == run.version && json!(last) == json!(run),
        "unexpected end of history"
    );
    ensure!(
        schema::KEY_EVENT_TYPES.iter().all(|k| seen.contains(k)),
        "missing required event classes"
    );
    Ok(summary)
}

fn check_deployment(
    files: &Files,
    run: &Run,
    keys: &Keyring,
    d: &Deployment,
    job: Job,
) -> Result<()> {
    let prefix = crate::receipt::prefix(job)?;
    let receipt = crate::receipt::verify(run, job, d, keys, |name| read(files, name))?;
    let filename = receipt["sbom_ref"]
        .as_str()
        .and_then(|s| s.strip_prefix("sbom/"))
        .context("no SBOM reference")?;
    check_name(filename)?;
    let name = format!("{prefix}{filename}");
    let body = get(files, &name)?;
    let hash = canonical::sha256(body);
    let sig = read(files, &format!("{name}.sig"))?;
    keys.verify(&sig)?;
    ensure!(
        sig["schema_version"] == gitfab_runner::SBOM_ATTESTATION
            && sig["image_digest"] == d.image
            && sig["sbom_digest"] == hash
            && hash == d.sbom_digest
            && sig["tag"] == d.tag
            && sig["commit_sha"] == d.sha
            && sig["project_id"] == run.project.id
            && sig["sbom_ref"] == receipt["sbom_ref"]
            && sig["runner_id"] == receipt["runner_id"],
        "SBOM attestation mismatch"
    );
    ensure!(
        sig["base_images"].as_array().is_some_and(|a| !a.is_empty()
            && a.iter()
                .all(|v| v["digest"].as_str().is_some_and(is_digest))),
        "base image has no digest"
    );
    let spdx: Value = serde_json::from_slice(body)?;
    if job != Job::Rollback {
        let tests = read(files, &format!("tests-{}.json", run.round))?;
        if let Some(graph) = tests.get("cargo") {
            gitfab_runner::verify_inventory(&spdx, graph).map_err(anyhow::Error::msg)?;
        }
    }
    ensure!(
        spdx["spdxVersion"]
            .as_str()
            .is_some_and(|v| v.starts_with("SPDX-")),
        "bad SPDX"
    );
    ensure!(
        get(files, &format!("{name}.sha256"))?
            == format!("{}  {filename}\n", &hash[7..]).as_bytes(),
        "SBOM checksum mismatch"
    );
    Ok(())
}

/// Inspect only regular release files under source/, without unpacking the nested tar.
/// The release must actually contain the frozen PRD and the lockfile used for its inventory.
pub(crate) fn check_source(archive: &[u8], run: &Run, tests: &Value) -> Result<()> {
    use std::path::Component;
    let mut tar = tar::Archive::new(GzDecoder::new(archive).take((LIMIT + 1) as u64));
    let mut names = BTreeSet::new();
    let mut source = BTreeMap::new();
    let mut expected = BTreeMap::from([("source/PRD.md", run.project.prd_digest.as_str())]);
    if let Some(graph) = tests.get("cargo") {
        expected.insert(
            "source/Cargo.lock",
            graph["lock_digest"].as_str().context("no lock digest")?,
        );
    } else {
        ensure!(
            run.mode == Mode::Rehearsal,
            "missing live dependency inventory"
        );
    }
    let mut size = 0;
    for entry in tar.entries()? {
        let mut entry = entry?;
        let kind = entry.header().entry_type();
        if kind.is_pax_global_extensions() {
            continue;
        }
        let path = entry.path()?.into_owned();
        ensure!(
            path.starts_with("source")
                && path.components().all(|c| matches!(c, Component::Normal(_)))
                && path.to_str().is_some_and(|s| !s.contains('\\'))
                && names.insert(path.clone())
                && names.len() <= 4096,
            "unsafe or repeated archive entry"
        );
        if kind.is_dir() {
            continue;
        }
        size += usize::try_from(entry.size().min((LIMIT + 1) as u64))?;
        ensure!(kind.is_file() && size <= LIMIT, "invalid release entry");
        let name = path.to_str().context("invalid path")?;
        let expected_file = expected.remove(name);
        if run.project.production.is_some() || expected_file.is_some() {
            let mut data = Vec::new();
            entry.read_to_end(&mut data)?;
            let digest = canonical::sha256(&data);
            ensure!(
                expected_file.is_none_or(|want| want == digest),
                "frozen release input mismatch"
            );
            let key = name
                .strip_prefix("source/")
                .context("invalid source path")?;
            ensure!(
                source.insert(key.to_owned(), digest).is_none(),
                "repeated source path"
            );
        }
    }
    if let Some(pin) = &run.project.production {
        pin.check_source(&source, &tests["project_ci"])?;
    }
    ensure!(
        expected.is_empty()
            && [
                "source/Dockerfile",
                "source/Cargo.toml",
                "source/src/main.rs"
            ]
            .iter()
            .all(|p| names.contains(Path::new(p))),
        "incomplete source archive"
    );
    Ok(())
}

fn check_readback<'a>(run: &Run, snapshot: &'a Value) -> Result<&'a [Value]> {
    let history = snapshot["events"]
        .as_array()
        .context("task event index missing")?;
    ensure!(history.len() == run.version as usize, "missing task events");
    if run.input.matrix {
        ensure!(
            snapshot["board_id"]
                .as_str()
                .is_some_and(|v| v.starts_with("tsk_"))
                && history.iter().all(|e| e["action"] == "readback_verified"
                    || (e["comment"].as_str().is_some_and(|v| v.starts_with("cmt_"))
                        && e["thread"].as_str().is_some_and(|v| v.starts_with('$')))),
            "missing Hagency readback"
        );
    }
    Ok(history)
}

fn count_cases(tests: &Value) -> Result<u64> {
    let mut passed = 0;
    for section in tests["blackbox"]["sections"]
        .as_object()
        .context("no black box results")?
        .values()
    {
        ensure!(section["failed"] == json!([]), "failing black box case");
        passed += section["passed"].as_u64().context("no number of tests")?;
    }
    ensure!(passed > 0, "empty test run");
    Ok(passed)
}

fn check_pull_request(files: &Files, run: &Run, tests: &Value) -> Result<()> {
    let b = run.build.as_ref().context("missing build")?;
    let review = run.review.as_ref().context("missing review")?;
    let release = run.release.as_ref().context("missing release")?;
    let pr = read(files, &format!("comparison-{}.json", run.round))?;
    if run.project.production.is_some() {
        ensure!(
            release.files.contains_key("integration.json"),
            "missing signed merge record"
        );
        run.check_integration(&pr, &read(files, "integration.json")?, tests)?;
    }
    match run.mode {
        Mode::Rehearsal => ensure!(
            pr["head"] == b.sha && pr["base"] == run.project.baseline && pr["mode"] == "rehearsal",
            "wrong local branch"
        ),
        Mode::Live => {
            ensure!(
                pr["headSha"] == b.sha && pr["url"] == b.pr && run.input.matrix,
                "wrong PR"
            );
            serde_json::from_value::<crate::domain::ModelCall>(tests["agent"].clone())?
                .validate("implementer")?;
            review
                .agent
                .as_ref()
                .context("missing reviewer")?
                .validate("reviewer")?;
        }
    }
    Ok(())
}

fn verify_files(files: &Files, keys: &Path) -> Result<Value> {
    let manifest = read(files, "manifest.json")?;
    let workshop = keyring(keys, "workshop")?;
    let runner = keyring(keys, "runner")?;
    workshop.verify(&manifest)?;
    ensure!(
        manifest["schema_version"] == FORMAT && manifest["files"] == manifest_files(files),
        "manifest check failed"
    );
    for name in ["workshop.pub", "runner.pub"] {
        ensure!(
            get(files, name)? == bytes(&keys.join(name))?,
            "pinned public key differs from copy"
        );
    }
    let snapshot = read(files, "task.json")?;
    let run: Run = serde_json::from_value(snapshot["run"].clone())?;
    ensure!(
        manifest["run"] == run.id
            && manifest["project"] == run.project.id
            && manifest["mode"] == json!(run.mode)
            && snapshot["pending"] == 0
            && matches!(run.stage, Stage::Complete | Stage::RolledBack),
        "incomplete run"
    );
    let history = check_readback(&run, &snapshot)?;
    let summary = check_history(files, &run, &workshop, history)?;
    let b = run.build.as_ref().context("no build")?;
    let review = run.review.as_ref().context("no review")?;
    let release = run.release.as_ref().context("no release")?;
    let deployment = run.deployment.as_ref().context("no deployment")?;
    ensure!(
        b.tests_passed
            && review.verdict == Decision::Approve
            && is_sha(&b.sha)
            && review.sha == b.sha
            && release.sha == b.sha
            && deployment.sha == b.sha
            && release.tag == deployment.tag
            && release.archive_digest == canonical::sha256(get(files, "release.tar.gz")?)
            && json!(review) == read(files, &format!("review-{}.json", run.round))?,
        "invalid reviewed release"
    );
    for (file, digest) in &release.files {
        check_name(file)?;
        ensure!(
            canonical::sha256(get(files, file)?) == *digest,
            "changed release file {file}"
        );
    }
    let report = get(files, &format!("tests-{}.json", run.round))?;
    let tests: Value = serde_json::from_slice(report)?;
    ensure!(
        b.report_digest == canonical::sha256(report)
            && tests["sha"] == b.sha
            && tests["tested_image"] == deployment.image
            && tests["spec_digest"] == run.spec.digest
            && tests["cases_digest"] == run.project.tests_digest
            && tests["exit_code"] == 0
            && tests["passed"] == true
            && tests["blackbox"]["ok"] == true,
        "test report or deployed image differs"
    );
    check_source(get(files, "release.tar.gz")?, &run, &tests)?;
    run.check_report(b, &tests)?;
    let passed = count_cases(&tests)?;
    check_pull_request(files, &run, &tests)?;
    check_deployment(files, &run, &runner, deployment, Job::Deploy)?;
    if let Some(d) = &run.rollback {
        check_deployment(files, &run, &runner, d, Job::Rollback)?;
    }
    if let Some(d) = &run.restored {
        check_deployment(files, &run, &runner, d, Job::Restore)?;
    }
    ensure!(
        (run.stage == Stage::RolledBack) == (run.rollback.is_some() && run.restored.is_none())
            && (run.restored.is_none() || run.rollback.is_some()),
        "missing rollback result"
    );
    let mut report = json!({"ok":true,"run":run.id,"project":run.project.id,"mode":run.mode,"board_id":snapshot["board_id"],
        "stage":run.stage,"version":release.tag,"sha":b.sha,"image":deployment.image,"image_ref":deployment.image_ref,
        "rollback":run.rollback,"tokens":summary["token_total"],"files":files.len(),"blackbox":passed,
        "key_events":schema::KEY_EVENT_TYPES,"ledger_digest":summary["ledger_digest"]});
    if let Some(plan) = &run.module_plan {
        let ids: Vec<String> = serde_json::from_value(snapshot["subtasks"].clone())?;
        let parent = snapshot["board_id"]
            .as_str()
            .context("no parent for module tasks")?;
        crate::store::modules::binding(&run, parent, &ids)?;
        report["module_plan"] = json!(digest(plan)?);
        report["subtasks"] = json!(ids);
    }
    if let Some(d) = &run.restored {
        report["restored"] = json!(d);
    }
    Ok(report)
}

fn collect(store: &Store, id: &str) -> Result<Files> {
    let snap = store.snapshot(id)?;
    let run = &snap.run;
    ensure!(
        matches!(run.stage, Stage::Complete | Stage::RolledBack) && snap.pending == 0,
        "not ready to export"
    );
    let (ledger, events, context) = store.verify(id)?;
    ensure!(
        store.git_matches(id, &events, &context)?,
        "Git history has not been committed"
    );
    let mut files = Files::new();
    files.insert("events.jsonl".into(), events.into_bytes());
    files.insert("context.jsonl".into(), context.into_bytes());
    let mut task = json!(snap);
    if run.module_plan.is_some() {
        let parent = snap.board_id.as_deref().context("missing parent task")?;
        task["subtasks"] = json!(
            store
                .module_ids(run, parent)?
                .context("missing module binding")?
        );
    }
    put(&mut files, "task.json", &task)?;
    put(&mut files, "ledger.json", &ledger)?;
    for name in ["workshop.pub", "runner.pub"] {
        files.insert(name.into(), bytes(&store.home.join("keys").join(name))?);
    }
    let dir = store.home.join("artifacts").join(id);
    let mut include = |name: &str| -> Result<()> {
        check_name(name)?;
        files.insert(name.into(), bytes(&dir.join(name))?);
        Ok(())
    };
    for n in 0..=run.round {
        for (prefix, ext) in [
            ("tests", "json"),
            ("review", "json"),
            ("comparison", "json"),
            ("changes", "diff"),
        ] {
            include(&format!("{prefix}-{n}.{ext}"))?;
        }
    }
    for name in ["release.tar.gz", "release.md", "install.sh"] {
        include(name)?;
    }
    if run.project.production.is_some() {
        include("integration.json")?;
    }
    for prefix in if run.restored.is_some() {
        &["", "rollback-", "restore-"][..]
    } else if run.rollback.is_some() {
        &["", "rollback-"][..]
    } else {
        &[""][..]
    } {
        let name = format!("{prefix}receipt.json");
        include(&name)?;
        let value: Value = serde_json::from_slice(&bytes(&dir.join(name))?)?;
        let sbom = value["sbom_ref"]
            .as_str()
            .and_then(|s| s.strip_prefix("sbom/"))
            .context("SBOM name")?;
        check_name(sbom)?;
        ensure!(sbom.ends_with(".spdx.json"), "bad SBOM name");
        for suffix in ["", ".sha256", ".sig"] {
            include(&format!("{prefix}{sbom}{suffix}"))?;
        }
    }
    ensure!(
        files.values().map(Vec::len).sum::<usize>() < LIMIT,
        "archive too large"
    );
    let manifest = json!({"schema_version":FORMAT,"run":id,"project":run.project.id,"mode":run.mode,"files":manifest_files(&files)});
    put(
        &mut files,
        "manifest.json",
        &store.sign_manifest(&manifest)?,
    )?;
    Ok(files)
}

/// Verify the current evidence without writing to disk.
///
/// # Errors
/// Fails if any required artifact has changed or has yet to be published.
pub fn inspect(store: &Store, id: &str) -> Result<Value> {
    let files = collect(store, id)?;
    verify_files(&files, &store.home.join("keys"))
}

/// Build a signed archive with deterministic names, file modes and timestamps.
///
/// # Errors
/// Rejects an incomplete, uncommitted or inconsistent run.
pub fn archive(store: &Store, id: &str) -> Result<Vec<u8>> {
    let files = collect(store, id)?;
    verify_files(&files, &store.home.join("keys"))?;
    let mut tar = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    for (name, data) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(if name == "install.sh" { 0o700 } else { 0o600 });
        header.set_cksum();
        tar.append_data(&mut header, name, data.as_slice())?;
    }
    Ok(tar.into_inner()?.finish()?)
}

/// Verify an existing archive against independent trust anchors.
///
/// # Errors
/// Rejects non-regular files, oversized input, invalid signatures or inconsistent metadata.
pub fn check_file(path: &Path, keys: &Path) -> Result<Value> {
    check(&bytes(path)?, keys)
}

/// Replay a signed archive without unpacking the source tree.
///
/// # Errors
/// Fails on malformed entries, contradictory records or invalid signatures.
pub fn check(data: &[u8], keys: &Path) -> Result<Value> {
    verified_contents(data, keys).map(|(summary, _)| summary)
}

/// Keep the verified bytes for offline readers. Never reopen a user-supplied path after checking.
pub(crate) fn verified_contents(data: &[u8], keys: &Path) -> Result<(Value, Files)> {
    ensure!(data.len() <= LIMIT, "archive too large");
    let gz = GzDecoder::new(data);
    let mut archive = tar::Archive::new(gz.take((LIMIT + 131_072) as u64));
    let mut files = Files::new();
    let mut remaining = LIMIT;
    for entry in archive.entries()? {
        let mut entry = entry?;
        ensure!(
            entry.header().entry_type().is_file() && files.len() < 100,
            "unexpected archive entry"
        );
        let name = entry
            .path()?
            .to_str()
            .context("invalid file name")?
            .to_owned();
        check_name(&name)?;
        let size = usize::try_from(entry.size())?;
        remaining = remaining.checked_sub(size).context("archive too large")?;
        let mut raw = Vec::new();
        entry.read_to_end(&mut raw)?;
        ensure!(
            raw.len() == size && files.insert(name, raw).is_none(),
            "bad archive member"
        );
    }
    // Read through the gzip trailer to detect partial downloads and appended archives.
    let mut rest = archive.into_inner();
    let mut padding = Vec::new();
    rest.read_to_end(&mut padding)?;
    ensure!(
        rest.limit() > 0
            && padding.iter().all(|&b| b == 0)
            && rest.into_inner().into_inner().is_empty(),
        "corrupted gzip trailer"
    );
    Ok((verify_files(&files, keys)?, files))
}

/// Write a verified archive to a new file.
///
/// # Errors
/// Refuses existing files and incomplete runs, and propagates verification and I/O errors.
pub fn export(store: &Store, id: &str, path: &Path) -> Result<Value> {
    use std::os::unix::fs::OpenOptionsExt;
    let data = archive(store, id)?;
    let mut report = check(&data, &store.home.join("keys"))?;
    report["bundle_digest"] = json!(canonical::sha256(&data));
    if path.exists() {
        if bytes(path)? == data {
            return Ok(report);
        }
        bail!("different file exists; select a new output path");
    }
    let mut out = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)?;
    out.write_all(&data)?;
    out.sync_all()?;
    Ok(report)
}

/// Bind an additional deployment target to a verified, currently healthy production release.
///
/// # Errors
/// Rejects non-production, rolled-back, unapproved, unsigned or inconsistent archives.
pub fn target_proof(archive: &Path, keys: &Path, publisher: &Path) -> Result<Value> {
    let data = bytes(archive)?;
    let (_, files) = verified_contents(&data, keys)?;
    let r: Run = serde_json::from_value(read(&files, "task.json")?["run"].clone())?;
    let build = r.build.as_ref().context("no build")?;
    let release = r.release.as_ref().context("no release")?;
    let live = r.current_deployment().context("no deployment")?;
    ensure!(
        r.mode == Mode::Live
            && r.project.production.is_some()
            && r.stage == Stage::Complete
            && r.input.matrix
            && r.order.is_some()
            && live.healthy
            && live.tag == release.tag
            && live.sha == build.sha
            && live.image_ref.contains("@sha256:")
            && publisher.symlink_metadata()?.is_file(),
        "requires a healthy and fully verified production release"
    );
    let key = gitfab_events::sign::Key::load(publisher, "publisher")?;
    for name in ["workshop.pub", "runner.pub"] {
        ensure!(
            std::str::from_utf8(&bytes(&keys.join(name))?)?.trim() != key.public_base64(),
            "publication must use an independent key"
        );
    }
    Ok(key.sign(&json!({"schema_version":"gitfab.target-release.v1","project":r.project.id,
        "task":r.id,"spec":r.spec.digest,"tag":release.tag,"sha":build.sha,"report":build.report_digest,
        "release":release.archive_digest,"archive":canonical::sha256(&data),"source_sbom":live.sbom_digest,
        "image":live.image_ref}),"keys/publisher.pub")?)
}
