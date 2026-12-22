//! Serial supervisor. Never start work from a rendered page or a WebSocket connection.
use crate::{
    Mode,
    domain::{Action, Deployment, Job, Run, Stage},
    store::Store,
};
use anyhow::{Context, Result, bail, ensure};
use gitfab_events::{canonical::sha256, sign::Keyring};
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

pub(crate) fn root() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("GITFAB_ROOT") {
        let path = PathBuf::from(dir).canonicalize()?;
        ensure!(
            path.join("scripts/job.py").is_file(),
            "missing scripts/job.py"
        );
        return Ok(path);
    }
    let executable = std::env::current_exe()?;
    // Discover the installed tree relative to the binary, never the initiating shell's CWD.
    executable
        .ancestors()
        .skip(1)
        .take(4)
        .find(|path| {
            path.join("scripts/job.py").is_file()
                && path.join("acceptance/worksheet.json").is_file()
        })
        .map(Path::to_path_buf)
        .context("set GITFAB_ROOT to the installed workshop directory")
}
fn read_result(path: &Path, expected: &Deployment, store: &Store) -> Result<()> {
    let receipt: Value = serde_json::from_slice(&fs::read(path)?)?;
    let mut keys = Keyring::default();
    keys.insert(
        "runner",
        fs::read_to_string(store.home.join("keys/runner.pub"))?.trim(),
    )?;
    gitfab_events::schema::validate(&receipt)?;
    keys.verify(&receipt)?;
    ensure!(
        receipt["release_id"] == expected.receipt_id
            && receipt["tag"] == expected.tag
            && receipt["commit_sha"] == expected.sha
            && receipt["sbom_digest"] == expected.sbom_digest
            && receipt["image_digest"] == expected.image
            && receipt["image_ref"] == expected.image_ref
            && receipt["healthcheck"]["result"] == "passed"
            && receipt["healthcheck"]["git_sha"] == expected.sha,
        "receipt mismatch"
    );
    Ok(())
}
fn parse_result(store: &Store, run: &Run, job: Job, bytes: &[u8]) -> Result<Action> {
    let dir = store.home.join("artifacts").join(&run.id);
    Ok(match job {
        Job::Execute => {
            let b: crate::domain::Build = serde_json::from_slice(bytes)?;
            let data = fs::read(dir.join(format!("tests-{}.json", run.round)))?;
            let tests: Value = serde_json::from_slice(&data)?;
            ensure!(
                sha256(&data) == b.report_digest
                    && tests["sha"] == b.sha
                    && tests["spec_digest"] == run.spec.digest
                    && tests["cases_digest"] == run.project.tests_digest
                    && tests["passed"] == b.tests_passed,
                "unbound report"
            );
            if run.mode == Mode::Live {
                serde_json::from_value::<crate::domain::ModelCall>(tests["agent"].clone())?
                    .validate("implementer")?;
            }
            Action::Built(b)
        }
        Job::Review => Action::Reviewed(serde_json::from_slice(bytes)?),
        Job::Release => {
            let r: crate::domain::Release = serde_json::from_slice(bytes)?;
            ensure!(
                sha256(&fs::read(dir.join("release.tar.gz"))?) == r.archive_digest,
                "archive digest mismatch"
            );
            for (name, digest) in &r.files {
                ensure!(
                    name.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
                        && !name.starts_with('.'),
                    "bad release path"
                );
                let path = dir.join(name);
                ensure!(
                    path.symlink_metadata()?.is_file() && sha256(&fs::read(path)?) == *digest,
                    "release file changed"
                );
            }
            Action::Released(r)
        }
        Job::Deploy | Job::Rollback => {
            let d: Deployment = serde_json::from_slice(bytes)?;
            let path = dir.join(if job == Job::Deploy {
                "receipt.json"
            } else {
                "rollback-receipt.json"
            });
            read_result(&path, &d, store)?;
            if job == Job::Deploy {
                Action::Deployed(d)
            } else {
                Action::Reverted(d)
            }
        }
    })
}

fn run_adapter(store: &Store, run: &Run, job: Job) -> Result<Action> {
    let bin = std::env::current_exe()?
        .parent()
        .context("bin directory")?
        .to_owned();
    ensure!(
        bin.join("gitfab-runner").is_file(),
        "build all binaries with cargo build --workspace"
    );
    if run.mode == Mode::Live {
        ensure!(
            std::env::var("GITFAB_LIVE_WRITE").as_deref() == Ok("authorized"),
            "external writes disabled"
        );
    }
    let source = root()?;
    let mut process = Command::new("python3");
    process
        .args(["-B"])
        .arg(source.join("scripts/job.py"))
        .arg(&store.home)
        .arg(bin)
        .current_dir(&source);
    let (exit, bytes) = run_bounded(
        &mut process,
        &serde_json::to_vec(run)?,
        Duration::from_secs(store.config.timeout_secs),
    )?;
    ensure!(
        exit.success(),
        "{} 执行失败，检查本机 logs/{}-{}.log",
        job.name(),
        run.id,
        run.version
    );
    parse_result(store, run, job, &bytes)
}

pub(crate) fn run_bounded(
    process: &mut Command,
    input: &[u8],
    timeout: Duration,
) -> Result<(std::process::ExitStatus, Vec<u8>)> {
    process
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0);
    let mut child = process.spawn()?;
    let group = rustix::process::Pid::from_raw(i32::try_from(child.id())?).context("PID")?;
    let mut out = child.stdout.take().context("output")?;
    let reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        out.by_ref().take(1_048_576).read_to_end(&mut bytes)?;
        Ok::<_, std::io::Error>(bytes)
    });
    let sent = child.stdin.take().context("job input")?.write_all(input);
    let started = Instant::now();
    let exit = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if started.elapsed() >= timeout || sent.is_err() {
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
            let _ = child.wait();
            bail!("执行超时或输入失败，请核对外部操作后再恢复");
        }
        thread::sleep(Duration::from_millis(120));
    };
    let bytes = reader
        .join()
        .map_err(|_| anyhow::anyhow!("job output interrupted"))??;
    Ok((exit, bytes))
}

/// Move interrupted external work to manual inspection after a restart.
///
/// # Errors
/// Fails if an interruption cannot be durably recorded.
pub fn reconcile(store: &Store) -> Result<()> {
    for run in store.runs()? {
        store.verify(&run.id)?;
        if run.stage.active().is_some() {
            store.apply(
                &run.id,
                run.version,
                "supervisor",
                &format!("{}-lost-{}", run.id, run.version),
                Action::Interrupted {
                    reason: "进程重启，前次执行结果未知。请核对分支、发布与容器后再恢复。".into(),
                },
            )?;
        }
        store.sync_git(&run.id)?;
    }
    Ok(())
}
fn actor(job: Job, mode: Mode) -> &'static str {
    match (job, mode) {
        (Job::Execute, Mode::Rehearsal) => "agent/fixture",
        (Job::Review, Mode::Rehearsal) => "agent/rules",
        (Job::Execute, Mode::Live) => "agent/implementer",
        (Job::Review, Mode::Live) => "agent/reviewer",
        (Job::Release, _) => "publisher",
        _ => "linux-runner",
    }
}

/// Execute at most one authorized step of the serial workflow.
///
/// # Errors
/// Returns an error when the next step cannot be selected, started or persisted.
pub fn work_one(store: &Store) -> Result<Option<Value>> {
    for r in store.runs()?.into_iter().rev() {
        if store.pending(&r.id)? {
            continue;
        }
        if r.stage == Stage::Reporting {
            store.sync_git(&r.id)?;
            let done = store.apply(
                &r.id,
                r.version,
                "supervisor",
                &format!("{}-reported-{}", r.id, r.version),
                Action::Reported,
            )?;
            store.sync_git(&r.id)?;
            return Ok(Some(json!({"run":done.id,"stage":done.stage})));
        }
        let Some(job) = r.stage.job() else { continue };
        store.sync_git(&r.id)?;
        let active = store.apply(
            &r.id,
            r.version,
            "supervisor",
            &format!("{}-start-{}", r.id, r.version),
            Action::Start(job),
        )?;
        store.sync_git(&r.id)?;
        let result = run_adapter(store, &active, job).and_then(|a| {
            store.apply(
                &r.id,
                active.version,
                actor(job, r.mode),
                &format!("{}-result-{}", r.id, active.version),
                a,
            )
        });
        let next = match result {
            Ok(run) => run,
            Err(error) => store.apply(
                &r.id,
                active.version,
                "supervisor",
                &format!("{}-stop-{}", r.id, active.version),
                Action::Interrupted {
                    reason: error.to_string(),
                },
            )?,
        };
        store.sync_git(&next.id)?;
        return Ok(Some(
            json!({"run":next.id,"stage":next.stage,"reason":next.reason}),
        ));
    }
    Ok(None)
}
