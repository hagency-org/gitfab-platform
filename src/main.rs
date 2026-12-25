use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use gitfab_platform::{
    bridge::Bridge,
    store::{
        Store,
        decisions::{self, Filter, Pin},
    },
};
use serde_json::json;
use std::path::PathBuf;

#[derive(Parser)]
#[command(about = "GitFab • independent delivery workshop")]
struct Args {
    #[arg(long, env = "GITFAB_HOME", default_value = "var/lab")]
    home: PathBuf,
    #[command(subcommand)]
    command: Cmd,
}
#[derive(Subcommand)]
enum Cmd {
    /// Manage independent actor signatures, live compute eligibility and accounting.
    Fleet {
        #[command(subcommand)]
        command: gitfab_platform::fleet::Command,
    },
    /// Render a non-authorizing production Spec from JSON on stdin. Never opens the workshop.
    Preview,
    /// Check identity and live board permission; never publishes anything.
    Preflight,
    /// Check a Space and return only scoped counts. Never assigns a role or approves work.
    Access,
    /// Serve read-only Matrix tools on stdin/stdout. Optionally pin a single approved task.
    Mcp {
        #[arg(long)]
        run: Option<String>,
    },
    /// List visible room agents, or verify the two assigned roles in a bound profile.
    Roster {
        /// Show all visible candidates, without selecting or changing any role.
        #[arg(long)]
        all: bool,
    },
    /// Internal worker RPC. Only usable for a currently authorized, active job.
    #[command(hide = true)]
    RoomAgent {
        run: String,
        version: u32,
    },
    /// Check Matrix events, task comments and the signed index as an independent Space member.
    Anchors {
        run: String,
    },
    /// Apply a signed browser observation to one reviewed, unpublished production revision.
    BrowserCheck {
        run: String,
        #[arg(long)]
        revision: u32,
        #[arg(long)]
        evidence: PathBuf,
        /// Verify every input and show the transition without changing the journal.
        #[arg(long)]
        dry_run: bool,
    },
    /// Collect an acknowledged live revision and independent Space readback into a new private directory.
    Capture {
        run: String,
        #[arg(long)]
        out: PathBuf,
    },
    /// Export a completed, verified run to a signed, private tar.gz archive.
    Export {
        run: String,
        #[arg(long)]
        out: PathBuf,
    },
    /// Authorize the source of an additional target from a verified live archive.
    TargetProof {
        archive: PathBuf,
        #[arg(long)]
        keys: PathBuf,
        #[arg(long)]
        publisher: PathBuf,
    },
    /// Verify a live snapshot, optionally running frozen tests on its Linux runner.
    FieldCheck(gitfab_platform::field::Options),
    /// Offline verification. Supply public keys from a trusted channel.
    Check {
        archive: PathBuf,
        #[arg(long)]
        keys: PathBuf,
        /// Cross-check the signed evidence index read back from Hagency.
        #[arg(long)]
        index: Option<PathBuf>,
        /// Cross-check the second member's signed Matrix observations.
        #[arg(long, requires = "index")]
        anchors: Option<PathBuf>,
    },
    /// Run one inbound + outbound sync cycle. First call records a starting cursor.
    Sync,
    /// List runs or read one run with its evidence index.
    Status {
        run: Option<String>,
    },
    /// Verify a signed history and recompute the ledger.
    Verify {
        run: String,
    },
    /// Read the private signed decision history for one task.
    Memory {
        run: String,
        /// Materialize decisions for an older journal during maintenance.
        #[arg(long)]
        index: bool,
        #[command(flatten)]
        filter: Filter,
    },
    /// Verify and query a transferred decisions.jsonl using an independent trust anchor.
    MemoryCheck {
        file: PathBuf,
        #[arg(long)]
        key: PathBuf,
        #[command(flatten)]
        pin: Pin,
        #[command(flatten)]
        filter: Filter,
    },
    /// Search committed Git JSONL, checking it against SQLite first.
    Search {
        run: String,
        #[arg(long)]
        module: Option<String>,
        #[arg(long)]
        spec: Option<String>,
        #[arg(long)]
        contributor: Option<String>,
    },
    /// Serve verified reports on their original loopback port, without opening a workshop.
    Reports {
        /// Independent trust root with workshop.pub and runner.pub.
        #[arg(long)]
        keys: PathBuf,
        /// Also serve the signed delivery archives at their original, versioned links.
        #[arg(long)]
        with_bundles: bool,
        /// Explicit case directories. Pass the rollback subdirectories separately.
        #[arg(required = true)]
        cases: Vec<PathBuf>,
    },
    Step,
    /// Open the five demo UIs alongside a rehearsal, with a read-only task database.
    Showcase {
        #[arg(long)]
        port: u16,
        /// Separate operator credential for temporary samples only.
        #[arg(long)]
        token_file: PathBuf,
    },
    Serve,
}
fn main() -> Result<()> {
    let args = Args::parse();
    if let Cmd::TargetProof {
        archive,
        keys,
        publisher,
    } = &args.command
    {
        let proof = gitfab_platform::bundle::target_proof(archive, keys, publisher)?;
        println!("{}", serde_json::to_string_pretty(&proof)?);
        return Ok(());
    }
    if let Cmd::Fleet { command } = &args.command {
        println!(
            "{}",
            serde_json::to_string_pretty(&command.execute(&args.home)?)?
        );
        return Ok(());
    }
    if let Cmd::MemoryCheck {
        file,
        key,
        pin,
        filter,
    } = &args.command
    {
        let result = decisions::replay(file, &std::fs::read_to_string(key)?, pin, filter)?;
        println!("{}", serde_json::to_string_pretty(&result)?);
        return Ok(());
    }
    if let Cmd::Mcp { run } = args.command {
        return gitfab_platform::bridge::mcp::serve(&args.home, run)
            .map_err(|_| anyhow::anyhow!("Matrix monitor unavailable"));
    }
    if matches!(args.command, Cmd::Preview) {
        use std::io::Read;
        let mut bytes = Vec::new();
        std::io::stdin()
            .lock()
            .take(128_001)
            .read_to_end(&mut bytes)?;
        println!("{}", gitfab_platform::production::preview(&bytes)?);
        return Ok(());
    }
    if let Cmd::Showcase { port, token_file } = &args.command {
        return gitfab_platform::web::showcase(&args.home, *port, token_file);
    }
    if let Cmd::Reports {
        keys,
        cases,
        with_bundles,
    } = &args.command
    {
        return gitfab_platform::reports::serve(keys, cases, *with_bundles);
    }
    if let Cmd::FieldCheck(options) = &args.command {
        let report = gitfab_platform::field::check(options)?;
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    if let Cmd::Check {
        archive,
        keys,
        index,
        anchors,
    } = &args.command
    {
        let report = if let Some(file) = index {
            gitfab_platform::handoff::verify_submission(file, keys, archive, anchors.as_deref())?
        } else {
            gitfab_platform::bundle::check_file(archive, keys)?
        };
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    workshop(args)
}

fn service_lock(store: &Store, command: &Cmd) -> Result<std::fs::File> {
    let write = matches!(
        command,
        Cmd::Step
            | Cmd::Sync
            | Cmd::Serve
            | Cmd::Memory { index: true, .. }
            | Cmd::BrowserCheck { dry_run: false, .. }
    );
    if write && store.config.mode == gitfab_platform::Mode::Live {
        anyhow::ensure!(
            std::env::var("GITFAB_LIVE_WRITE").as_deref() == Ok("authorized"),
            "live task and publication operations disabled"
        );
    }
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(store.home.join("service.lock"))?;
    if write {
        fs2::FileExt::try_lock_exclusive(&lock)
            .context("another service is running in this directory")?;
    }
    Ok(lock)
}

fn open_workshop(args: &Args) -> Result<(Store, Option<std::fs::File>)> {
    if matches!(
        &args.command,
        Cmd::Search { .. } | Cmd::Verify { .. } | Cmd::BrowserCheck { dry_run: true, .. }
    ) {
        return Ok((Store::open_read_only(&args.home)?, None));
    }
    let store = Store::open(&args.home)?;
    let lock = service_lock(&store, &args.command)?;
    Ok((store, Some(lock)))
}

fn workshop(args: Args) -> Result<()> {
    let (store, _lock) = open_workshop(&args)?;
    let response = match args.command {
        Cmd::Access => Bridge::new(store.clone())?.access()?,
        Cmd::Roster { all } => {
            let mut bridge = Bridge::new(store.clone())?;
            bridge.check()?;
            bridge.members(all)?
        }
        Cmd::RoomAgent { run, version } => {
            use std::io::Read;
            let mut buf = Vec::new();
            std::io::stdin().lock().take(80_001).read_to_end(&mut buf)?;
            anyhow::ensure!(buf.len() <= 80_000, "oversize worker input");
            let data = serde_json::from_slice(&buf)?;
            Bridge::new(store.clone())?.ask_room(&run, version, &data)?
        }
        Cmd::Capture { run, out } => gitfab_platform::delivery::capture(&store, &run, &out)?,
        Cmd::Anchors { run } => Bridge::new(store.clone())?.anchors(&run)?,
        Cmd::BrowserCheck {
            run,
            revision,
            evidence,
            dry_run,
        } => gitfab_platform::production::recheck::observe(
            &store, &run, revision, &evidence, dry_run,
        )?,
        Cmd::Export { run, out } => gitfab_platform::bundle::export(&store, &run, &out)?,
        Cmd::Preview
        | Cmd::TargetProof { .. }
        | Cmd::Fleet { .. }
        | Cmd::MemoryCheck { .. }
        | Cmd::Mcp { .. }
        | Cmd::FieldCheck(_)
        | Cmd::Check { .. }
        | Cmd::Reports { .. }
        | Cmd::Showcase { .. } => {
            unreachable!()
        }
        Cmd::Preflight => {
            let board = if store.config.hagency.is_some() {
                let mut bridge = Bridge::new(store.clone())?;
                let mut board = bridge.check()?;
                if store.config.agents().is_some() {
                    board["agents"] = bridge.roster()?;
                }
                board
            } else {
                json!(null)
            };
            json!({"mode":store.config.mode,"projects":store.config.projects,"hagency":board})
        }
        Cmd::Sync => {
            let mut bridge = Bridge::new(store.clone())?;
            bridge.check()?;
            let inbound = bridge.poll(100)?;
            store.remember_new()?;
            let outbound = bridge.flush()?;
            for r in store.runs()? {
                store.sync_git(&r.id)?;
            }
            json!({"inbound":inbound,"outbound":outbound})
        }
        Cmd::Status { run } => {
            if let Some(id) = run {
                json!(store.snapshot(&id)?)
            } else {
                json!(store.runs()?)
            }
        }
        Cmd::Verify { run } => store.verify(&run)?.0,
        Cmd::Memory { run, index, filter } => {
            if index {
                store.sync_git(&run)?;
            }
            store.decisions(&run, &filter)?
        }
        Cmd::Search {
            run,
            module,
            spec,
            contributor,
        } => json!(store.search(
            &run,
            module.as_deref(),
            spec.as_deref(),
            contributor.as_deref()
        )?),
        Cmd::Step => {
            gitfab_platform::worker::reconcile(&store)?;
            json!(gitfab_platform::worker::work_one(&store)?)
        }
        Cmd::Serve => return gitfab_platform::web::serve(store),
    };
    println!("{}", serde_json::to_string_pretty(&response)?);
    Ok(())
}
