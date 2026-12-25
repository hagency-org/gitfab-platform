use super::{Profile, bytes, is_hash, pinned, profile, sha256, slug};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{path::Path, process::Command, time::Duration};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Cluster {
    context: String,
    namespace: String,
    deployment: String,
    service: String,
    container: String,
    config_digest: String,
}
impl Cluster {
    pub(super) fn check(&self) -> Result<()> {
        ensure!(
            [
                &self.context,
                &self.namespace,
                &self.deployment,
                &self.service,
                &self.container
            ]
            .iter()
            .all(|v| slug(v))
                && is_hash(&self.config_digest),
            "invalid cluster target"
        );
        Ok(())
    }
    fn kubectl(&self, home: &Path, args: &[&str], deadline: u64) -> Result<String> {
        let file = home.join("kubeconfig");
        ensure!(
            sha256(&bytes(&file, 2_000_000)?) == self.config_digest,
            "unexpected cluster configuration"
        );
        let mut cmd = Command::new("kubectl");
        cmd.arg("--kubeconfig")
            .arg(&file)
            .args(["--context", &self.context, "--namespace", &self.namespace])
            .arg(format!("--request-timeout={deadline}s"))
            .args(args);
        super::runtime::exec(cmd, Duration::from_secs(deadline + 2))
    }

    pub(super) fn switch(
        &self,
        home: &Path,
        p: &Profile,
        prior: Option<&str>,
        next: &str,
        changed: &mut bool,
    ) -> Result<()> {
        let old = prior.unwrap_or(next);
        let deployment: Value = serde_json::from_str(&self.kubectl(
            home,
            &["get", "deployment", &self.deployment, "-o", "json"],
            15,
        )?)?;
        let guards = patch(p, &deployment, old, next)?;
        if old != next {
            // A retry cannot overwrite a third-party update, even between GET and PATCH.
            let updated: Value = serde_json::from_str(&self.kubectl(
                home,
                &[
                    "patch",
                    "deployment",
                    &self.deployment,
                    "--type=json",
                    "-p",
                    &guards.to_string(),
                    "-o",
                    "json",
                ],
                15,
            )?)?;
            patch(p, &updated, next, next)?;
            *changed = true;
        }
        self.kubectl(
            home,
            &[
                "rollout",
                "status",
                &format!("deployment/{}", self.deployment),
                &format!("--timeout={}s", p.wait_seconds),
            ],
            p.wait_seconds + 2,
        )?;
        let current: Value = serde_json::from_str(&self.kubectl(
            home,
            &["get", "deployment", &self.deployment, "-o", "json"],
            15,
        )?)?;
        patch(p, &current, next, next)?;
        Ok(())
    }

    pub(super) fn probe(&self, home: &Path, port: u16, path: &str) -> Result<Value> {
        let get = format!(
            "/api/v1/namespaces/{}/services/http:{}:{port}/proxy{path}",
            self.namespace, self.service
        );
        Ok(serde_json::from_str(&self.kubectl(
            home,
            &["get", "--raw", &get],
            3,
        )?)?)
    }
}

fn patch(p: &Profile, deployment: &Value, old: &str, next: &str) -> Result<Value> {
    let c = p.cluster.as_ref().context("cluster not bound")?;
    let meta = &deployment["metadata"];
    let version = meta["resourceVersion"]
        .as_str()
        .context("no resource version")?;
    let template = &deployment["spec"]["template"]["spec"];
    let arch = if p.arch == "aarch64" {
        "arm64"
    } else {
        "amd64"
    };
    ensure!(
        p.runtime == "kubernetes"
            && pinned(old)
            && pinned(next)
            && old.split_once('@').map(|(r, _)| r) == next.split_once('@').map(|(r, _)| r)
            && deployment["kind"] == "Deployment"
            && deployment["apiVersion"] == "apps/v1"
            && meta["namespace"] == c.namespace
            && meta["name"] == c.deployment
            && !version.is_empty()
            && template["nodeSelector"]["kubernetes.io/os"] == p.os
            && template["nodeSelector"]["kubernetes.io/arch"] == arch,
        "unexpected deployment binding"
    );
    let found: Vec<_> = template["containers"]
        .as_array()
        .context("missing containers")?
        .iter()
        .enumerate()
        .filter(|(_, x)| x["name"] == c.container)
        .collect();
    ensure!(
        found.len() == 1 && found[0].1["image"] == old,
        "container image drift"
    );
    let (pos, item) = found[0];
    if p.device != "cpu" {
        let key = format!("{}.com/gpu", p.device);
        let units = &item["resources"]["limits"][key];
        ensure!(
            units
                .as_str()
                .and_then(|s| s.parse::<u64>().ok())
                .or_else(|| units.as_u64())
                .is_some_and(|n| n > 0),
            "missing required GPU limit"
        );
    }
    let base = format!("/spec/template/spec/containers/{pos}");
    Ok(json!([
        {"op":"test","path":"/metadata/resourceVersion","value":version},
        {"op":"test","path":format!("{base}/name"),"value":c.container},
        {"op":"test","path":format!("{base}/image"),"value":old},
        {"op":"replace","path":format!("{base}/image"),"value":next}
    ]))
}

/// Build a guarded patch for a pre-existing resource. No network or command execution.
pub fn cluster_patch(cfg: &Value, deployment: &Value, old: &str, next: &str) -> Result<Value> {
    patch(&profile(cfg)?, deployment, old, next)
}
