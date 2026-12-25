//! Bounded supervisor. Never start work from a rendered page or a WebSocket connection.
mod slots;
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

fn parse_review(run: &Run, dir: &Path, bytes: &[u8]) -> Result<crate::domain::Review> {
    let review: crate::domain::Review = serde_json::from_slice(bytes)?;
    if let Some(check) = &review.gitcode_check {
        ensure!(
            run.project
                .production
                .as_ref()
                .is_some_and(|p| p.linux() == check.is_linux())
                && run.project.backend == "gitcode"
                && review
                    .platform_review
                    .as_ref()
                    .is_some_and(|s| check.review_matches(s)),
            "unexpected GitCode evidence"
        );
        let report = fs::read(dir.join(format!("tests-{}.json", run.round)))?;
        ensure!(
            sha256(&report) == review.report_digest,
            "reviewed report changed"
        );
        let tests: Value = serde_json::from_slice(&report)?;
        check.bind_receipt(&tests["project_ci"])?;
    }
    Ok(review)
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
                let call =
                    serde_json::from_value::<crate::domain::ModelCall>(tests["agent"].clone())?;
                call.check_actor(run, "implementer")?;
                run.check_report(&b, &tests)?;
            }
            Action::Built(b)
        }
        Job::Review => Action::Reviewed(parse_review(run, &dir, bytes)?),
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
            if run.project.production.is_some() {
                let report = fs::read(dir.join(format!("tests-{}.json", run.round)))?;
                let build = run.build.as_ref().context("missing reviewed build")?;
                ensure!(
                    sha256(&report) == build.report_digest,
                    "reviewed report changed"
                );
                let tests = serde_json::from_slice(&report)?;
                let pr = serde_json::from_slice(&fs::read(
                    dir.join(format!("comparison-{}.json", run.round)),
                )?)?;
                let integration = serde_json::from_slice(&fs::read(dir.join("integration.json"))?)?;
                run.check_integration(&pr, &integration, &tests)?;
                crate::bundle::check_source(&fs::read(dir.join("release.tar.gz"))?, run, &tests)?;
            }
            Action::Released(r)
        }
        Job::Deploy | Job::Rollback | Job::Restore => {
            let d: Deployment = serde_json::from_slice(bytes)?;
            let mut keys = Keyring::default();
            keys.insert(
                "runner",
                fs::read_to_string(store.home.join("keys/runner.pub"))?.trim(),
            )?;
            crate::receipt::verify(run, job, &d, &keys, |name| {
                Ok(serde_json::from_slice(&crate::bundle::bytes(
                    &dir.join(name),
                )?)?)
            })?;
            match job {
                Job::Restore => Action::Restored(d),
                Job::Rollback => Action::Reverted(d),
                _ => Action::Deployed(d),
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
    if !exit.success()
        && run.order.is_some()
        && let Ok(failure) = serde_json::from_slice::<Value>(&bytes)
        && let Some(code) = failure["order_error"].as_str()
    {
        let message = match code {
            "delivery_offline" => "交付节点超时，请检查连接后在原讨论串恢复任务",
            "delivery_interrupted" => "远端交付中断，请核对执行节点日志与当前版本后恢复",
            "agent_spec_missing" => "执行端缺少 agent-spec 2.0.0，检查 AGENT_SPEC_BIN",
            "agent_spec_failed" => "Spec 验证器不可用或证据不完整",
            "room_timeout" => "等待 Agent 回复超时，请检查 Hagency 执行端、额度和授权",
            "room_size" => "派工资料超过单条 Matrix 消息上限，未发送",
            "room_private" => "请使用仅邀请加入、历史非公开的未加密项目房间",
            "room_member" => "房间缺少可用的 Agent，检查绑定和协调账号可见性",
            "room_paused" => "Hagency 房间、项目或 Agent 已暂停",
            "room_readback" => "独立成员无法核对原派工消息",
            "room_approval" => "无法回读原需求、确认卡或审批回复，已停止派工",
            "room_reply" => "Agent 回复格式、版本或身份不匹配，请核对派工讨论串",
            "edit_protected" => {
                "实现补丁包含只读或未授权文件，整批未写入。请核对允许修改的文件后再恢复实现。"
            }
            "edit_conflict" => {
                "补丁找不到唯一匹配的原文，整批未写入。请核对当前文件与派工版本后再恢复实现。"
            }
            "ui_scope" => "提案超出 UI 任务允许的文件范围或缺少测试",
            "ui_drift" => "UI 提案或测试报告已经变更",
            "ui_tools" => "执行端缺少 UI 语法检查工具 Node 或 rustfmt",
            _ => "Hagency 派工失败，检查协调账号、房间状态与权限",
        };
        bail!("{message}");
    }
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

/// A changed binding holds just its own order. Leave its revision untouched
/// and check the next eligible project before reporting an idle queue error.
#[cfg(test)]
pub(crate) fn next_ready(store: &Store) -> Result<Option<Run>> {
    Ok(claim(store)?.map(|(r, _)| r))
}

pub(crate) fn parallelism() -> Result<usize> {
    let raw = std::env::var_os("GITFAB_PARALLELISM");
    slots::limit(
        raw.as_ref()
            .map(|s| s.to_str().context("invalid GITFAB_PARALLELISM"))
            .transpose()?,
    )
}

fn claim(store: &Store) -> Result<Option<(Run, slots::Reservation)>> {
    let mut blocked = None;
    for r in store.runs()?.into_iter().rev() {
        if r.stage != Stage::Reporting && r.stage.job().is_none() {
            continue;
        }
        let Some(slot) = slots::reserve(&store.home, &r.project)? else {
            continue;
        };
        // Re-read AFTER reserving. Idempotent action retries must not repeat side effects.
        if store.run(&r.id)?.version != r.version || store.pending(&r.id)? {
            continue;
        }
        if r.stage == Stage::Reporting {
            return Ok(Some((r, slot)));
        }
        let Some(job) = r.stage.job() else {
            continue;
        };
        if let Err(error) = store.route_ready(&r, job) {
            blocked = Some(error.context("等待签名、资源或计量核验"));
            continue;
        }
        if r.project.production.is_some()
            && matches!(job, Job::Execute | Job::Review | Job::Release | Job::Deploy)
        {
            let check = crate::bridge::Bridge::new(store.clone())
                .and_then(|mut source| source.before_work(&r, job));
            store.mark_module_hold(&r, check.is_err())?;
            if let Err(error) = check {
                blocked = Some(error.context("工坊启动前核对未通过"));
                continue;
            }
        }
        return Ok(Some((r, slot)));
    }
    if let Some(error) = blocked {
        return Err(error);
    }
    Ok(None)
}

/// Execute at most one authorized step, keeping its project, repository and port reserved.
///
/// # Errors
/// Returns an error when the next step cannot be selected, started or persisted.
pub fn work_one(store: &Store) -> Result<Option<Value>> {
    let Some((r, _reservation)) = claim(store)? else {
        return Ok(None);
    };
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
    let job = r.stage.job().context("invalid ready stage")?;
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
        let attribution = match &a {
            Action::Built(b) => b.agent.as_deref(),
            Action::Reviewed(v) => v.agent.as_ref(),
            _ => None,
        };
        let agent = attribution
            .and_then(|a| a.room.as_ref())
            .map(|receipt| format!("agent/{}", receipt.mxid));
        let who = if active.order.is_some() && job == Job::Review && agent.is_none() {
            "supervisor"
        } else {
            agent.as_deref().unwrap_or_else(|| actor(job, r.mode))
        };
        store.apply(
            &r.id,
            active.version,
            who,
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
    Ok(Some(
        json!({"run":next.id,"stage":next.stage,"reason":next.reason}),
    ))
}
