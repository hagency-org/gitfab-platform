//! Extra invariants for projects delivered from an existing, approved application tree.
pub(crate) mod checks;
mod gitcode;
pub use gitcode::GitCodeCheck;
pub(crate) mod increments;
pub(crate) mod modules;
pub(crate) mod preview;
pub mod recheck;
use crate::{
    Config, Mode, digest,
    domain::{Build, Review, Run, validate_text},
    is_digest, is_sha,
};
use anyhow::{Context, Result, ensure};
use gitfab_events::canonical::sha256;
pub use preview::preview;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Contract {
    pub schema: String,
    pub proposal: String,
    pub proposal_digest: String,
    pub protected_digest: String,
    pub suites: BTreeMap<String, Vec<String>>,
}

fn identifier(s: &str) -> bool {
    matches!(s.as_bytes().first(), Some(b'a'..=b'z'))
        && s.len() <= 48
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_".contains(&b))
}

impl Contract {
    /// This choice is part of the pinned project and the Human-approved Spec.
    /// Never infer it from an empty result or an unavailable API.
    pub(crate) fn linux(&self) -> bool {
        self.schema == "gitfab.project.gitcode-linux.v1"
    }

    pub(crate) fn validate_for(&self, project: &crate::Project) -> Result<()> {
        ensure!(
            !self.linux() || project.backend == "gitcode",
            "the independent GitCode policy requires a GitCode repository"
        );
        self.validate(&project.id)
    }

    pub(crate) fn validate(&self, project: &str) -> Result<()> {
        validate_text(&self.proposal, 3000)?;
        ensure!(
            (self.schema == "gitfab.project.v1" || self.linux())
                && self.proposal.starts_with(&format!("# {project} · "))
                && !self.proposal.contains('\r')
                && sha256(self.proposal.as_bytes()) == self.proposal_digest
                && is_digest(&self.protected_digest),
            "invalid production proposal"
        );
        ensure!(
            self.suites.contains_key("delivery")
                && self.suites.len() <= 8
                && self.suites.iter().all(|(suite, keys)| {
                    identifier(suite)
                        && (1..=20).contains(&keys.len())
                        && keys.iter().all(|key| identifier(key))
                        && keys.iter().collect::<BTreeSet<_>>().len() == keys.len()
                }),
            "missing or duplicate project conditions"
        );
        Ok(())
    }

    pub(crate) fn describe(&self, id: &str, goal: &str) -> Result<String> {
        // Keep imported headings inside the goal, not in the milestone grammar.
        let fold = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
        let gate = increments::definition(id)?;
        let policy = if self.linux() {
            "\n\n由独立 Linux 节点执行测试。工坊核对同一提交的测试回执、GitCode PR 和审查状态，交给独立 Reviewer 审查。合入后再次核对。GitCode 未运行平台流水线。"
        } else {
            ""
        };
        Ok(format!(
            "{}\n\n项目提案（specs/next.md）\n{}\n\n提案摘要 {}\n受保护的源码与检查摘要 {}\n\n本次新增行为与自动验收\n{}\n对照测试摘要 {}\n\n在 Linux 隔离环境复验业务基线和本次改动。旧版必须能运行并缺少新增行为，新版必须通过原有和新增检查。合入目标分支并核对源码树后方可发布。{policy}",
            fold(goal),
            self.proposal
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(|line| format!("> {}", fold(line.trim_start_matches('#'))))
                .collect::<Vec<_>>()
                .join("\n"),
            self.proposal_digest,
            self.protected_digest,
            gate.criteria()?,
            gate.digest
        ))
    }
}

pub(crate) fn validate_profile(config: &Config) -> Result<()> {
    if config.projects.iter().all(|p| p.production.is_none()) {
        return Ok(());
    }
    let h = config
        .hagency
        .as_ref()
        .context("production needs a project Space")?;
    let base = url::Url::parse(&h.base)?;
    ensure!(
        config.mode == Mode::Live
            && h.space.is_some()
            && !h.ui_only
            && h.agents.is_some()
            && config.platform.as_deref() == Some("linux/amd64")
            && base.scheme() == "https"
            && !matches!(
                base.host_str(),
                None | Some("localhost" | "127.0.0.1" | "[::1]")
            ),
        "production requires an online Hagency Space, two managed agents and Linux x86_64"
    );
    let mut repos = BTreeSet::new();
    for p in &config.projects {
        p.production
            .as_ref()
            .context("mixed production and legacy profiles")?
            .validate_for(p)?;
        ensure!(
            repos.insert((&p.backend, p.repo.to_lowercase())),
            "duplicate production repository"
        );
    }
    Ok(())
}

impl Run {
    pub(crate) fn check_production_approval(&self, actor: &str, source: &str) -> Result<()> {
        let Some(contract) = &self.project.production else {
            return Ok(());
        };
        contract.validate_for(&self.project)?;
        ensure!(
            self.mode == Mode::Live
                && self.input.matrix
                && !self.ui_order()
                && self.order.is_some()
                && self.input.sender == actor
                && source.starts_with('$')
                && (2..=255).contains(&source.len())
                && !source.contains(char::is_whitespace)
                && source != self.input.root
                && self.spec.digest
                    == digest(&(&self.id, &self.project, self.spec.revision, &self.spec.body))?
                && self.spec.body.contains(&contract.proposal_digest)
                && self.spec.body.contains(&contract.protected_digest)
                && self
                    .spec
                    .body
                    .contains(&increments::definition(&self.project.id)?.digest),
            "production needs a current Matrix decision on the pinned project"
        );
        Ok(())
    }

    pub(crate) fn check_production_review(&self, build: &Build, review: &Review) -> Result<()> {
        let Some(contract) = &self.project.production else {
            return Ok(());
        };
        self.check_production_approval(
            self.spec
                .approved_by
                .as_deref()
                .context("missing Human approval")?,
            self.spec
                .approval_event
                .as_deref()
                .context("missing Matrix decision")?,
        )?;
        let agent = build.agent.as_ref().context("missing implementer")?;
        agent.check_actor(self, "implementer")?;
        match (self.project.backend.as_str(), review.gitcode_check.as_ref()) {
            ("gitcode", Some(check)) => {
                ensure!(
                    check.is_linux() == contract.linux()
                        && check.review_matches(&build.platform_review),
                    "check source or platform review changed"
                );
                check.reviewed(&self.project.repo, &self.project.branch, build)?;
            }
            ("github", None) => {}
            _ => anyhow::bail!("missing or mismatched platform evidence for review"),
        }
        let expected = if contract.linux() { "none" } else { "success" };
        ensure!(
            build.checks == expected
                && review.checks.as_deref() == Some(expected)
                && matches!(build.platform_review.as_str(), "none" | "approved")
                && review.platform_review.as_deref() == Some(&build.platform_review),
            "production requires successful checks and no unresolved review"
        );
        Ok(())
    }

    pub(crate) fn check_project_ci(&self, build: &Build, tests: &Value) -> Result<()> {
        let Some(contract) = &self.project.production else {
            return Ok(());
        };
        let ci = &tests["project_ci"];
        ensure!(
            ci["schema"] == "gitfab.project-ci.v1"
                && ci["project"] == self.project.id
                && ci["repo"] == self.project.repo
                && ci["sha"] == build.sha
                && ci["tree"].as_str().is_some_and(is_sha)
                && ci["source_digest"].as_str().is_some_and(is_digest)
                && ci["baseline"] == self.project.baseline
                && ci["spec_digest"] == self.spec.digest
                && ci["proposal_digest"] == contract.proposal_digest
                && ci["protected_digest"] == contract.protected_digest
                && ci["image"].as_str().is_some_and(is_digest)
                && ci["log_digest"].as_str().is_some_and(is_digest)
                && ci["agent_spec"] == "2.0.0"
                && ci["platform"] == "linux/amd64",
            "unbound project CI report"
        );
        if !build.tests_passed
            && ci["verified"] == false
            && ci["exit_code"].as_i64().is_some_and(|n| n != 0)
        {
            return Ok(());
        }
        contract.check_suite(ci)?;
        increments::definition(&self.project.id)?.check_pair(ci)
    }
}

impl Contract {
    pub(crate) fn check_suite(&self, ci: &Value) -> Result<()> {
        ensure!(
            ci["verified"] == true
                && ci["exit_code"] == 0
                && ci["reports"]
                    .as_object()
                    .is_some_and(|v| v.len() == self.suites.len()),
            "missing production checks"
        );
        for (name, keys) in &self.suites {
            let report = &ci["reports"][name];
            let rows = report["items"]
                .as_array()
                .context("missing project test details")?;
            let file = format!("tests/{name}.rs");
            ensure!(
                report["id"] == *name
                    && report["state"] == "verified"
                    && report["passed"] == keys.len()
                    && report["reviewed"] == 0
                    && rows.len() == keys.len()
                    && rows.iter().zip(keys).all(|(item, key)| {
                        item["key"] == *key
                            && item["verdict"] == "pass"
                            && item["source"] == file
                            && item["test"].as_str().is_some_and(|v| !v.is_empty())
                    }),
                "failed or unbound project condition"
            );
        }
        Ok(())
    }
}

impl Contract {
    // Match scripts/production.py, including names and framing. Byte hashes also cover
    // approved build rules and tests, independently of the release archive format.
    pub(crate) fn check_source(
        &self,
        source: &BTreeMap<String, String>,
        report: &Value,
    ) -> Result<()> {
        let mut inputs = Vec::new();
        let mut all = Vec::new();
        for (name, digest) in source {
            let entry = format!("{name}\0{digest}\n");
            all.extend_from_slice(entry.as_bytes());
            if !matches!(
                name.as_str(),
                "src/main.rs"
                    | "src/increment.rs"
                    | "src/index.html"
                    | "src/app.js"
                    | "src/app.css"
            ) {
                inputs.extend_from_slice(entry.as_bytes());
            }
        }
        ensure!(
            source.get("specs/next.md") == Some(&self.proposal_digest)
                && sha256(&inputs) == self.protected_digest
                && report["source_digest"] == sha256(&all),
            "archive is not the tested project tree"
        );
        Ok(())
    }
}

impl Run {
    pub(crate) fn check_integration(&self, pr: &Value, link: &Value, tests: &Value) -> Result<()> {
        self.confirm_build()?;
        let build = self.build.as_ref().context("missing build")?;
        self.check_project_ci(build, tests)?;
        let repo = |value: &Value| {
            value
                .as_str()
                .is_some_and(|v| v.eq_ignore_ascii_case(&self.project.repo))
        };
        ensure!(
            self.project.production.is_some()
                && self.mode == Mode::Live
                && pr["number"].as_u64().is_some_and(|n| n > 0)
                && pr["number"] == link["number"]
                && pr["headSha"] == build.sha
                && pr["url"] == build.pr
                && link["headSha"] == build.sha
                && link["head"] == build.branch
                && build.branch == format!("gitfab/{}", self.id)
                && link["base"] == self.project.branch
                && repo(&link["sourceRepo"])
                && repo(&link["targetRepo"])
                && link["merged"] == true
                && link["targetSha"].as_str().is_some_and(is_sha)
                && (link["mergeSha"].is_null()
                    || link["mergeSha"] == ""
                    || link["mergeSha"] == link["targetSha"])
                && link["tree"] == tests["project_ci"]["tree"]
                && link["source_digest"] == tests["project_ci"]["source_digest"]
                && link["project"] == self.project.id
                && link["baseline"] == self.project.baseline
                && link["spec_digest"] == self.spec.digest
                && link["report_digest"] == build.report_digest
                && link["checks"] == build.checks
                && matches!(link["review"].as_str(), Some("approved" | "none")),
            "release is not bound to the reviewed merge"
        );
        match self.project.backend.as_str() {
            "github" => {
                ensure!(link.get("gitcode_check").is_none(), "wrong forge check");
                checks::check(
                    &link["github_check"],
                    pr["number"].as_u64().context("invalid PR")?,
                    &tests["project_ci"],
                )?;
            }
            "gitcode" => {
                ensure!(link.get("github_check").is_none(), "wrong forge check");
                let reviewed = self
                    .review
                    .as_ref()
                    .and_then(|r| r.gitcode_check.as_ref())
                    .context("missing GitCode review evidence")?;
                if reviewed.is_linux() {
                    ensure!(
                        link["gitcode_check"]["review"] == link["review"],
                        "release review differs from the GitCode record"
                    );
                }
                reviewed.released(
                    &link["gitcode_check"],
                    pr["number"].as_u64().context("invalid PR")?,
                    &tests["project_ci"],
                )?;
            }
            _ => anyhow::bail!("unsupported production forge"),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
