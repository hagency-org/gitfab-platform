//! Re-run the fixed black-box checks on a separated Linux runner. No access to
//! Matrix credentials, the coordinator's database or a writable project checkout.
use crate::{
    Mode, bundle,
    domain::{Deployment, Run, Stage},
    handoff, is_digest,
};
use anyhow::{Context, Result, ensure};
use gitfab_events::canonical::sha256;
use reqwest::{blocking::Client, redirect::Policy};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    env, fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

const LAUNCHER: &[u8] = include_bytes!("../acceptance/lib/container_check.py");
const CHECKER: &[u8] = include_bytes!("../acceptance/lib/blackbox.py");

#[derive(clap::Args)]
pub struct Options {
    /// Private folder with delivery.tar.gz, handoff.json and matrix-anchors.json.
    #[arg(long)]
    snapshot: PathBuf,
    /// Public keys from outside the snapshot.
    #[arg(long)]
    keys: PathBuf,
    /// Directory of the five fixture folders in the trusted `GitFab` checkout.
    #[arg(long)]
    fixtures: PathBuf,
    /// Project selected by the operator.
    #[arg(long)]
    project: String,
    /// Approved digest of delivery.tar.gz including the sha256: prefix.
    #[arg(long)]
    archive_digest: String,
    /// Probe the local deployment and run tests on temporary containers.
    #[arg(long)]
    execute: bool,
}

fn selection(project: &str, digest: &str, archive: &[u8], report: &Value) -> Result<()> {
    ensure!(
        matches!(
            project,
            "DEMO-01" | "DEMO-02" | "DEMO-03" | "DEMO-04" | "DEMO-05"
        ) && sha256(archive) == digest
            && report["project"] == project
            && report["ok"] == true
            && report["stage"] == "complete"
            && report["mode"] == "live",
        "expected the approved live deployment for this project"
    );
    Ok(())
}

fn verified(options: &Options) -> Result<(Run, Value)> {
    let read = |file: &str| bundle::bytes(&options.snapshot.join(file));
    let archive = read("delivery.tar.gz")?;
    let index = serde_json::from_slice(&read("handoff.json")?)?;
    let anchors = serde_json::from_slice(&read("matrix-anchors.json")?)?;
    let (report, files) =
        handoff::verified_contents(&index, &options.keys, &archive, Some(&anchors))?;
    selection(&options.project, &options.archive_digest, &archive, &report)?;
    let record = |key: &str| -> Result<Value> {
        Ok(serde_json::from_slice(
            files.get(key).context("missing signed evidence")?,
        )?)
    };
    let run: Run = serde_json::from_value(record("task.json")?["run"].take())?;
    ensure!(
        run.mode == Mode::Live
            && run.stage == Stage::Complete
            && run.input.matrix
            && run.project.production.is_some()
            && run.project.id == options.project
            && run.project.port != 0
            && run.rollback.is_some() == run.restored.is_some(),
        "not an active production run"
    );
    run.check_production_approval(
        &run.input.sender,
        run.spec.approval_event.as_deref().context("no approval")?,
    )?;
    let order = run.order.as_ref().context("no room assignment")?;
    run.check_order(Some(&order.agents), order.review_room.as_deref())?;
    run.confirm_build()?;
    let active = run
        .restored
        .as_ref()
        .or(run.deployment.as_ref())
        .context("no deployment")?;
    ensure!(
        active.healthy
            && is_digest(&active.image)
            && report["image"] == active.image
            && report["version"] == active.tag
            && report["sha"] == active.sha,
        "deployed version differs from the tested build"
    );
    let original = record(&format!("tests-{}.json", run.round))?;
    Ok((run, original["blackbox"].clone()))
}

// Reproduce setup.fixture_digest over the exact bytes that will be mounted.
// Filenames cannot come from the archive, which is never extracted.
fn copy_fixtures(source: &Path, dest: &Path, expected: &str) -> Result<()> {
    let mut todo = vec![PathBuf::new()];
    let mut records = BTreeMap::new();
    let mut size = 0;
    let mut count = 0;
    while let Some(dir) = todo.pop() {
        ensure!(
            source.join(&dir).symlink_metadata()?.is_dir(),
            "linked fixture directory"
        );
        fs::create_dir(dest.join(&dir))?;
        for entry in fs::read_dir(source.join(&dir))? {
            count += 1;
            ensure!(count <= 1024, "too many fixture entries");
            let entry = entry?;
            let path = dir.join(entry.file_name());
            if entry.file_type()?.is_dir() {
                todo.push(path);
            } else {
                let bytes = bundle::bytes(&entry.path())?;
                size += bytes.len();
                ensure!(size <= 64 * 1024 * 1024, "oversized fixture set");
                fs::write(dest.join(&path), &bytes)?;
                records.insert(path, sha256(&bytes));
            }
        }
    }
    ensure!(
        records.contains_key(Path::new("cases.json")),
        "missing cases"
    );
    let mut listing = String::new();
    for (path, digest) in records {
        listing.push_str(path.to_str().context("non-UTF8 fixture path")?);
        listing.push('\0');
        listing.push_str(&digest);
        listing.push('\n');
    }
    ensure!(
        sha256(listing.as_bytes()) == expected,
        "fixtures differ from the approved tests"
    );
    Ok(())
}

// Only the operator's local container engine is in scope. Do not forward Git,
// model or Matrix tokens to the subprocesses.
fn local(program: &str, seconds: &str) -> Result<Command> {
    let mut command = Command::new("timeout");
    command
        .args(["-k", "5", seconds, program])
        .env_clear()
        .stdin(Stdio::null());
    for key in ["PATH", "HOME", "USER", "LANG", "XDG_RUNTIME_DIR"] {
        if let Some(value) = env::var_os(key) {
            command.env(key, value);
        }
    }
    let host = env::var_os("DOCKER_HOST").unwrap_or_else(|| "unix:///var/run/docker.sock".into());
    ensure!(
        host.to_str().is_some_and(|h| h.starts_with("unix:///")),
        "use a local Docker socket"
    );
    command.env("DOCKER_HOST", host);
    Ok(command)
}

fn docker(args: &[&str]) -> Result<String> {
    let output = local("docker", "15")?.args(args).output()?;
    ensure!(output.status.success(), "local container check failed");
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}

fn endpoint(client: &Client, port: u16, path: &str) -> Result<Value> {
    let mut response = client
        .get(format!("http://127.0.0.1:{port}/{path}"))
        .send()?;
    ensure!(response.status().as_u16() == 200, "deployment probe failed");
    let mut buf = Vec::new();
    response.by_ref().take(16_385).read_to_end(&mut buf)?;
    ensure!(buf.len() <= 16_384, "unexpected probe size");
    Ok(serde_json::from_slice(&buf)?)
}

fn matches_instance(dep: &Deployment, port: u16, observed: &str) -> Result<()> {
    let ports = observed
        .strip_prefix(&format!("{} healthy true ", dep.image))
        .context("wrong or unhealthy container")?;
    ensure!(
        serde_json::from_str::<Value>(ports)?
            == json!([{"HostIp":"127.0.0.1","HostPort":port.to_string()}]),
        "unexpected port binding"
    );
    Ok(())
}

fn matches_application(dep: &Deployment, health: &Value, version: &Value) -> Result<()> {
    ensure!(
        health["status"] == "ok" && version == &json!({"version":dep.tag,"git_sha":dep.sha}),
        "unexpected deployment response"
    );
    Ok(())
}

fn probe(dep: &Deployment, port: u16) -> Result<String> {
    let id = docker(&[
        "ps",
        "-q",
        "--no-trunc",
        "--filter",
        &format!("publish={port}"),
    ])?;
    ensure!(
        id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()),
        "no unique local container"
    );
    let status = docker(&[
        "inspect",
        "--type",
        "container",
        "--format",
        r#"{{.State.StartedAt}} {{.Image}} {{.State.Health.Status}} {{.State.Running}} {{json (index .NetworkSettings.Ports "8080/tcp")}}"#,
        &id,
    ])?;
    let (started, status) = status.split_once(' ').context("missing start time")?;
    chrono::DateTime::parse_from_rfc3339(started)?;
    matches_instance(dep, port, status)?;
    let client = Client::builder()
        .no_proxy()
        .redirect(Policy::none())
        .timeout(Duration::from_secs(4))
        .build()?;
    matches_application(
        dep,
        &endpoint(&client, port, "health")?,
        &endpoint(&client, port, "version")?,
    )?;
    Ok(sha256(format!("{id}/{started}").as_bytes()))
}

fn compare(tested: &Value, current: &Value) -> Result<()> {
    let sections = current["sections"]
        .as_object()
        .context("missing test sections")?;
    ensure!(
        current == tested
            && current["ok"] == true
            && !sections.is_empty()
            && sections
                .values()
                .all(|section| section["failed"] == json!([])
                    && section["passed"].as_u64().is_some_and(|n| n > 0)),
        "fresh test result differs from the signed passing run"
    );
    Ok(())
}

fn execute(dep: &Deployment, port: u16, expected: &Value, dir: &Path) -> Result<Value> {
    ensure!(
        cfg!(all(target_os = "linux", target_arch = "x86_64")),
        "execute only on Linux x86_64"
    );
    let before = probe(dep, port)?;
    fs::write(dir.join("container_check.py"), LAUNCHER)?;
    fs::write(dir.join("blackbox.py"), CHECKER)?;
    let result = local("python3", "360")?
        .current_dir(dir)
        .args([
            "-I",
            "-B",
            "container_check.py",
            "fixtures/cases.json",
            &dep.image,
            "--release",
            &dep.tag,
            "--sha",
            &dep.sha,
        ])
        .output()?;
    ensure!(result.status.success(), "fresh black-box execution failed");
    let actual: Value = serde_json::from_slice(&result.stdout)?;
    finish(expected, &actual, &before, &probe(dep, port)?)?;
    Ok(json!({"container_digest":before,"blackbox":actual,"platform":"linux/amd64"}))
}

fn finish(expected: &Value, actual: &Value, before: &str, after: &str) -> Result<()> {
    ensure!(before == after, "container changed during the run");
    compare(expected, actual)
}

/// Verify a production handoff and, on explicit request, test the same image locally.
///
/// # Errors
/// Rejects missing or mismatched evidence, untrusted fixtures, changed deployments
/// and incomplete results. This never records a Human decision.
pub fn check(options: &Options) -> Result<Value> {
    let (run, original) = verified(options)?;
    let deployment = run
        .restored
        .as_ref()
        .or(run.deployment.as_ref())
        .context("missing deployment")?;
    let dir = tempfile::tempdir()?;
    copy_fixtures(
        &options.fixtures.join(&run.project.id),
        &dir.path().join("fixtures"),
        &run.project.tests_digest,
    )?;
    let started = chrono::Utc::now();
    let observation = if options.execute {
        Some(execute(
            deployment,
            run.project.port,
            &original,
            dir.path(),
        )?)
    } else {
        None
    };
    Ok(json!({
        "schema":"gitfab.field-check.v1","project":run.project.id,"task":run.id,"revision":run.version,
        "spec":run.spec.digest,"archive":options.archive_digest,"tests":run.project.tests_digest,
        "sha":deployment.sha,"image":deployment.image,"tag":deployment.tag,
        "launcher":sha256(LAUNCHER),"checker":sha256(CHECKER),"started_at":started,
        "finished_at":chrono::Utc::now(),"executed":observation.is_some(),"observation":observation,
    }))
}

#[cfg(test)]
mod tests;
