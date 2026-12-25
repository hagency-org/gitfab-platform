//! Bind a `GitCode` pull to its native workflow or its independent Linux receipt.
//! Each source has a closed wire format, preserved across review and release.
mod linux;

#[cfg(test)]
mod tests;

use super::checks::receipt_digest;
use crate::{domain::Build, is_digest, is_sha};
use anyhow::{Result, ensure};
use linux::Linux;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct DeliveryRun {
    workflow_id: String,
    workflow_run_id: String,
    run_number: u64,
    event: String,
    file_path: String,
    status: String,
    head_sha: String,
    head_branch: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Native {
    schema: String,
    repo: String,
    number: u64,
    base: String,
    receipt_digest: String,
    pipeline_status: String,
    run: DeliveryRun,
}

fn identifier(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}

impl DeliveryRun {
    fn matches(&self, sha: &str, branch: &str) -> bool {
        self.head_sha == sha
            && self.head_branch == branch
            && self.file_path == ".gitcode/workflows/delivery.yml"
            && self.event == "MR"
            && identifier(&self.workflow_id)
            && identifier(&self.workflow_run_id)
            && (1..=i64::MAX as u64).contains(&self.run_number)
    }
}

impl Native {
    fn identity(&self, repo: &str, number: u64, sha: &str, head: &str, base: &str) -> Result<()> {
        ensure!(
            self.schema == "gitfab.gitcode-check.v1"
                && self.repo == repo
                && self.number == number
                && number > 0
                && !head.is_empty()
                && head != base
                && !base.is_empty()
                && self.base == base
                && matches!(self.pipeline_status.as_str(), "passed" | "success")
                && is_digest(&self.receipt_digest)
                && is_sha(sha)
                && self.run.matches(sha, head)
                && self.run.status == "COMPLETED",
            "GitCode check is not for this delivery"
        );
        Ok(())
    }

    fn reviewed(&self, repo: &str, base: &str, build: &Build) -> Result<()> {
        self.identity(repo, self.number, &build.sha, &build.branch, base)?;
        ensure!(
            build.pr == format!("https://gitcode.com/{repo}/merge_requests/{}", self.number),
            "GitCode review PR mismatch"
        );
        Ok(())
    }

    fn bind_receipt(&self, receipt: &Value) -> Result<()> {
        ensure!(
            receipt["verified"] == true
                && receipt["exit_code"] == 0
                && receipt["repo"] == self.repo
                && receipt["sha"] == self.run.head_sha
                && self.receipt_digest == receipt_digest(receipt)?,
            "GitCode check refers to a different project receipt"
        );
        Ok(())
    }

    fn released(&self, release: &Self, number: u64) -> Result<()> {
        release.identity(
            &self.repo,
            number,
            &self.run.head_sha,
            &self.run.head_branch,
            &self.base,
        )?;
        let later = &release.run;
        ensure!(
            self.number == number
                && self.run.workflow_id == later.workflow_id
                && (self.run == *later
                    || (self.run.run_number < later.run_number
                        && self.run.workflow_run_id != later.workflow_run_id))
                && self.receipt_digest == release.receipt_digest,
            "GitCode check regressed or refers to a different receipt"
        );
        Ok(())
    }

    fn observed(&self, observation: &Value, receipt: &Value, rows: &[Value]) -> Result<()> {
        let head = observation["head"].as_str().unwrap_or_default();
        let sha = receipt["sha"].as_str().unwrap_or_default();
        self.identity(
            receipt["repo"].as_str().unwrap_or_default(),
            observation["pr"].as_u64().unwrap_or(0),
            sha,
            head,
            "main",
        )?;
        ensure!(
            self.pipeline_status == observation["pipeline_status"]
                && self.receipt_digest == receipt_digest(receipt)?,
            "GitCode observation does not match the PR and Linux receipt"
        );
        let mut numbers = BTreeSet::new();
        let mut ids = BTreeSet::new();
        let mut found = false;
        for row in rows {
            let run: DeliveryRun = serde_json::from_value(row.clone())?;
            ensure!(
                run.matches(sha, head)
                    && run.workflow_id == self.run.workflow_id
                    && run.run_number <= self.run.run_number
                    && numbers.insert(run.run_number)
                    && ids.insert(run.workflow_run_id.clone()),
                "ambiguous GitCode observations"
            );
            found |= run == self.run;
        }
        ensure!(found, "missing GitCode observation");
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
enum Evidence {
    Native(Native),
    #[serde(deserialize_with = "linux::named_record")]
    Linux(Linux),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(transparent)]
pub struct GitCodeCheck(Evidence);

impl GitCodeCheck {
    pub(crate) fn is_linux(&self) -> bool {
        matches!(self.0, Evidence::Linux(_))
    }

    pub(crate) fn review_matches(&self, platform: &str) -> bool {
        match &self.0 {
            Evidence::Native(_) => true,
            Evidence::Linux(proof) => proof.review_matches(platform),
        }
    }

    pub(crate) fn reviewed(&self, repo: &str, base: &str, build: &Build) -> Result<()> {
        match &self.0 {
            Evidence::Native(proof) => proof.reviewed(repo, base, build),
            Evidence::Linux(proof) => proof.reviewed(repo, base, build),
        }
    }

    pub(crate) fn bind_receipt(&self, receipt: &Value) -> Result<()> {
        match &self.0 {
            Evidence::Native(proof) => proof.bind_receipt(receipt),
            Evidence::Linux(proof) => proof.bind_receipt(receipt),
        }
    }

    pub(crate) fn released(&self, value: &Value, number: u64, receipt: &Value) -> Result<()> {
        self.bind_receipt(receipt)?;
        let release: Self = serde_json::from_value(value.clone())?;
        match (&self.0, &release.0) {
            (Evidence::Native(before), Evidence::Native(after)) => before.released(after, number),
            (Evidence::Linux(before), Evidence::Linux(after)) => before.released(after, number),
            _ => anyhow::bail!("GitCode check source changed after review"),
        }
    }

    pub(crate) fn observed(
        &self,
        observation: &Value,
        receipt: &Value,
        rows: &[Value],
    ) -> Result<()> {
        let Evidence::Native(proof) = &self.0 else {
            anyhow::bail!("Linux receipt cannot establish a GitCode pipeline result");
        };
        proof.observed(observation, receipt, rows)
    }

    pub(crate) fn observed_linux(&self, obs: &Value, receipt: &Value) -> Result<()> {
        let Evidence::Linux(proof) = &self.0 else {
            anyhow::bail!("expected independent GitCode Linux evidence");
        };
        proof.observed(obs, receipt)
    }
}
