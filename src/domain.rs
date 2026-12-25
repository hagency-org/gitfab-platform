//! State transitions are pure. An operation has to target an exact run revision.
use crate::{Config, Mode, Project, digest, is_digest, is_sha};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    AwaitingSpec,
    NeedsRevision,
    Queued,
    Executing,
    ReviewReady,
    Reviewing,
    ReleaseReady,
    Releasing,
    DeployReady,
    Deploying,
    Reporting,
    Complete,
    UiReviewed,
    Manual,
    Failed,
    RollbackReady,
    RollingBack,
    RolledBack,
    RestoreReady,
    Restoring,
}
impl Stage {
    #[must_use]
    pub fn board(self) -> &'static str {
        match self {
            Self::AwaitingSpec | Self::Queued => "todo",
            Self::ReviewReady | Self::Reviewing | Self::UiReviewed => "in_review",
            Self::Manual | Self::Failed | Self::NeedsRevision => "blocked",
            Self::Complete | Self::RolledBack => "done",
            _ => "in_progress",
        }
    }
    #[must_use]
    pub fn title(self) -> &'static str {
        match self {
            Self::AwaitingSpec => "等待确认",
            Self::NeedsRevision => "等待修改",
            Self::Queued => "待执行",
            Self::Executing => "实现与测试",
            Self::ReviewReady => "待审查",
            Self::Reviewing => "独立审查",
            Self::ReleaseReady => "待发布",
            Self::Releasing => "构建发布",
            Self::DeployReady => "待部署",
            Self::Deploying => "部署探活",
            Self::Reporting => "待回写",
            Self::Complete => "已交付",
            Self::UiReviewed => "UI 提案已审查，待人工合入与验证",
            Self::Manual => "人工介入",
            Self::Failed => "已失败",
            Self::RollbackReady => "待回退",
            Self::RollingBack => "回退验证",
            Self::RolledBack => "已回退",
            Self::RestoreReady => "待重新上线",
            Self::Restoring => "重新上线并探活",
        }
    }
    #[must_use]
    pub fn job(self) -> Option<Job> {
        match self {
            Self::Queued => Some(Job::Execute),
            Self::ReviewReady => Some(Job::Review),
            Self::ReleaseReady => Some(Job::Release),
            Self::DeployReady => Some(Job::Deploy),
            Self::RollbackReady => Some(Job::Rollback),
            Self::RestoreReady => Some(Job::Restore),
            _ => None,
        }
    }
    #[must_use]
    pub fn active(self) -> Option<Job> {
        match self {
            Self::Executing => Some(Job::Execute),
            Self::Reviewing => Some(Job::Review),
            Self::Releasing => Some(Job::Release),
            Self::Deploying => Some(Job::Deploy),
            Self::RollingBack => Some(Job::Rollback),
            Self::Restoring => Some(Job::Restore),
            _ => None,
        }
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Job {
    Execute,
    Review,
    Release,
    Deploy,
    Rollback,
    Restore,
}
impl Job {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Execute => "execute",
            Self::Review => "review",
            Self::Release => "release",
            Self::Deploy => "deploy",
            Self::Rollback => "rollback",
            Self::Restore => "restore",
        }
    }
    #[must_use]
    pub fn ready(self) -> Stage {
        match self {
            Self::Execute => Stage::Queued,
            Self::Review => Stage::ReviewReady,
            Self::Release => Stage::ReleaseReady,
            Self::Deploy => Stage::DeployReady,
            Self::Rollback => Stage::RollbackReady,
            Self::Restore => Stage::RestoreReady,
        }
    }
    fn active(self) -> Stage {
        match self {
            Self::Execute => Stage::Executing,
            Self::Review => Stage::Reviewing,
            Self::Release => Stage::Releasing,
            Self::Deploy => Stage::Deploying,
            Self::Rollback => Stage::RollingBack,
            Self::Restore => Stage::Restoring,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Intake {
    pub room: String,
    pub root: String,
    pub sender: String,
    pub project: String,
    pub request: String,
    pub matrix: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Spec {
    pub revision: u32,
    pub body: String,
    pub digest: String,
    pub expires_ms: i64,
    pub approved_by: Option<String>,
    pub approval_event: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Build {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<Box<ModelCall>>,
    pub sha: String,
    pub report_digest: String,
    pub tests_passed: bool,
    pub pr: String,
    pub checks: String,
    pub platform_review: String,
    pub branch: String,
    pub commit_url: String,
    pub report: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Approve,
    Reject,
    Blocked,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ModelCall {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room: Option<Box<crate::orders::RoomReceipt>>,
    pub role: String,
    pub model: String,
    pub requested_model: String,
    pub prompt_digest: String,
    pub response_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rationale: Option<String>,
}
impl ModelCall {
    pub(crate) fn check_actor(&self, run: &Run, role: &str) -> Result<()> {
        self.validate(role)?;
        if let Some(receipt) = &self.room {
            ensure!(
                self.model == "hagency/managed" && self.requested_model == self.model,
                "room attribution cannot claim a model"
            );
            receipt.validate(run, role)?;
        } else {
            ensure!(run.order.is_none(), "a room agent receipt is required");
        }
        Ok(())
    }

    /// Validate the role, model identifiers and request and reply digests.
    ///
    /// # Errors
    /// Returns an error on missing, unsafe or mismatched attribution.
    pub fn validate(&self, role: &str) -> Result<()> {
        if let Some(note) = &self.rationale {
            validate_text(note, 800)?;
            ensure!(
                role == "implementer" && !note.contains(['\r', '\n']) && !note.contains("://"),
                "invalid change summary"
            );
        }
        ensure!(
            self.role == role
                && is_digest(&self.prompt_digest)
                && is_digest(&self.response_digest)
                && [&self.model, &self.requested_model]
                    .iter()
                    .all(|v| !v.is_empty()
                        && v.len() <= 150
                        && v.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"._/@:-".contains(&b))),
            "invalid model attribution"
        );
        Ok(())
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Integration {
    pub common: String,
    pub head: String,
    pub target: String,
    pub spec_digest: String,
    pub incoming: Vec<String>,
    pub conflicts: Vec<String>,
}

impl Integration {
    fn check(&self, run: &Run, review: &Review, build: &Build) -> Result<()> {
        ensure!(
            run.mode == Mode::Live
                && run.project.production.is_some()
                && run.order.is_some()
                && review.verdict == Decision::Reject
                && review.agent.is_none()
                && build.tests_passed
                && self.head == build.sha
                && self.spec_digest == run.spec.digest
                && is_sha(&self.common)
                && is_sha(&self.target)
                && self.target != run.project.baseline
                && self.head != self.target
                && self.common != self.target
                && self.common != self.head,
            "wrong integration review"
        );
        let mut revised = build.clone();
        revised.checks = review.checks.clone().context("missing checks")?;
        revised.platform_review = review
            .platform_review
            .clone()
            .context("missing review status")?;
        run.check_production_review(&revised, review)?;
        for paths in [&self.incoming, &self.conflicts] {
            ensure!(
                paths.windows(2).all(|pair| pair[0] < pair[1])
                    && paths.iter().all(|name| matches!(
                        name.as_str(),
                        "src/main.rs"
                            | "src/increment.rs"
                            | "src/app.css"
                            | "src/index.html"
                            | "src/app.js"
                    )),
                "invalid integration paths"
            );
        }
        ensure!(
            self.conflicts.iter().all(|v| !self.incoming.contains(v)),
            "overlapping paths"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Review {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integration: Option<Box<Integration>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gitcode_check: Option<Box<crate::production::GitCodeCheck>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<ModelCall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform_review: Option<String>,
    pub verdict: Decision,
    pub reason: String,
    pub sha: String,
    pub report_digest: String,
    pub spec_digest: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Release {
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub files: std::collections::BTreeMap<String, String>,
    pub tag: String,
    pub sha: String,
    pub url: String,
    pub archive_digest: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Deployment {
    pub tag: String,
    pub sha: String,
    pub image: String,
    pub image_ref: String,
    pub sbom_digest: String,
    pub receipt_id: String,
    pub healthy: bool,
    pub previous: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Run {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<crate::orders::Order>,
    pub mode: Mode,
    pub input: Intake,
    pub project: Project,
    pub version: u32,
    pub stage: Stage,
    pub spec: Spec,
    pub modules: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) module_plan: Option<crate::production::modules::Plan>,
    pub round: u8,
    pub build: Option<Build>,
    pub review: Option<Review>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser_hold: Option<crate::production::recheck::Hold>,
    pub release: Option<Release>,
    pub deployment: Option<Deployment>,
    pub rollback: Option<Deployment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restored: Option<Deployment>,
    pub retry: Option<Job>,
    pub reason: Option<String>,
    pub started_ms: i64,
    pub updated_ms: i64,
    pub tokens: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Human {
    Decide {
        approve: bool,
        spec_digest: String,
        revision: u32,
    },
    Revise {
        body: String,
    },
    Recover {
        note: String,
    },
    Fail {
        note: String,
    },
    Rollback,
    Restore,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Human(Human),
    Start(Job),
    Built(Build),
    Reviewed(Review),
    BrowserCheck(Box<crate::production::recheck::Evidence>),
    Released(Release),
    Deployed(Deployment),
    Reverted(Deployment),
    Restored(Deployment),
    Interrupted { reason: String },
    Reported,
}
pub struct Change {
    pub phase: &'static str,
    pub status: &'static str,
    pub action: &'static str,
    pub delta: i64,
}
impl Change {
    #[must_use]
    pub fn created() -> Self {
        Self::new("intake", "succeeded", "task_created", 1)
    }
    pub(crate) fn new(
        phase: &'static str,
        status: &'static str,
        action: &'static str,
        delta: i64,
    ) -> Self {
        Self {
            phase,
            status,
            action,
            delta,
        }
    }
}
fn draft(project: &Project, input: &Intake) -> String {
    let checks = match project.id.as_str() {
        "DEMO-01" => {
            "GET /health 返回 200。/version 返回当前版本和提交。缺失或非法配置时退出且不泄露密钥。"
        }
        "DEMO-02" => "创建、查询、完成和删除任务。拒绝空标题和超长标题，缺失记录按约定返回错误。",
        "DEMO-03" => {
            "覆盖四类 Markdown 缺陷，给出行号、规则、严重级别与说明。相同输入重复运行结果一致。"
        }
        "DEMO-04" => {
            "冻结数据按唯一 ID 去重，按 feature、fix、docs、other 分组。重复生成正文与摘要一致。"
        }
        _ => "验证事件摘要与签名。相同记录只计一次，冲突或浮点数报错，按四个维度复算并生成报告。",
    };
    format!(
        "{} · {}\n\n需求\n{}\n\n验收标准\n{}\n\n交付约束\n基于 {} 的 {} 分支，独立工作区执行。运行锁定测试与冻结黑盒用例，独立审查通过后发布、生成 SBOM 并部署验证。\nPRD {}\n用例 {}",
        project.id,
        project.title,
        input.request,
        checks,
        project.repo,
        project.branch,
        project.prd_digest,
        project.tests_digest
    )
}
pub(crate) const REQUEST_BYTES: usize = 3000;
pub(crate) const PRODUCTION_SPEC_BYTES: usize = 9000;

#[derive(Debug, thiserror::Error)]
pub(crate) enum InvalidText {
    #[error("empty or invalid input")]
    Empty,
    #[error("text exceeds {0} UTF-8 bytes")]
    Limit(usize),
    #[error("do not submit credentials")]
    Credential,
}

fn make_spec(id: &str, p: &Project, revision: u32, body: String, now: i64) -> Result<Spec> {
    validate_text(
        &body,
        if p.production.is_some() {
            PRODUCTION_SPEC_BYTES
        } else {
            6000
        },
    )?;
    Ok(Spec {
        digest: digest(&(id, p, revision, &body))?,
        body,
        revision,
        expires_ms: now + 86_400_000,
        approved_by: None,
        approval_event: None,
    })
}
/// Validate a bounded piece of operator or agent text.
///
/// # Errors
/// Rejects empty strings, embedded NULs, excessive size and known credential markers.
pub fn validate_text(s: &str, max: usize) -> Result<()> {
    ensure!(
        !s.trim().is_empty() && !s.contains('\0'),
        InvalidText::Empty
    );
    ensure!(s.len() <= max, InvalidText::Limit(max));
    ensure!(
        ![
            "-----BEGIN PRIVATE KEY",
            "-----BEGIN OPENSSH",
            "Bearer ",
            "github_pat_",
            "ghp_"
        ]
        .iter()
        .any(|x| s.contains(x)),
        InvalidText::Credential
    );
    Ok(())
}
impl Run {
    /// Derive a stable ID for an intake message.
    ///
    /// # Errors
    /// The input must be canonically serializable.
    pub fn id_for(input: &Intake) -> Result<String> {
        let key = digest(&(input.matrix, &input.room, &input.root))?;
        Ok(format!("gf-{}", &key[7..27]))
    }
    /// Freeze the request and project configuration into a first Spec.
    ///
    /// # Errors
    /// Rejects a wrong requester, unsupported project or invalid input.
    pub fn new(config: &Config, input: Intake, now: i64) -> Result<Self> {
        ensure!(input.sender == config.owner, "not authorized");
        if input.matrix {
            ensure!(
                config
                    .hagency
                    .as_ref()
                    .is_some_and(|h| h.space.is_none() && h.room == input.room)
                    && input.root.starts_with('$'),
                "room mismatch"
            );
        } else {
            ensure!(
                config.mode == Mode::Rehearsal && input.room == "workbench",
                "live requests require Hagency"
            );
        }
        validate_text(&input.request, REQUEST_BYTES)?;
        validate_text(&input.root, 255)?;
        let project = config.project(&input.project)?.clone();
        let id = Self::id_for(&input)?;
        let ui = crate::orders::is_ui(&input.request);
        if let Some(contract) = &project.production {
            contract.validate(&project.id)?;
            ensure!(
                config.mode == Mode::Live && !ui && !config.ui_only() && config.agents().is_some(),
                "production requires a live service request with a bound team"
            );
        }
        ensure!(
            !config.ui_only() || ui,
            "UI-only profiles cannot start a service build"
        );
        let order = config.agents().cloned().map(|agents| crate::orders::Order {
            agents,
            ui,
            review_room: config.review_room().map(str::to_owned),
        });
        ensure!(
            !ui || order.is_some(),
            "UI work requires a bound Hagency team"
        );
        let body = if let Some(order) = &order {
            order.draft(&project, &input, &input.request)?
        } else {
            draft(&project, &input)
        };
        let spec = make_spec(&id, &project, 1, body, now)?;
        Ok(Self {
            id,
            order,
            mode: config.mode,
            input,
            project,
            version: 1,
            stage: Stage::AwaitingSpec,
            spec,
            modules: vec![],
            module_plan: None,
            round: 0,
            build: None,
            review: None,
            browser_hold: None,
            release: None,
            deployment: None,
            rollback: None,
            restored: None,
            retry: None,
            reason: None,
            started_ms: now,
            updated_ms: now,
            tokens: 1,
        })
    }
    #[must_use]
    pub fn request_id(&self) -> String {
        format!("{}-spec-{}", self.id, self.spec.revision)
    }
    /// Check that the candidate is still eligible for release.
    ///
    /// # Errors
    /// Rejects a missing, failed or stale build, review, or approval.
    pub fn confirm_build(&self) -> Result<()> {
        ensure!(
            self.browser_hold.is_none(),
            "waiting for the browser regression check"
        );
        self.confirm_review()
    }
    pub(crate) fn confirm_review(&self) -> Result<()> {
        let build = self.build.as_ref().context("missing build")?;
        let review = self.review.as_ref().context("missing review")?;
        ensure!(
            build.tests_passed
                && review.verdict == Decision::Approve
                && build.sha == review.sha
                && build.report_digest == review.report_digest
                && review.spec_digest == self.spec.digest,
            "unapproved build"
        );
        if self.mode == Mode::Live {
            review
                .agent
                .as_ref()
                .context("missing reviewer attribution")?
                .check_actor(self, "reviewer")?;
        }
        self.check_production_review(build, review)?;
        ensure!(
            !matches!(build.checks.as_str(), "pending" | "failure")
                && build.platform_review != "changes_requested",
            "platform not ready"
        );
        Ok(())
    }
    fn plan_modules(&self) -> Vec<String> {
        if self.ui_order() {
            vec![
                "GitFab UI 提案".into(),
                "范围与语法检查".into(),
                "独立审查".into(),
                "待人工验证".into(),
            ]
        } else {
            vec![
                format!("{} • 实现", self.project.title),
                "冻结测试".into(),
                "独立审查".into(),
                "发布与部署".into(),
            ]
        }
    }

    /// Latest verified receipt. The first deployment remains immutable.
    #[must_use]
    pub fn current_deployment(&self) -> Option<&Deployment> {
        self.restored
            .as_ref()
            .or(self.rollback.as_ref())
            .or(self.deployment.as_ref())
    }

    fn request_switch(&mut self, command: &Human, source: &str) -> Result<Change> {
        use Change as C;
        use Stage as S;
        if self.input.matrix && self.project.production.is_some() {
            ensure!(
                source.starts_with('$')
                    && source != self.input.root
                    && self.spec.approval_event.as_deref() != Some(source),
                "production switch requires a separate Matrix reply"
            );
        }
        Ok(match command {
            Human::Rollback => {
                ensure!(
                    self.stage == S::Complete
                        && self.rollback.is_none()
                        && self.restored.is_none()
                        && self
                            .deployment
                            .as_ref()
                            .is_some_and(|d| d.previous.is_some()),
                    "no previous healthy release"
                );
                self.stage = S::RollbackReady;
                C::new("deploy", "queued", "rollback_requested", 0)
            }
            Human::Restore => {
                let target = self.deployment.as_ref().context("missing release")?;
                let prior = self.rollback.as_ref().context("missing rollback")?;
                ensure!(
                    self.stage == S::RolledBack
                        && self.restored.is_none()
                        && prior.healthy
                        && target.healthy
                        && prior.receipt_id != target.receipt_id
                        && target.previous.as_ref() == Some(&prior.tag)
                        && prior.previous.as_ref() == Some(&target.tag),
                    "no verified release to restore"
                );
                self.confirm_build()?;
                self.stage = S::RestoreReady;
                C::new("deploy", "queued", "restore_requested", 0)
            }
            _ => bail!("unsupported switch"),
        })
    }
    fn recover(&mut self, note: &str, source: &str) -> Result<Change> {
        validate_text(note, 600)?;
        ensure!(self.stage == Stage::Manual, "cannot recover this stage");
        let job = self
            .retry
            .context("retry limit reached; start a new task")?;
        if self.project.production.is_some()
            && self.order.as_ref().is_some_and(|o| o.review_room.is_some())
            && matches!(job, Job::Release | Job::Review)
        {
            ensure!(
                source.starts_with('$')
                    && source != self.input.root
                    && self.spec.approval_event.as_deref() != Some(source),
                "请原需求人在交付频道回复本轮的待处理卡片"
            );
            if job == Job::Release {
                self.confirm_build()?;
            }
        }
        self.stage = job.ready();
        self.retry = None;
        self.reason = Some(note.to_owned());
        Ok(Change::new(
            if matches!(job, Job::Rollback | Job::Restore) {
                "deploy"
            } else {
                job.name()
            },
            "queued",
            "manual_resume",
            0,
        ))
    }

    fn on_human(&mut self, command: &Human, actor: &str, source: &str, now: i64) -> Result<Change> {
        use Change as C;
        use Stage as S;
        ensure!(
            actor == self.input.sender,
            "only designated Human may decide"
        );
        Ok(match command {
            Human::Decide {
                approve,
                spec_digest,
                revision,
            } => {
                ensure!(
                    self.stage == S::AwaitingSpec && self.spec.approved_by.is_none(),
                    "not awaiting approval"
                );
                ensure!(
                    *spec_digest == self.spec.digest
                        && *revision == self.spec.revision
                        && now < self.spec.expires_ms,
                    "stale or expired approval"
                );
                if *approve {
                    self.check_production_approval(actor, source)?;
                    self.spec.approved_by = Some(actor.into());
                    self.spec.approval_event = Some(source.to_owned());
                    if self.project.production.is_some() {
                        let plan = crate::production::modules::Plan::make(self)?;
                        self.modules = plan.titles();
                        self.module_plan = Some(plan);
                    } else {
                        self.modules = self.plan_modules();
                    }
                    self.stage = S::Queued;
                    C::new("plan", "succeeded", "spec_approved", 1)
                } else {
                    self.stage = S::NeedsRevision;
                    C::new("spec", "blocked", "spec_denied", 0)
                }
            }
            Human::Revise { body } => {
                ensure!(
                    matches!(self.stage, S::AwaitingSpec | S::NeedsRevision),
                    "execution already authorized"
                );
                let revised = if let Some(order) = &self.order {
                    order.draft(&self.project, &self.input, body)?
                } else {
                    body.trim().to_owned()
                };
                self.spec = make_spec(
                    &self.id,
                    &self.project,
                    self.spec.revision + 1,
                    revised,
                    now,
                )?;
                self.stage = S::AwaitingSpec;
                C::new("spec", "queued", "spec_revised", 1)
            }
            Human::Recover { note } => return self.recover(note, source),
            Human::Fail { note } => {
                validate_text(note, 600)?;
                ensure!(
                    matches!(self.stage, S::Manual | S::AwaitingSpec | S::NeedsRevision),
                    "task cannot be closed"
                );
                self.stage = S::Failed;
                self.retry = None;
                self.reason = Some(note.clone());
                C::new("plan", "failed", "closed", 0)
            }
            Human::Rollback | Human::Restore => self.request_switch(command, source)?,
        })
    }

    fn on_built(&mut self, b: &Build) -> Result<Change> {
        use Change as C;
        use Stage as S;
        ensure!(
            self.stage == S::Executing
                && is_sha(&b.sha)
                && b.sha != self.project.baseline
                && is_digest(&b.report_digest),
            "bad execution result"
        );
        ensure!(
            !b.pr.is_empty() && !b.commit_url.is_empty() && !b.report.is_empty(),
            "missing work links"
        );
        ensure!(
            matches!(
                b.checks.as_str(),
                "success" | "failure" | "none" | "pending"
            ) && matches!(
                b.platform_review.as_str(),
                "none" | "pending" | "approved" | "changes_requested"
            ),
            "unknown platform status"
        );
        if self.order.is_some() {
            b.agent
                .as_ref()
                .context("missing room implementation")?
                .check_actor(self, "implementer")?;
        } else {
            ensure!(b.agent.is_none(), "unexpected room implementation");
        }
        if self.browser_hold.is_some() {
            let previous = self.build.as_ref().context("missing previous candidate")?;
            ensure!(
                b.sha != previous.sha
                    && b.report_digest != previous.report_digest
                    && b.pr == previous.pr
                    && b.branch == previous.branch,
                "browser rework requires a new tested commit on the original PR"
            );
        }
        if let Some(plan) = self.review.as_ref().and_then(|r| r.integration.as_ref()) {
            let previous = self.build.as_ref().context("missing previous build")?;
            ensure!(
                previous.sha == plan.head
                    && b.sha != plan.head
                    && b.sha != plan.target
                    && b.report_digest != previous.report_digest,
                "conflict resolution requires a new tested commit"
            );
        }
        self.build = Some(b.clone());
        self.review = None;
        self.stage = S::ReviewReady;
        Ok(C::new(
            "execute",
            if b.tests_passed {
                "succeeded"
            } else {
                "failed"
            },
            "execution_result",
            5,
        ))
    }

    fn on_reviewed(&mut self, review: &Review) -> Result<Change> {
        use Change as C;
        use Stage as S;
        ensure!(self.stage == S::Reviewing, "not in review");
        let build = self.build.as_ref().context("no build")?;
        ensure!(
            build.sha == review.sha
                && build.report_digest == review.report_digest
                && review.spec_digest == self.spec.digest,
            "review is for a different version"
        );
        validate_text(&review.reason, 1400)?;
        if let Some(plan) = &review.integration {
            plan.check(self, review, build)?;
        } else if let Some(agent) = &review.agent {
            ensure!(
                self.mode == Mode::Live,
                "rehearsal mode cannot claim a model"
            );
            agent.check_actor(self, "reviewer")?;
        } else if self.order.is_some() {
            let failed = !build.tests_passed
                || review.checks.as_deref() == Some("failure")
                || review.platform_review.as_deref() == Some("changes_requested");
            ensure!(
                (failed && review.verdict == Decision::Reject)
                    || (!failed
                        && (review.checks.as_deref() == Some("pending")
                            || (self.project.production.is_some()
                                && (review.checks.as_deref() == Some("none")
                                    || review.platform_review.as_deref() == Some("pending"))))
                        && review.verdict == Decision::Blocked),
                "independent room reviewer required"
            );
        }
        match (&review.checks, &review.platform_review) {
            (Some(checks), Some(platform)) if self.mode == Mode::Live => {
                ensure!(
                    matches!(checks.as_str(), "success" | "failure" | "none" | "pending")
                        && matches!(
                            platform.as_str(),
                            "none" | "pending" | "approved" | "changes_requested"
                        ),
                    "unknown status"
                );
                let revised = self.build.as_mut().context("no report")?;
                revised.checks.clone_from(checks);
                revised.platform_review.clone_from(platform);
            }
            (None, None) if self.mode == Mode::Rehearsal => {}
            _ => bail!("expected current platform observations"),
        }
        self.review = Some(review.clone());
        let status = match review.verdict {
            Decision::Approve => {
                self.confirm_review()?;
                self.stage = if self.ui_order() {
                    S::UiReviewed
                } else if self.browser_hold.is_some() {
                    self.retry = None;
                    self.reason = Some(
                        "本轮独立审查通过。待原浏览器用例在新镜像上复测通过后再合入并请求发布。"
                            .to_owned(),
                    );
                    S::Manual
                } else if self.project.production.is_some() {
                    self.retry = Some(Job::Release);
                    self.reason = Some("独立审查通过。请合入此 PR，再在原讨论串请求恢复发布。工坊将核对合入记录和文件内容。".to_owned());
                    S::Manual
                } else {
                    S::ReleaseReady
                };
                "succeeded"
            }
            Decision::Reject if self.round < 2 => {
                self.round += 1;
                self.stage = S::Queued;
                "failed"
            }
            Decision::Reject => {
                self.stage = S::Manual;
                self.retry = None;
                self.reason = Some("已返工两次，禁止继续自动执行".to_owned());
                "manual_intervention"
            }
            Decision::Blocked => {
                self.stage = S::Manual;
                self.retry = Some(Job::Review);
                self.reason = Some(review.reason.clone());
                "blocked"
            }
        };
        Ok(C::new("review", status, "reviewer_verdict", 2))
    }

    fn on_released(&mut self, release: &Release) -> Result<Change> {
        use Change as C;
        use Stage as S;
        ensure!(self.stage == S::Releasing, "not publishing");
        self.confirm_build()?;
        ensure!(
            self.build.as_ref().is_some_and(|b| b.sha == release.sha)
                && is_digest(&release.archive_digest)
                && !release.url.is_empty()
                && release.tag.starts_with('v'),
            "release mismatch"
        );
        ensure!(
            release.files.values().all(|hash| is_digest(hash)),
            "invalid artifact digest"
        );
        if self.mode == Mode::Live {
            ensure!(
                ["release.tar.gz", "install.sh", "release.md"]
                    .iter()
                    .all(|f| release.files.contains_key(*f)),
                "incomplete release"
            );
            ensure!(
                self.project.production.is_none() || release.files.contains_key("integration.json"),
                "missing merge record"
            );
        }
        self.release = Some(release.clone());
        self.stage = S::DeployReady;
        Ok(C::new("release", "succeeded", "release_issued", 1))
    }

    fn on_deployed(&mut self, d: &Deployment) -> Result<Change> {
        use Change as C;
        use Stage as S;
        ensure!(
            self.stage == S::Deploying
                && d.healthy
                && is_digest(&d.image)
                && is_digest(&d.sbom_digest),
            "bad receipt"
        );
        ensure!(
            self.release
                .as_ref()
                .is_some_and(|r| r.sha == d.sha && r.tag == d.tag),
            "deployment mismatch"
        );
        self.deployment = Some(d.clone());
        self.stage = S::Reporting;
        Ok(C::new("deploy", "succeeded", "deployed", 1))
    }

    fn on_restored(&mut self, d: &Deployment) -> Result<Change> {
        let original = self.deployment.as_ref().context("missing release")?;
        let prior = self.rollback.as_ref().context("missing rollback")?;
        ensure!(
            self.stage == Stage::Restoring
                && self.restored.is_none()
                && !d.receipt_id.is_empty()
                && d.receipt_id != original.receipt_id
                && d.receipt_id != prior.receipt_id
                && d.previous.as_ref() == Some(&prior.tag)
                && d.healthy
                && d.sha == original.sha
                && d.tag == original.tag
                && d.image == original.image
                && d.image_ref == original.image_ref
                && d.sbom_digest == original.sbom_digest,
            "restoration differs from original release"
        );
        self.restored = Some(d.clone());
        self.stage = Stage::Reporting;
        Ok(Change::new("deploy", "succeeded", "restore_verified", 1))
    }

    fn on_reverted(&mut self, d: &Deployment) -> Result<Change> {
        use Change as C;
        use Stage as S;
        ensure!(
            is_sha(&d.sha)
                && is_digest(&d.image)
                && is_digest(&d.sbom_digest)
                && !d.receipt_id.is_empty(),
            "bad rollback receipt"
        );
        ensure!(
            self.stage == S::RollingBack
                && d.healthy
                && self.deployment.as_ref().and_then(|v| v.previous.as_deref()) == Some(&d.tag),
            "wrong rollback version"
        );
        self.rollback = Some(d.clone());
        self.stage = S::RolledBack;
        Ok(C::new("deploy", "succeeded", "rollback_verified", 1))
    }

    /// Apply one authorized transition and return the matching journal change.
    ///
    /// # Errors
    /// Rejects stale or disallowed operations, inconsistent evidence and invalid human decisions.
    pub fn advance(
        &mut self,
        action: &Action,
        actor: &str,
        source: &str,
        now: i64,
    ) -> Result<Change> {
        use Change as C;
        use Stage as S;
        self.check_modules()?;
        let mut next = self.clone();
        let c = match action {
            Action::Human(command) => next.on_human(command, actor, source, now)?,
            Action::Start(job) => {
                ensure!(
                    !self.ui_order() || matches!(job, Job::Execute | Job::Review),
                    "UI proposals must not publish or deploy"
                );
                ensure!(
                    self.stage.job() == Some(*job)
                        && self.spec.approved_by.as_deref() == Some(&self.input.sender),
                    "not ready for job"
                );
                if matches!(job, Job::Release | Job::Deploy | Job::Restore) {
                    self.confirm_build()?;
                }
                next.stage = job.active();
                next.retry = None;
                next.reason = None;
                C::new(
                    if matches!(job, Job::Rollback | Job::Restore) {
                        "deploy"
                    } else {
                        job.name()
                    },
                    "running",
                    job.name(),
                    0,
                )
            }
            Action::Built(b) => next.on_built(b)?,
            Action::Reviewed(review) => next.on_reviewed(review)?,
            Action::BrowserCheck(evidence) => evidence.apply(&mut next, actor, source)?,
            Action::Released(release) => next.on_released(release)?,
            Action::Deployed(d) => next.on_deployed(d)?,
            Action::Reported => {
                ensure!(self.stage == S::Reporting, "no pending report");
                next.stage = S::Complete;
                C::new("deploy", "succeeded", "readback_verified", 0)
            }
            Action::Reverted(d) => next.on_reverted(d)?,
            Action::Restored(d) => next.on_restored(d)?,
            Action::Interrupted { reason } => {
                let Some(job) = self.stage.active() else {
                    bail!("no active job")
                };
                next.stage = S::Manual;
                next.retry = Some(job);
                next.reason = Some(reason.chars().take(500).collect());
                C::new("plan", "blocked", "interrupted", 0)
            }
        };
        next.tokens += c.delta;
        next.updated_ms = now;
        next.version += 1;
        *self = next;
        Ok(c)
    }
}
