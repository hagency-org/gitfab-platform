//! Additional deployment targets for a verified release, with an isolated qualification lane.
//! Credentials and target selection are installed on the operator side, never supplied by a task.

use anyhow::{Context, Result, bail, ensure};
use gitfab_events::{
    canonical::{self, sha256},
    sign::{Key, Keyring},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{fs, io::Read, path::Path};

mod cluster;
mod run;
mod runtime;
pub use cluster::cluster_patch;
pub use run::{run, verify};

pub const PROGRAM: &str = if cfg!(windows) {
    "program.exe"
} else {
    "program"
};
const LIMIT: u64 = 8 * 1024 * 1024;
const APP_LIMIT: u64 = 256 * 1024 * 1024;
fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
fn hash(v: &Value) -> Result<String> {
    Ok(sha256(canonical::canonical(v)?.as_bytes()))
}
fn value(path: &Path) -> Result<Value> {
    Ok(serde_json::from_slice(&bytes(path, LIMIT)?)?)
}
fn bytes(path: &Path, limit: u64) -> Result<Vec<u8>> {
    ensure!(path.symlink_metadata()?.is_file(), "not a regular file");
    let mut data = Vec::new();
    fs::File::open(path)?
        .take(limit + 1)
        .read_to_end(&mut data)?;
    ensure!(
        !data.is_empty() && data.len() as u64 <= limit,
        "unexpected file size"
    );
    Ok(data)
}
fn hex_string(text: &str, size: usize) -> bool {
    text.len() == size
        && text
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
fn is_hash(text: &str) -> bool {
    text.strip_prefix("sha256:")
        .is_some_and(|v| hex_string(v, 64))
}
fn slug(name: &str) -> bool {
    (1..=63).contains(&name.len())
        && !name.starts_with('-')
        && !name.ends_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}
fn pinned(image: &str) -> bool {
    image.split_once('@').is_some_and(|(repo, d)| {
        repo.len() <= 255
            && repo.split('/').count() >= 2
            && repo.split('/').all(|v| {
                !v.is_empty()
                    && v.starts_with(|ch: char| ch.is_ascii_alphanumeric())
                    && v.ends_with(|ch: char| ch.is_ascii_alphanumeric())
            })
            && !repo.split('/').skip(1).any(|v| v.contains(':'))
            && repo.split('/').next().is_some_and(|v| {
                v.split_once(':')
                    .is_none_or(|(_, port)| port.parse::<u16>().is_ok_and(|n| n > 0))
            })
            && repo
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"/_:.-".contains(&b))
            && !repo.starts_with(['-', '/'])
            && !repo.contains("..")
            && !repo.contains("//")
            && !repo.rsplit('/').next().unwrap_or_default().contains(':')
            && is_hash(d)
    })
}

pub(super) fn verify_key(data: &Value, public: &str, id: &str) -> Result<()> {
    ensure!(
        data["signature"]["public_key_ref"] == format!("keys/{id}.pub")
            && data["signature"]["algorithm"] == "ed25519",
        "wrong signature reference"
    );
    let mut ring = Keyring::default();
    ring.insert(id, public)?;
    ring.verify(data)?;
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    schema_version: String,
    node: String,
    lane: String,
    project: String,
    os: String,
    arch: String,
    device: String,
    runtime: String,
    port: u16,
    wait_seconds: u64,
    approver: String,
    runner: String,
    publisher: Option<String>,
    cluster: Option<cluster::Cluster>,
    docker_socket: Option<String>,
}
impl Profile {
    fn check(&self) -> Result<()> {
        ensure!(
            self.schema_version == "gitfab.target.v1"
                && slug(&self.node)
                && (matches!(
                    self.project.as_str(),
                    "DEMO-01" | "DEMO-02" | "DEMO-03" | "DEMO-04" | "DEMO-05"
                ) || self.lane == "qualification" && self.project == "DEVICE")
                && matches!(self.os.as_str(), "windows" | "macos" | "linux")
                && matches!(self.arch.as_str(), "x86_64" | "aarch64")
                && self.port >= 1024
                && (1..=240).contains(&self.wait_seconds),
            "invalid target"
        );
        ensure!(
            matches!(self.device.as_str(), "cpu" | "nvidia" | "amd" | "apple")
                && (self.device != "apple" || self.os == "macos" && self.arch == "aarch64")
                && (self.os != "macos" || matches!(self.device.as_str(), "apple" | "cpu")),
            "unsupported device"
        );
        if let Some(socket) = &self.docker_socket {
            let valid = socket.strip_prefix("/run/user/").is_some_and(|path| {
                path.split_once('/').is_some_and(|(uid, tail)| {
                    uid.parse::<u32>().is_ok_and(|v| v > 0)
                        && tail.split('/').all(|s| {
                            !s.is_empty()
                                && s != "."
                                && s != ".."
                                && s.bytes()
                                    .all(|ch| ch.is_ascii_alphanumeric() || b"_-.".contains(&ch))
                        })
                })
            });
            ensure!(
                self.runtime == "docker"
                    && socket.ends_with("/docker.sock")
                    && socket.len() < 108
                    && valid,
                "invalid local rootless socket"
            );
        }
        match self.runtime.as_str() {
            "native" => ensure!(self.cluster.is_none(), "unexpected cluster"),
            "docker" => ensure!(
                self.os == "linux" && self.cluster.is_none(),
                "container target requires Linux"
            ),
            "kubernetes" => {
                ensure!(self.os == "linux", "cluster target must be Linux");
                self.cluster
                    .as_ref()
                    .context("missing cluster binding")?
                    .check()?;
            }
            _ => bail!("unsupported runtime"),
        }
        ensure!(
            self.approver != self.runner,
            "separate signing roles required"
        );
        let mut ring = Keyring::default();
        ring.insert("approver", &self.approver)?;
        ring.insert("runner", &self.runner)?;
        match (self.lane.as_str(), &self.publisher) {
            ("qualification", None) => {}
            ("release", Some(key)) if key != &self.approver && key != &self.runner => {
                ring.insert("publisher", key)?
            }
            _ => bail!("release and qualification must have separate profiles"),
        }
        Ok(())
    }
}
fn profile(value: &Value) -> Result<Profile> {
    let p: Profile = serde_json::from_value(value.clone())?;
    p.check()?;
    Ok(p)
}

/// Validate a complete target binding without contacting any host.
pub fn validate(cfg: &Value) -> Result<()> {
    profile(cfg).map(|_| ())
}

fn source(p: &Profile, v: &Value) -> Result<()> {
    ensure!(
        v["project"] == p.project
            && v["sha"].as_str().is_some_and(|s| hex_string(s, 40))
            && v["tag"].as_str().is_some_and(|s| s.len() <= 96
                && s.starts_with('v')
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))),
        "unbound source version"
    );
    if let Some(public) = &p.publisher {
        verify_key(v, public, "publisher")?;
        ensure!(
            v["schema_version"] == "gitfab.target-release.v1"
                && v["task"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("gf-") && hex_string(&s[3..], 20))
                && ["archive", "spec", "source_sbom", "release", "report"]
                    .iter()
                    .all(|k| v[*k].as_str().is_some_and(is_hash)),
            "incomplete signed production release"
        );
    } else {
        ensure!(
            v["schema_version"] == "gitfab.qualification.v1"
                && v.get("signature").is_none()
                && v.as_object().is_some_and(|o| o.keys().all(|k| matches!(
                    k.as_str(),
                    "schema_version" | "project" | "sha" | "tag" | "image"
                ))),
            "not a qualification record"
        );
    }
    if p.runtime != "native" {
        ensure!(
            v["image"].as_str().is_some_and(pinned),
            "immutable image digest required"
        );
    }
    Ok(())
}

fn package(p: &Profile, dir: &Path) -> Result<Value> {
    ensure!(dir.symlink_metadata()?.is_dir(), "invalid order directory");
    let release = value(&dir.join("candidate.json"))?;
    source(p, &release)?;
    let artifact = if p.runtime == "native" {
        sha256(&bytes(&dir.join(PROGRAM), APP_LIMIT)?)
    } else {
        release["image"]
            .as_str()
            .context("image missing")?
            .to_owned()
    };
    let bill = bytes(&dir.join("sbom.json"), LIMIT)?;
    let sbom: Value = serde_json::from_slice(&bill)?;
    ensure!(
        sbom["SPDXID"] == "SPDXRef-DOCUMENT"
            && matches!(sbom["spdxVersion"].as_str(), Some("SPDX-2.2" | "SPDX-2.3"))
            && sbom["packages"]
                .as_array()
                .is_some_and(|items| !items.is_empty()),
        "empty target SBOM"
    );
    if p.publisher.is_some() && p.runtime != "native" {
        ensure!(
            release["source_sbom"] == sha256(&bill),
            "the container must keep its published SBOM"
        );
    }
    let raw = bytes(&dir.join("delivery.json"), LIMIT)?;
    let report: Value = serde_json::from_slice(&raw)?;
    let cases = report["items"]
        .as_array()
        .context("missing target test items")?;
    ensure!(
        report["id"] == "delivery"
            && report["state"] == "verified"
            && report["reviewed"] == 0
            && report["passed"] == cases.len()
            && !cases.is_empty()
            && cases.iter().all(|t| t["verdict"] == "pass"
                && t["source"] == "tests/delivery.rs"
                && t["test"].as_str().is_some_and(|s| !s.is_empty())),
        "target did not pass delivery tests"
    );
    if p.publisher.is_some() {
        ensure!(
            report["sha"] == release["sha"]
                && report["tag"] == release["tag"]
                && report["artifact"] == artifact
                && report["project"] == p.project
                && report["sbom"] == sha256(&bill)
                && report["device"] == p.device
                && report["os"] == p.os
                && report["arch"] == p.arch,
            "target test evidence does not identify this exact artifact"
        );
    }
    Ok(json!({"release":release,"artifact":artifact,"sbom":sha256(&bill),"tests":sha256(&raw)}))
}

fn check_order(
    p: &Profile,
    scope: &str,
    order: &Value,
    n: u32,
    active: u32,
    at: i64,
) -> Result<()> {
    verify_key(order, &p.approver, "approver")?;
    let issued = order["issued_ms"].as_i64().context("missing issue time")?;
    let expiry = order["expires_ms"].as_i64().context("missing expiry")?;
    ensure!(
        order["schema_version"] == "gitfab.target-order.v1"
            && order["scope"] == scope
            && order["sequence"] == n
            && order["previous"] == active
            && n > active
            && issued > 0
            && issued <= at
            && at < expiry
            && expiry - issued <= 86_400_000,
        "expired, out of order or unbound authorization"
    );
    if !order["rollback_to"].is_null() {
        ensure!(
            order["rollback_to"]
                .as_u64()
                .is_some_and(|v| v > 0 && v < u64::from(n) && v != u64::from(active))
                && active > 0
                && order["package"].is_null(),
            "invalid recovery target"
        );
    } else {
        let item = &order["package"];
        source(p, &item["release"])?;
        ensure!(
            item["sbom"].as_str().is_some_and(is_hash)
                && item["tests"].as_str().is_some_and(is_hash)
                && if p.runtime == "native" {
                    item["artifact"].as_str().is_some_and(is_hash)
                } else {
                    item["artifact"] == item["release"]["image"]
                },
            "invalid signed artifact binding"
        );
    }
    Ok(())
}

/// Issue an exact, expiring, target-specific request on the approver's workstation.
pub fn authorize(
    home: &Path,
    n: u32,
    previous: u32,
    rollback: Option<u32>,
    key: &Key,
    ttl: u32,
) -> Result<Value> {
    let cfg = value(&home.join("target.json"))?;
    let p = profile(&cfg)?;
    ensure!(
        key.id == "approver" && key.public_base64() == p.approver && (1..=86_400).contains(&ttl),
        "wrong authorization key or duration"
    );
    let item = if rollback.is_none() {
        package(&p, &home.join(n.to_string()))?
    } else {
        Value::Null
    };
    let now = now();
    let scope = hash(&cfg)?;
    let order = key.sign(
        &json!({"schema_version":"gitfab.target-order.v1","scope":scope,"sequence":n,
        "issued_ms":now,"expires_ms":now+i64::from(ttl)*1000,"previous":previous,
        "rollback_to":rollback,"package":item}),
        "keys/approver.pub",
    )?;
    check_order(&p, &scope, &order, n, previous, now)?;
    Ok(order)
}
