//! Deterministic, immutable work breakdown of one approved increment.
//! One implementation and one review per round. Board children are projections,
//! never new orders, capabilities or accounting events.
use super::{Context, Result, Run, Value, digest, ensure, increments};
use crate::domain::{Job, Stage};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::fmt::Write;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Key {
    Behavior,
    Limits,
    Checks,
    Review,
    Delivery,
}

impl Key {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Behavior => "behavior",
            Self::Limits => "limits",
            Self::Checks => "checks",
            Self::Review => "review",
            Self::Delivery => "delivery",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Module {
    pub(crate) key: Key,
    pub(crate) title: String,
    pub(crate) scope: String,
    pub(crate) test: String,
    pub(crate) route: String,
    pub(crate) capability: String,
    pub(crate) requires: Vec<Key>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Plan {
    schema: String,
    pub(crate) task_id: String,
    pub(crate) revision: u32,
    pub(crate) spec_digest: String,
    pub(crate) items: Vec<Module>,
}

impl Plan {
    pub(crate) fn make(r: &Run) -> Result<Self> {
        let agents = &r.order.as_ref().context("missing room order")?.agents;
        Self::from_spec(
            &r.project,
            agents,
            &r.spec.body,
            &r.id,
            r.spec.revision,
            &r.spec.digest,
        )
    }

    pub(super) fn from_spec(
        p: &crate::Project,
        agents: &crate::orders::Agents,
        body: &str,
        task_id: &str,
        revision: u32,
        spec_digest: &str,
    ) -> Result<Self> {
        let gate = increments::definition(&p.id)?;
        let (title, _) = gate.text.split_once('\n').context("increment title")?;
        let feature = title.split_once(" · ").context("business title")?.1;
        let mut items = Vec::with_capacity(5);
        for (i, key) in [Key::Behavior, Key::Limits].into_iter().enumerate() {
            let prefix = format!("- `{}` ", key.name());
            let scope = gate
                .text
                .lines()
                .find_map(|s| s.strip_prefix(&prefix))
                .context("missing increment criterion")?;
            ensure!(
                body.contains(scope),
                "criterion is not in the approved Spec"
            );
            let part = if i == 0 {
                "业务行为"
            } else {
                "边界与兼容"
            };
            items.push(Module {
                key,
                title: format!("{feature} · {part}"),
                scope: scope.to_owned(),
                test: format!(
                    "increment/{} · tests/increment.rs · {}",
                    key.name(),
                    gate.tests[i]
                ),
                route: agents.implementer.clone(),
                capability: "强编码".into(),
                requires: vec![],
            });
        }
        items.extend([
            Module{key:Key::Checks,title:"基线与增量对照".into(),
                scope:format!("隔离验证 {} 的原有行为及上述两个改动，旧版缺少新增行为，新版全部通过。",p.id),
                test:format!("delivery/locked_tests · delivery/blackbox · 原用例 {} · 增量 {}",p.tests_digest,gate.digest),
                route:"Linux CPU Runner".into(),capability:"强测试".into(),requires:vec![Key::Behavior,Key::Limits]},
            Module{key:Key::Review,title:"独立审查".into(),
                scope:format!("核对 {feature} 的变更范围、实际测试报告与当前 PR 的提交。"),
                test:"delivery/binding · Spec、角色、提交和报告一致，平台检查通过，未解决的变更请求阻止发布。".into(),
                route:agents.reviewer.clone(), capability:"强审查".into(),requires:vec![Key::Checks]},
            Module{key:Key::Delivery,title:"发布与部署".into(),
                scope:"核实目标分支的合入记录和代码树，发布并部署获批版本。".into(),
                test:"合入凭据、版本、镜像、SBOM、签名和部署回执一致，服务探活通过。".into(),
                route:"发布服务与 Linux CPU Runner".into(),capability:"发布与探活".into(),requires:vec![Key::Review]}
        ]);
        Ok(Self {
            schema: "gitfab.module-plan.v1".into(),
            task_id: task_id.into(),
            revision,
            spec_digest: spec_digest.into(),
            items,
        })
    }
    pub(super) fn annotate(
        &self,
        role: &str,
        ticket: &mut Value,
        instructions: &str,
    ) -> Result<String> {
        let mut out = instructions.to_owned();
        let mut keys = vec![];
        for m in &self.items {
            if matches!(
                (role, m.key),
                ("implementer", Key::Behavior | Key::Limits) | ("reviewer", Key::Review)
            ) {
                keys.push(m.key);
            }
            if matches!(m.key, Key::Behavior | Key::Limits) {
                let _ = write!(out, "\n{} · {}", m.title, m.test);
            }
        }
        ensure!(!keys.is_empty(), "no authorized modules");
        ticket["modules"] = json!(keys);
        ticket["module_plan"] = json!(digest(self)?);
        Ok(out)
    }

    pub(crate) fn titles(&self) -> Vec<String> {
        self.items.iter().map(|m| m.title.clone()).collect()
    }
}

impl Run {
    /// Recheck against the exact approved body, actor binding and installed tests.
    /// Historical snapshots can be displayed without allowing old binaries to dispatch.
    pub(crate) fn check_modules(&self) -> Result<()> {
        if self.project.production.is_none() || self.spec.approved_by.is_none() {
            ensure!(self.module_plan.is_none(), "unexpected module plan");
            return Ok(());
        }
        self.check_production_approval(
            self.spec.approved_by.as_deref().context("approver")?,
            self.spec.approval_event.as_deref().context("approval")?,
        )?;
        let plan = self
            .module_plan
            .as_ref()
            .context("no approved module plan")?;
        ensure!(
            plan == &Plan::make(self)? && self.modules == plan.titles(),
            "module plan differs from approval"
        );
        Ok(())
    }

    pub(crate) fn assignment(
        &self,
        role: &str,
        ticket: &mut Value,
        instructions: &str,
    ) -> Result<String> {
        self.check_modules()?;
        let Some(plan) = &self.module_plan else {
            return Ok(instructions.to_owned());
        };
        if role == "reviewer" {
            let b = self.build.as_ref().context("no reviewed candidate")?;
            b.agent
                .as_ref()
                .context("unsigned implementation")?
                .check_actor(self, "implementer")?;
        }
        plan.annotate(role, ticket, instructions)
    }

    pub(crate) fn module_cards(&self) -> Vec<Value> {
        let Some(plan) = &self.module_plan else {
            return vec![];
        };
        plan.items
            .iter()
            .map(|m| {
                let (state, status) = self.module_state(m.key);
                json!({"key":m.key,"state":state,"status":status,"round":self.round})
            })
            .collect()
    }

    fn module_state(&self, key: Key) -> (&'static str, &'static str) {
        use Stage as S;
        let idle = ("todo", "等待前置任务");
        let passed = ("done", "已通过");
        if self.stage == S::Failed {
            return ("blocked", "任务已终止");
        }
        // The preceding build and verdict deliberately survive into rework as
        // feedback. Only a candidate from this exact round is evidence of work.
        let current = self.build.as_ref().filter(|b| {
            b.agent
                .as_ref()
                .and_then(|a| a.room.as_ref())
                .is_some_and(|v| v.round == self.round)
        });
        match key {
            Key::Behavior | Key::Limits | Key::Checks => match self.stage {
                S::Queued if key != Key::Checks => ("todo", "等待实现"),
                S::Executing if key != Key::Checks => ("in_progress", "实现与验证中"),
                S::Queued | S::Executing => ("todo", "等待测试报告"),
                S::Manual if self.retry == Some(Job::Execute) => ("blocked", "待核实执行结果"),
                _ => match current {
                    Some(b) if b.tests_passed => passed,
                    Some(_) => ("blocked", "整组检查未通过"),
                    None => idle,
                },
            },
            Key::Review => match self.stage {
                S::ReviewReady if !current.is_some_and(|b| b.tests_passed) => {
                    ("todo", "等待失败复核")
                }
                S::ReviewReady => ("todo", "等待独立审查"),
                S::Reviewing => ("in_review", "审查中"),
                S::Manual if self.retry == Some(Job::Review) => ("blocked", "待核实审查"),
                S::Manual if self.browser_hold.is_some() && self.confirm_review().is_ok() => passed,
                S::Manual if self.retry.is_none() => ("blocked", "已退回两次，停止派工"),
                S::Queued | S::Executing => idle,
                _ if current.is_some()
                    && self
                        .review
                        .as_ref()
                        .is_some_and(|v| v.verdict == crate::domain::Decision::Approve) =>
                {
                    passed
                }
                _ => idle,
            },
            Key::Delivery => match self.stage {
                S::ReleaseReady => ("todo", "等待发布"),
                S::Releasing => ("in_progress", "发布中"),
                S::DeployReady | S::Deploying => ("in_progress", "部署与探活"),
                S::Reporting | S::Complete => ("done", "部署探活通过"),
                S::RollbackReady | S::RollingBack => ("in_progress", "回退中"),
                S::RolledBack => ("blocked", "已回退至旧版"),
                S::RestoreReady | S::Restoring => ("in_progress", "重新上线中"),
                S::Manual if let Some(hold) = &self.browser_hold => {
                    if current.is_some_and(|b| b.sha == hold.sha) {
                        ("blocked", "浏览器复测未通过，停止派工")
                    } else {
                        ("blocked", "等待浏览器复测")
                    }
                }
                S::Manual => match self.retry {
                    Some(Job::Release) => ("blocked", "等待合入与发布复核"),
                    Some(Job::Deploy | Job::Rollback | Job::Restore) => {
                        ("blocked", "待核实部署状态")
                    }
                    _ => idle,
                },
                _ => idle,
            },
        }
    }
}
