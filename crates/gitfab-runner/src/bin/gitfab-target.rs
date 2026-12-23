//! Portable operator CLI for target-specific admission and receipts.
use anyhow::{Result, ensure};
use clap::{Parser, Subcommand};
use gitfab_events::sign::Key;
use gitfab_runner::targets;
use serde_json::{Value, json};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Parser)]
#[command(about = "Verify, authorize and supervise one independently bound deployment target")]
struct Args {
    #[arg(long)]
    home: PathBuf,
    #[command(subcommand)]
    action: Op,
}
#[derive(Subcommand)]
enum Op {
    /// Validate the target without invoking a provider.
    Inspect,
    /// Write an expiring signed order to stdout. Publish it last, after the target files.
    Authorize {
        #[arg(long)]
        key: PathBuf,
        #[arg(long)]
        sequence: u32,
        #[arg(long)]
        previous: u32,
        #[arg(long)]
        rollback: Option<u32>,
        #[arg(long, default_value_t = 900)]
        ttl: u32,
    },
    /// Process signed orders. Keep a native release running until the operator creates stop.
    Run {
        #[arg(long)]
        key: PathBuf,
        #[arg(long)]
        stay: bool,
    },
    /// Offline verification against an independently supplied tip.
    Verify {
        #[arg(long)]
        tip: String,
    },
}
fn read(file: &Path) -> Result<String> {
    ensure!(file.symlink_metadata()?.is_file(), "expected regular file");
    let mut text = String::new();
    fs::File::open(file)?
        .take(64 * 1024 * 1024 + 1)
        .read_to_string(&mut text)?;
    ensure!(text.len() <= 64 * 1024 * 1024, "oversized input");
    Ok(text)
}
fn main() -> Result<()> {
    let Args { home, action } = Args::parse();
    let cfg: Value = serde_json::from_str(&read(&home.join("target.json"))?)?;
    targets::validate(&cfg)?;
    let result = match action {
        Op::Inspect => json!({"node":cfg["node"],"mode":cfg["lane"],"runtime":cfg["runtime"],
            "valid_configuration":true,"tested":false,"host":{"os":std::env::consts::OS,"arch":std::env::consts::ARCH}}),
        Op::Authorize {
            key,
            sequence,
            previous,
            rollback,
            ttl,
        } => {
            ensure!(key.symlink_metadata()?.is_file(), "expected a regular key");
            targets::authorize(
                &home,
                sequence,
                previous,
                rollback,
                &Key::load(&key, "approver")?,
                ttl,
            )?
        }
        Op::Run { key, stay } => {
            ensure!(key.symlink_metadata()?.is_file(), "expected a regular key");
            targets::run(&home, &Key::load(&key, "runner")?, stay)?
        }
        Op::Verify { tip } => targets::verify(&cfg, &read(&home.join("receipts.jsonl"))?, &tip)?,
    };
    println!("{}", serde_json::to_string_pretty(&result)?);
    Ok(())
}
