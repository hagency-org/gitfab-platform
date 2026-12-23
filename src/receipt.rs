//! Receipt identity and transitions are identical at dispatch and offline replay.
use crate::domain::{Deployment, Job, Run};
use anyhow::{Context, Result, bail, ensure};
use gitfab_events::{schema, sign::Keyring};
use serde_json::Value;

pub(crate) fn prefix(job: Job) -> Result<&'static str> {
    match job {
        Job::Deploy => Ok(""),
        Job::Rollback => Ok("rollback-"),
        Job::Restore => Ok("restore-"),
        _ => bail!("no deployment for this job"),
    }
}

fn checked(keys: &Keyring, run: &Run, d: &Deployment, receipt: Value) -> Result<Value> {
    ensure!(
        schema::validate(&receipt)? == schema::RELEASE,
        "invalid receipt schema"
    );
    keys.verify(&receipt)?;
    let probe = &receipt["healthcheck"];
    ensure!(
        d.healthy
            && receipt["project_id"] == run.project.id
            && receipt["repo_ref"] == run.project.repo
            && receipt["git_backend"] == run.project.backend
            && receipt["commit_sha"] == d.sha
            && receipt["tag"] == d.tag
            && receipt["image_ref"] == d.image_ref
            && receipt["image_digest"] == d.image
            && receipt["release_id"] == d.receipt_id
            && receipt["sbom_digest"] == d.sbom_digest
            && probe["result"] == "passed"
            && probe["exit_code"] == 0
            && probe["git_sha"] == d.sha
            && probe["version"] == d.tag,
        "deployment or health check mismatch"
    );
    Ok(receipt)
}

pub(crate) fn switch(from: &Value, to: &Value, expected: &Value) -> Result<()> {
    let hop = &to["rollback"];
    ensure!(
        expected.as_str().is_some_and(|id| !id.is_empty())
            && to["release_id"] != from["release_id"]
            && to["release_id"] != *expected
            && hop["result"] == "passed"
            && hop["exit_code"] == 0
            && hop["from_release_id"] == from["release_id"]
            && hop["target_release_id"] == *expected,
        "unexpected deployment transition"
    );
    Ok(())
}

pub(crate) fn verify(
    run: &Run,
    job: Job,
    d: &Deployment,
    keys: &Keyring,
    mut read: impl FnMut(&str) -> Result<Value>,
) -> Result<Value> {
    let first = if job == Job::Deploy {
        d
    } else {
        run.deployment
            .as_ref()
            .context("missing original deployment")?
    };
    let initial = checked(keys, run, first, read("receipt.json")?)?;
    ensure!(initial["task_id"] == run.id, "wrong deployment task");
    if job == Job::Deploy {
        return Ok(initial);
    }
    let prior = if job == Job::Rollback {
        d
    } else {
        run.rollback.as_ref().context("missing prior rollback")?
    };
    let rolled = checked(keys, run, prior, read("rollback-receipt.json")?)?;
    ensure!(
        first.previous.as_ref() == Some(&prior.tag) && prior.previous.as_ref() == Some(&first.tag),
        "rollback version mismatch"
    );
    switch(&initial, &rolled, &initial["rollback"]["target_release_id"])?;
    if job == Job::Rollback {
        return Ok(rolled);
    }
    ensure!(job == Job::Restore, "unsupported operation");
    let restored = checked(keys, run, d, read("restore-receipt.json")?)?;
    switch(&rolled, &restored, &initial["release_id"])?;
    for field in [
        "task_id",
        "tag",
        "commit_sha",
        "image_digest",
        "image_ref",
        "sbom_ref",
        "sbom_digest",
        "artifact_digest",
    ] {
        ensure!(restored[field] == initial[field], "changed recovery target");
    }
    ensure!(d.previous.as_ref() == Some(&prior.tag), "wrong predecessor");
    Ok(restored)
}
