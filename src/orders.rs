//! One approved milestone is shared by the Human, room agents and verifier.
use crate::{
    Project, digest,
    domain::{Intake, Run, validate_text},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

/// The server attests the sender of a reply. No underlying model is inferred.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RoomReceipt {
    pub mxid: String,
    pub room: String,
    pub task_id: String,
    pub spec_digest: String,
    pub round: u8,
    pub request_event: String,
    pub reply_event: String,
}

impl RoomReceipt {
    pub(crate) fn validate(&self, run: &Run, role: &str) -> Result<()> {
        let order = run.order.as_ref().context("unexpected room result")?;
        ensure!(
            self.mxid == order.agents.actor(role)?
                && self.room == order.destination(&run.input.room, role)
                && self.task_id == run.id
                && self.spec_digest == run.spec.digest
                && self.round == run.round
                && self.request_event != self.reply_event
                && [&self.request_event, &self.reply_event]
                    .iter()
                    .all(|id| id.starts_with('$')
                        && (2..=255).contains(&id.len())
                        && !id.contains(char::is_whitespace)),
            "Hagency response is not bound to this role, task or Spec"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Agents {
    pub implementer: String,
    pub reviewer: String,
}

impl Agents {
    /// Require four distinct Matrix identities. Display names are never addresses.
    ///
    /// # Errors
    /// Rejects ambiguous IDs or a role that could approve its own work.
    pub fn validate(&self, human: &str, coordinator: &str) -> Result<()> {
        let mut seen = std::collections::BTreeSet::new();
        for id in [human, coordinator, &self.implementer, &self.reviewer] {
            ensure!(
                id.len() <= 255
                    && id
                        .strip_prefix('@')
                        .and_then(|s| s.split_once(':'))
                        .is_some_and(|(local, host)| !local.is_empty()
                            && !host.is_empty()
                            && local
                                .bytes()
                                .all(|c| c.is_ascii_alphanumeric() || b"._=-+/".contains(&c))
                            && host
                                .bytes()
                                .all(|c| c.is_ascii_alphanumeric() || b"-.[]:".contains(&c))),
                "expected a complete Matrix user ID"
            );
            ensure!(
                seen.insert(id),
                "Human, coordinator and both agents must be distinct"
            );
        }
        ensure!(
            !coordinator.starts_with("@_hagency_"),
            "coordinator must be a Matrix service account"
        );
        Ok(())
    }

    pub(crate) fn actor(&self, role: &str) -> Result<&str> {
        match role {
            "implementer" => Ok(&self.implementer),
            "reviewer" => Ok(&self.reviewer),
            _ => anyhow::bail!("unknown agent role"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Order {
    pub agents: Agents,
    pub ui: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_room: Option<String>,
}

pub(crate) fn validate_review_room(room: &str, excluded: &str) -> Result<()> {
    ensure!(
        room != excluded
            && (2..=255).contains(&room.len())
            && room.starts_with('!')
            && room[1..]
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-._~:+/=[]".contains(&c)),
        "请为审查指定与 Space 和需求来源不同的 Matrix 频道 ID"
    );
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiBrief {
    pub id: String,
    pub label: String,
    goal: String,
    api: String,
    tests: Vec<String>,
}

pub(crate) fn briefs() -> Result<Vec<UiBrief>> {
    Ok(serde_json::from_str(include_str!("../ui/orders.json"))?)
}

#[must_use]
pub fn is_ui(request: &str) -> bool {
    request
        .split_whitespace()
        .next()
        .is_some_and(|word| word.eq_ignore_ascii_case("ui"))
}

fn single_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Order {
    pub(crate) fn destination<'a>(&'a self, origin: &'a str, role: &str) -> &'a str {
        if role == "reviewer" {
            self.review_room.as_deref().unwrap_or(origin)
        } else {
            origin
        }
    }

    fn route_line(&self) -> Result<String> {
        self.review_room.as_ref().map_or_else(
            || Ok(String::new()),
            |id| Ok(format!("- 独立审查频道 {}\n", digest(id)?)),
        )
    }

    pub(crate) fn draft(&self, project: &Project, input: &Intake, goal: &str) -> Result<String> {
        if let Some(room) = &self.review_room {
            validate_review_room(room, &input.room)?;
        }
        self.render(project, &input.root, goal)
    }

    pub(crate) fn render(&self, project: &Project, source: &str, goal: &str) -> Result<String> {
        validate_text(goal, crate::domain::REQUEST_BYTES)?;
        let goal = if let Some(contract) = &project.production {
            contract.describe(&project.id, goal)?
        } else {
            single_line(goal)
        };
        let id = &project.id;
        let (title, purpose, requirements) = if self.ui {
            let brief = briefs()?
                .into_iter()
                .find(|row| row.id == *id)
                .context("missing UI brief")?;
            let manual = brief
                .tests
                .iter()
                .map(|t| format!("- [ ] {t}"))
                .collect::<Vec<_>>()
                .join("\n");
            let goal = if goal == format!("UI {}", brief.goal) || goal == brief.goal {
                brief.goal.clone()
            } else {
                format!("{goal}\n\n{}", brief.goal)
            };
            (
                format!("UI · {}", brief.label),
                format!(
                    "{goal}\n\n{}\n\n交付独立 GitFab 的 Rust + Topcoat 代码提案及测试。审查通过后仍需人工合入和浏览器验证。禁止修改 Hagency、原服务和冻结用例，禁止发布、部署或代签。",
                    brief.api
                ),
                format!(
                    "- `scope` 代码提案仅包含本项目允许的 GitFab 文件，附带测试。\n- `syntax` 在隔离目录检查提交内容和语法，不执行提案代码。\n{manual}"
                ),
            )
        } else {
            (project.title.clone(),
             format!("{goal}\n\n在独立工作区按冻结 PRD 实现，独立审查通过后发布、生成 SBOM 并部署验证。"),
             "- `locked_tests` Linux CPU 执行锁定的构建与单元测试，至少一项通过且无失败。\n- `blackbox` 冻结黑盒用例全部通过，报告绑定被测镜像。".to_owned())
        };
        Ok(format!(
            "# {id} · {title}\n\n## 目标\n{purpose}\n\n## 验收\n- `binding` 实现、测试和审查使用 Human 确认的同一版需求与任务，核对执行身份和待审提交。\n{requirements}\n\n## 相关文档\n- 需求来源 {}\n- 实现 {}\n- 审查 {}\n{}- 服务基线 {} {} {}\n- 冻结 PRD {}\n- 冻结用例 {}\n",
            source,
            self.agents.implementer,
            self.agents.reviewer,
            self.route_line()?,
            project.repo,
            project.branch,
            project.baseline,
            project.prd_digest,
            project.tests_digest
        ))
    }
}

impl Run {
    pub(crate) fn work_title(&self) -> &str {
        if self.ui_order() {
            "GitFab UI 提案"
        } else {
            &self.project.title
        }
    }

    pub(crate) fn check_report(
        &self,
        build: &crate::domain::Build,
        tests: &serde_json::Value,
    ) -> Result<()> {
        use gitfab_events::canonical::sha256;
        use serde_json::json;
        if self.order.is_none() {
            return Ok(());
        }
        let integration = self.review.as_ref().and_then(|v| v.integration.as_ref());
        ensure!(
            tests["integration"] == json!(integration),
            "integration evidence mismatch"
        );
        self.check_project_ci(build, tests)?;
        let agent = build.agent.as_ref().context("missing room implementer")?;
        agent.check_actor(self, "implementer")?;
        ensure!(json!(agent) == tests["agent"], "implementer changed");
        let gate = &tests["agent_spec"];
        let ui = self.ui_order();
        let keys = if ui {
            ["binding", "scope", "syntax"]
        } else {
            ["binding", "locked_tests", "blackbox"]
        };
        let pending = if ui { 3 } else { 0 };
        let items = gate["report"]["items"]
            .as_array()
            .context("missing agent-spec checks")?;
        ensure!(
            gate["version"] == "2.0.0"
                && gate["milestone"] == "delivery"
                && gate["spec_digest"] == self.spec.digest
                && gate["sha"] == build.sha
                && gate["body_digest"] == sha256(self.spec.body.as_bytes())
                && gate["manual_pending"] == pending
                && items.len() == 3 + pending
                && gate["automatic_passed"].is_boolean()
                && (gate["automatic_passed"] == true
                    && (self.project.production.is_none()
                        || tests["project_ci"]["verified"] == true))
                    == build.tests_passed
                && items[0]["verdict"] == "pass"
                && items[..3]
                    .iter()
                    .zip(keys)
                    .all(|(item, key)| item["key"] == key
                        && (item["verdict"] == "pass"
                            || (!build.tests_passed && item["verdict"] == "fail")))
                && items[3..]
                    .iter()
                    .all(|item| item["key"].is_null() && item["verdict"] == "pending"),
            "agent-spec milestone does not match this task"
        );
        Ok(())
    }

    #[must_use]
    pub fn ui_order(&self) -> bool {
        self.order.as_ref().is_some_and(|o| o.ui)
    }

    pub(crate) fn check_order(
        &self,
        team: Option<&Agents>,
        review_room: Option<&str>,
    ) -> Result<()> {
        ensure!(
            self.order.as_ref().map(|o| &o.agents) == team
                && self
                    .order
                    .as_ref()
                    .and_then(|order| order.review_room.as_deref())
                    == review_room,
            "Hagency team changed. Start a new task for Human approval."
        );
        if let Some(order) = &self.order {
            if let Some(room) = review_room {
                validate_review_room(room, &self.input.room)?;
            }
            ensure!(
                self.input.matrix
                    && order.ui == is_ui(&self.input.request)
                    && self.spec.digest
                        == digest(&(&self.id, &self.project, self.spec.revision, &self.spec.body))?
                    && self.spec.body.contains(&format!(
                        "\n- 实现 {}\n- 审查 {}\n{}- 服务基线 ",
                        order.agents.implementer,
                        order.agents.reviewer,
                        order.route_line()?
                    )),
                "order does not match the approved milestone"
            );
        }
        Ok(())
    }
}
