//! `GitFab` delivery service. All durable decisions pass through the same state machine.
pub mod bridge;
pub mod bundle;
pub mod checklist;
pub mod delivery;
pub mod domain;
pub mod field;
pub mod fleet;
pub mod handoff;
pub mod observatory;
pub mod orders;
pub mod production;
mod receipt;
pub mod reports;
mod runtime;
pub mod store;
pub mod web;
pub mod worker;

use anyhow::{Context, Result, ensure};
use gitfab_events::canonical;
use serde::{Deserialize, Serialize};
use std::os::unix::fs::PermissionsExt;
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Project {
    pub id: String,
    pub title: String,
    pub backend: String,
    pub repo: String,
    pub branch: String,
    pub baseline: String,
    pub prd_digest: String,
    pub tests_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub production: Option<production::Contract>,
    pub port: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hagency {
    pub base: String,
    /// Legacy single-room installations pin this instead of a Space.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub room: String,
    /// Matrix Space linked to the approved Hagency project. Sources are discovered at runtime.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space: Option<String>,
    /// Optional review-only destination. It cannot originate orders or receive Human decisions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_room: Option<String>,
    pub project: String,
    pub coordinator: String,
    pub token_file: PathBuf,
    pub reader_token_file: PathBuf,
    /// When present both roles run through Hagency. Local model adapters are forbidden.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agents: Option<orders::Agents>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ui_only: bool,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Rehearsal,
    Live,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub mode: Mode,
    pub owner: String,
    pub projects: Vec<Project>,
    pub hagency: Option<Hagency>,
    pub bind_port: u16,
    pub public_url: String,
    pub registry: Option<String>,
    #[serde(default)]
    pub platform: Option<String>,
    pub implementer: Option<PathBuf>,
    pub reviewer: Option<PathBuf>,
    pub timeout_secs: u64,
}

impl Config {
    /// Read and validate a private workshop configuration.
    ///
    /// # Errors
    /// Returns an error if the file is absent, malformed or inconsistent.
    pub fn read(home: &Path) -> Result<Self> {
        let config: Self = serde_json::from_slice(
            &fs::read(home.join("config.json")).context("run scripts/setup.py first")?,
        )?;
        config.validate()?;
        Ok(config)
    }
    fn validate_projects(&self) -> Result<()> {
        use std::collections::HashSet;
        let mut ids = HashSet::new();
        let mut ports = HashSet::from([self.bind_port]);
        for p in &self.projects {
            ensure!(
                ["DEMO-01", "DEMO-02", "DEMO-03", "DEMO-04", "DEMO-05"].contains(&p.id.as_str())
                    && ids.insert(&p.id),
                "unsupported or duplicate project"
            );
            ensure!(
                p.port >= 1024 && ports.insert(p.port),
                "invalid or duplicate service port"
            );
            ensure!(
                ["github", "gitcode"].contains(&p.backend.as_str())
                    && gitfab_forge::Repo::parse(&p.repo).is_ok(),
                "invalid repository"
            );
            ensure!(
                p.branch
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_./".contains(c))
                    && !p.branch.starts_with('-')
                    && !p.branch.contains("..")
                    && !p.branch.is_empty(),
                "invalid branch"
            );
            ensure!(
                is_sha(&p.baseline) && is_digest(&p.prd_digest) && is_digest(&p.tests_digest),
                "invalid baseline or digest"
            );
        }
        Ok(())
    }

    fn validate_registry(&self) -> Result<()> {
        if let Some(ref r) = self.registry {
            ensure!(
                !r.is_empty()
                    && r.len() <= 255
                    && !r.starts_with(['-', '/'])
                    && !r.ends_with('/')
                    && !r.contains("..")
                    && !r.contains("//")
                    && r.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_.-:/".contains(&b)),
                "invalid registry"
            );
            if self.mode == Mode::Rehearsal {
                let (host, port) = r
                    .split('/')
                    .next()
                    .unwrap_or_default()
                    .split_once(':')
                    .context("local registry port")?;
                ensure!(
                    matches!(host, "localhost" | "127.0.0.1")
                        && port.parse::<u16>().is_ok_and(|v| v > 0)
                        && r.matches(':').count() == 1,
                    "rehearsal registry must be local"
                );
            }
        }
        Ok(())
    }

    /// Check all project, origin, credential reference and execution constraints.
    ///
    /// # Errors
    /// Fails on any ambiguous identity, unsafe endpoint, invalid project or missing adapter.
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.owner.starts_with('@') && self.owner.contains(':') && self.owner.len() < 255,
            "invalid Human identity"
        );
        validate_url(&self.public_url)?;
        ensure!(
            self.bind_port >= 1024
                && self
                    .platform
                    .as_deref()
                    .is_none_or(|p| matches!(p, "linux/amd64" | "linux/arm64")),
            "invalid port or platform"
        );
        self.validate_registry()?;
        ensure!(
            !self.projects.is_empty() && (2..=7200).contains(&self.timeout_secs),
            "empty projects or invalid timeout"
        );
        self.validate_projects()?;
        production::validate_profile(self)?;
        if let Some(h) = &self.hagency {
            validate_url(&h.base)?;
            if self.mode == Mode::Rehearsal {
                ensure!(
                    matches!(
                        url::Url::parse(&h.base)?.host_str(),
                        Some("127.0.0.1" | "localhost" | "[::1]")
                    ),
                    "rehearsal requires a loopback Hagency instance"
                );
            }
            ensure!(
                h.project.starts_with("prj_")
                    && h.project
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'_'),
                "project identifier"
            );
            ensure!(
                (match h.space.as_deref() {
                    Some(space) =>
                        h.room.is_empty()
                            && space.starts_with('!')
                            && space.len() > 1
                            && space.len() <= 255
                            && !space.chars().any(char::is_whitespace)
                            && self.mode == Mode::Live
                            && h.agents.is_some(),
                    None => h.room.starts_with('!'),
                }) && h.coordinator.starts_with('@')
                    && h.coordinator != self.owner,
                "choose exactly one project Space or legacy room and a distinct coordinator"
            );
            if let Some(room) = &h.review_room {
                let space = h
                    .space
                    .as_deref()
                    .context("独立审查频道必须属于已配置的 Space")?;
                orders::validate_review_room(room, space)?;
            }
            ensure!(
                h.reader_token_file != h.token_file,
                "readback needs another member"
            );
            if let Some(agents) = &h.agents {
                ensure!(
                    self.mode == Mode::Live,
                    "room agents require a live profile"
                );
                ensure!(
                    self.implementer.is_none() && self.reviewer.is_none(),
                    "room agents cannot be combined with local adapters"
                );
                agents.validate(&self.owner, &h.coordinator)?;
            }
        }
        self.validate_execution()
    }

    fn validate_execution(&self) -> Result<()> {
        if self.ui_only() {
            ensure!(
                self.agents().is_some() && self.registry.is_none(),
                "UI-only profiles require a room team and must not have a registry"
            );
            return Ok(());
        }
        if self.mode == Mode::Live {
            ensure!(self.hagency.is_some(), "live mode requires Hagency");
            ensure!(
                self.registry.as_ref().is_some_and(|r| !r.is_empty()),
                "live mode requires a registry"
            );
            if self.agents().is_some() {
                return Ok(());
            }
            let a = self
                .implementer
                .as_ref()
                .context("implementer missing")?
                .canonicalize()?;
            let b = self
                .reviewer
                .as_ref()
                .context("reviewer missing")?
                .canonicalize()?;
            ensure!(
                a != b
                    && [&a, &b].iter().all(|f| f.is_file()
                        && f.metadata()
                            .is_ok_and(|meta| meta.permissions().mode() & 0o111 != 0
                                && meta.permissions().mode() & 0o022 == 0)),
                "independent agent adapters required"
            );
        }
        Ok(())
    }
    #[must_use]
    pub fn agents(&self) -> Option<&orders::Agents> {
        self.hagency.as_ref()?.agents.as_ref()
    }

    pub(crate) fn review_room(&self) -> Option<&str> {
        self.hagency.as_ref()?.review_room.as_deref()
    }
    #[must_use]
    pub fn ui_only(&self) -> bool {
        self.hagency.as_ref().is_some_and(|h| h.ui_only)
    }

    /// Look up a configured demonstration by ID.
    ///
    /// # Errors
    /// Unknown projects cannot start work.
    pub fn project(&self, id: &str) -> Result<&Project> {
        self.projects
            .iter()
            .find(|p| p.id == id)
            .context("project not configured")
    }
}
/// Require a bare HTTPS origin or loopback HTTP.
///
/// # Errors
/// Rejects credentials, query strings, paths, fragments and insecure remote URLs.
pub fn validate_url(base: &str) -> Result<()> {
    let url = url::Url::parse(base)?;
    ensure!(
        url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && url.path() == "/",
        "expected bare server origin"
    );
    ensure!(
        url.scheme() == "https"
            || (url.scheme() == "http"
                && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))),
        "use HTTPS outside loopback"
    );
    Ok(())
}
#[must_use]
pub fn is_sha(v: &str) -> bool {
    v.len() == 40
        && v.bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}
#[must_use]
pub fn is_digest(v: &str) -> bool {
    v.strip_prefix("sha256:").is_some_and(|x| {
        x.len() == 64
            && x.bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    })
}
/// Compute the digest of the canonical JSON serialization.
///
/// # Errors
/// Returns an error if a value is not representable in the signed data format.
pub fn digest<T: Serialize>(value: &T) -> Result<String> {
    Ok(canonical::sha256(
        canonical::canonical(&serde_json::to_value(value)?)?.as_bytes(),
    ))
}
/// Load one private credential without disclosing its value in errors.
///
/// # Errors
/// Rejects links, non-private files, missing data and internal whitespace.
#[allow(
    clippy::verbose_bit_mask,
    reason = "Express Unix credential permissions in octal"
)]
pub fn secret(path: &Path) -> Result<String> {
    let info = fs::symlink_metadata(path)?;
    ensure!(
        info.is_file() && info.permissions().mode() & 0o077 == 0,
        "secrets must be private files (0600)"
    );
    let s = fs::read_to_string(path)?.trim().to_owned();
    ensure!(
        !s.is_empty() && !s.contains(char::is_whitespace),
        "invalid credential file"
    );
    Ok(s)
}
#[must_use]
pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
