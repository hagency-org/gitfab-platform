use super::journal::Journal;
use super::{
    Context, EVENT, Event, Grant, Policy, Result, Value, bail, ensure, is_digest, json, wire,
};
use crate::{Mode, now_ms, store::Store};
use gitfab_events::sign::Key;
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(clap::Subcommand)]
pub enum Command {
    /// Read the existing scope for an independent authority to review.
    Scope,
    /// Install a signed policy using the independent keys/fleet-authority.pub.
    Activate { policy: PathBuf },
    /// Sign one declaration, meter grant, policy or external event locally.
    Sign {
        file: PathBuf,
        #[arg(long)]
        key: PathBuf,
    },
    /// Wrap an existing signed event without sending it to any network.
    Wrap {
        #[arg(value_parser=["matrix","kind111","activity"])]
        format: String,
        file: PathBuf,
    },
    /// Admit a raw or wrapped, signed event. Does not dispatch a task.
    Admit { file: PathBuf },
    /// Inspect verified records for just this project.
    Status { project: String },
    /// Print the private policy and complete signed admission history.
    Archive,
    /// Verify the full private archive without opening the original workshop.
    Check {
        file: PathBuf,
        #[arg(long)]
        authority: PathBuf,
        #[arg(long)]
        workshop: PathBuf,
        #[arg(long)]
        tip: String,
        #[arg(long)]
        project: String,
    },
}

fn load(file: &Path, limit: u64) -> Result<Value> {
    ensure!(
        file.symlink_metadata()?.is_file(),
        "expected a regular input file"
    );
    let mut buf = Vec::new();
    fs::File::open(file)?
        .take(limit + 1)
        .read_to_end(&mut buf)?;
    ensure!(buf.len() as u64 <= limit, "input too large");
    Ok(serde_json::from_slice(&buf)?)
}
fn sign(file: &Path, path: &Path) -> Result<Value> {
    let value = load(file, 32_000)?;
    ensure!(
        value.get("signature").is_none() && path.symlink_metadata()?.is_file(),
        "invalid input or key"
    );
    let key = Key::load(path, "signer")?;
    match value["schema_version"].as_str() {
        Some(EVENT) => {
            let e: Event = serde_json::from_value(value.clone())?;
            ensure!(
                e.actor != "workshop" && !matches!(e.kind()?, "finish" | "reserve" | "published"),
                "internal event"
            );
        }
        Some("gitfab.fleet-policy.v1") => {
            serde_json::from_value::<Policy>(value.clone())?;
        }
        Some("gitfab.declaration.v1") => {
            let item: Grant = serde_json::from_value(value.clone())?;
            ensure!(
                item.public_key == key.public_base64(),
                "declaration key mismatch"
            );
        }
        Some("gitfab.pool-grant.v1") => {}
        _ => bail!("unsupported signing request"),
    }
    Ok(key.sign(&value, "keys/signer.pub")?)
}

pub(super) fn check_archive(
    value: &Value,
    root: &str,
    workshop: &str,
    tip: &str,
    project: &str,
) -> Result<Value> {
    ensure!(
        is_digest(tip) && value["schema_version"] == "gitfab.fleet-archive.v1",
        "unknown archive format"
    );
    let mut state = Journal::new(&value["policy"], root, workshop)?;
    for entry in value["events"]
        .as_array()
        .context("missing audit history")?
    {
        state.replay(entry)?;
    }
    ensure!(
        state.tip == tip && value["tip"] == tip && value["seq"] == state.seq,
        "archive differs from trusted checkpoint"
    );
    state.report(project, state.observed)
}

impl Command {
    /// Execute an operator command or a completely offline signing/verification operation.
    ///
    /// # Errors
    /// Rejects absent, forged or unbound material and unauthorized live writes.
    pub fn execute(&self, home: &Path) -> Result<Value> {
        match self {
            Self::Sign { file, key } => sign(file, key),
            Self::Wrap { format, file } => wire::wrap(format, &load(file, 32_000)?),
            Self::Check {
                file,
                authority,
                workshop,
                tip,
                project,
            } => check_archive(
                &load(file, 64 * 1024 * 1024)?,
                fs::read_to_string(authority)?.trim(),
                fs::read_to_string(workshop)?.trim(),
                tip,
                project,
            ),
            _ => self.online(&Store::open(home)?),
        }
    }

    fn online(&self, store: &Store) -> Result<Value> {
        if matches!(self, Self::Admit { .. } | Self::Activate { .. })
            && store.config.mode == Mode::Live
        {
            ensure!(
                std::env::var("GITFAB_LIVE_WRITE").as_deref() == Ok("authorized"),
                "live admission disabled"
            );
        }
        match self {
            Self::Scope => Ok(
                json!({"scope":store.setting("binding")?,"owner":store.config.owner,
                "coordinator":store.config.hagency.as_ref().map(|h|&h.coordinator),"now_ms":now_ms(),
                "projects":store.config.projects.iter().map(|p|&p.id).collect::<Vec<_>>()}),
            ),
            Self::Activate { policy } => store.fleet_edit(&load(policy, 32_000)?, true),
            Self::Admit { file } => {
                let raw = load(file, 64_000)?;
                let item = if raw["schema_version"] == EVENT {
                    raw
                } else {
                    wire::unwrap(&raw)?
                };
                store.fleet_edit(&item, false)
            }
            Self::Status { project } => store.fleet_status(project),
            Self::Archive => store.fleet_export(),
            _ => bail!("offline operation"),
        }
    }
}
