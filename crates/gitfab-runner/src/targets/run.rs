use super::{
    Profile, check_order, hash, now, package, profile, runtime::Runtime, value, verify_key,
};
use anyhow::{Context, Result, bail, ensure};
use gitfab_events::{canonical::canonical, sign::Key};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::Path,
    thread,
    time::{Duration, Instant},
};

struct State {
    seq: u32,
    active: u32,
    scope: String,
    tip: String,
    versions: BTreeMap<u32, Value>,
}
fn number(value: &Value) -> Result<u32> {
    Ok(u32::try_from(value.as_u64().context("invalid sequence")?)?)
}

impl State {
    fn read(cfg: &Value, p: &Profile, text: &str) -> Result<Self> {
        ensure!(
            text.is_empty() || text.ends_with('\n'),
            "truncated receipts"
        );
        let scope = hash(cfg)?;
        let mut state = Self {
            seq: 0,
            active: 0,
            scope: scope.clone(),
            tip: scope,
            versions: BTreeMap::new(),
        };
        for line in text.lines() {
            let row: Value = serde_json::from_str(line)?;
            ensure!(canonical(&row)? == line, "non-canonical receipt");
            state.accept(p, &row)?;
        }
        Ok(state)
    }
    fn requested(&self, order: &Value, n: u32) -> Result<u32> {
        if order["rollback_to"].is_null() {
            return Ok(n);
        }
        let to = number(&order["rollback_to"])?;
        ensure!(
            self.versions.contains_key(&to),
            "rollback needs a previously healthy release"
        );
        Ok(to)
    }
    fn accept(&mut self, p: &Profile, row: &Value) -> Result<()> {
        verify_key(row, &p.runner, "runner")?;
        let n = self.seq.checked_add(1).context("sequence overflow")?;
        let order = &row["order"];
        ensure!(
            row["schema_version"] == "gitfab.target-receipt.v1"
                && row["scope"] == self.scope
                && row["node"] == p.node
                && row["lane"] == p.lane
                && row["project"] == p.project
                && row["previous"] == self.tip
                && row["sequence"] == n
                && row["elapsed_ms"].as_u64().is_some(),
            "broken receipt chain or wrong target"
        );
        let at = row["started_ms"].as_i64().context("no observation time")?;
        check_order(p, &self.scope, order, n, self.active, at)?;
        let desired = self.requested(order, n)?;
        let active = number(&row["active"])?;
        let ok = row["diagnosis"].is_null();
        match row["status"].as_str() {
            Some("healthy") if ok && desired == n && active == n => {
                self.versions.insert(n, order["package"].clone());
            }
            Some("rolled_back") if ok && desired != n && active == desired => {}
            Some("auto_rollback" | "previous_preserved")
                if !ok && active == self.active && active > 0 => {}
            Some("failed" | "rollback_failed") if !ok && active == 0 => {}
            _ => bail!("invalid deployment result"),
        }
        if active != 0 {
            ensure!(
                row["running"] == self.versions[&active]["release"],
                "wrong running version"
            );
        } else {
            ensure!(row["running"].is_null(), "unverified running state");
        }
        self.tip = hash(row)?;
        self.seq = n;
        self.active = active;
        Ok(())
    }
    fn summary(&self, p: &Profile) -> Value {
        json!({"observation":"last_verified","tip":self.tip,"count":self.seq,"active":self.active,"project":p.project,
            "node":p.node,"lane":p.lane,"release":self.versions.get(&self.active).map(|v|&v["release"])})
    }

    fn prior(&self, rt: &Runtime<'_>, sequence: u32) -> Result<&Value> {
        let item = self
            .versions
            .get(&sequence)
            .context("no such healthy version")?;
        ensure!(
            package(rt.profile, &rt.home.join(sequence.to_string()))? == *item,
            "retained package changed"
        );
        Ok(item)
    }

    fn apply(
        &mut self,
        rt: &mut Runtime<'_>,
        key: &Key,
        order: &Value,
        log: &mut fs::File,
    ) -> Result<()> {
        let n = self.seq.checked_add(1).context("sequence overflow")?;
        let at = now();
        let p = rt.profile;
        check_order(p, &self.scope, order, n, self.active, at)?;
        let desired = self.requested(order, n)?;
        let folder = rt.home.join(desired.to_string());
        let next = package(p, &folder)?;
        let authorized = if desired == n {
            &order["package"]
        } else {
            &self.versions[&desired]
        };
        ensure!(next == *authorized, "input differs from authorized release");
        let previous = if self.active == 0 {
            None
        } else {
            Some(self.prior(rt, self.active)?)
        };
        let pending = rt.home.join("pending.json");
        let mut guard = fs::File::create_new(&pending)?;
        guard.write_all(canonical(order)?.as_bytes())?;
        guard.sync_all()?;
        drop(guard);
        let started = Instant::now();
        let result = rt.switch(&folder, previous, &next, false);
        let mut diagnosis = None;
        let (status, active) = match result {
            Ok(()) => (
                if desired == n {
                    "healthy"
                } else {
                    "rolled_back"
                },
                desired,
            ),
            Err(e) => {
                diagnosis = Some(e.to_string());
                if let Some(prior) = previous {
                    if !rt.changed {
                        if rt.check(prior).is_ok() {
                            ("previous_preserved", self.active)
                        } else {
                            ("failed", 0)
                        }
                    } else if rt
                        .switch(
                            &rt.home.join(self.active.to_string()),
                            Some(&next),
                            prior,
                            true,
                        )
                        .is_ok()
                    {
                        ("auto_rollback", self.active)
                    } else {
                        if rt.cleanup_failed().is_err() {
                            diagnosis = Some("rollback_cleanup_failed".into());
                        }
                        ("rollback_failed", 0)
                    }
                } else {
                    if rt.cleanup_failed().is_err() {
                        diagnosis = Some("cleanup_failed".into());
                    }
                    ("failed", 0)
                }
            }
        };
        let running = if active == desired {
            Some(&next["release"])
        } else if active == 0 {
            None
        } else {
            previous.map(|v| &v["release"])
        };
        let raw = json!({"schema_version":"gitfab.target-receipt.v1","lane":p.lane,"scope":self.scope,
            "node":p.node,"project":p.project,"sequence":n,"order":order,"previous":self.tip,
            "started_ms":at,"elapsed_ms":u64::try_from(started.elapsed().as_millis())?,
            "diagnosis":diagnosis,"status":status,"active":active,"running":running});
        let signed = key.sign(&raw, "keys/runner.pub")?;
        self.accept(p, &signed)?;
        writeln!(log, "{}", canonical(&signed)?)?;
        log.sync_all()?;
        fs::remove_file(pending)?;
        ensure!(active != 0, "no verified service remained after deployment");
        Ok(())
    }
}

/// Verify every signed instruction and receipt against the operator's target and trusted last digest.
pub fn verify(cfg: &Value, text: &str, tip: &str) -> Result<Value> {
    let p = profile(cfg)?;
    let state = State::read(cfg, &p, text)?;
    ensure!(
        state.seq > 0 && state.tip == tip,
        "unknown final checkpoint"
    );
    Ok(state.summary(&p))
}

/// Run consecutive signed orders. A native release supervisor must stay up to own its process.
/// Qualification may run a finite batch, stopping the last test process on exit.
pub fn run(home: &Path, key: &Key, stay: bool) -> Result<Value> {
    let home = home.canonicalize()?;
    let cfg = value(&home.join("target.json"))?;
    let p = profile(&cfg)?;
    ensure!(
        key.id == "runner" && key.public_base64() == p.runner,
        "untrusted runner key"
    );
    ensure!(
        p.runtime == "kubernetes"
            || (p.os == std::env::consts::OS && p.arch == std::env::consts::ARCH),
        "target OS or architecture mismatch"
    );
    ensure!(
        stay || p.runtime != "native" || p.lane == "qualification",
        "native release needs --stay"
    );
    let path = home.join("receipts.jsonl");
    ensure!(
        !path.is_symlink() && !home.join("pending.json").try_exists()?,
        "reconcile the interrupted operation before continuing"
    );
    let mut log = fs::OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .open(&path)?;
    log.try_lock()
        .context("another target process is running")?;
    // Use the handle that owns the lock. Opening a second handle would
    // conflict with mandatory byte-range locks on Windows and could read
    // a different file if the original path were replaced.
    let mut journal = String::new();
    log.read_to_string(&mut journal)?;
    let mut state = State::read(&cfg, &p, &journal)?;
    drop(journal);
    let scope = state.scope.clone();
    let mut rt = Runtime {
        profile: &p,
        home: &home,
        scope: &scope,
        child: None,
        changed: false,
        new_container: None,
    };
    if state.active != 0 && stay {
        let item = state.prior(&rt, state.active)?;
        if p.runtime == "native" {
            rt.switch(&home.join(state.active.to_string()), None, item, false)?;
        } else {
            rt.check(item)?;
        }
    }
    loop {
        if home.join("stop").try_exists()? {
            break;
        }
        if let Some((child, _)) = &mut rt.child {
            ensure!(
                child.try_wait()?.is_none(),
                "native service ended unexpectedly"
            );
        }
        let n = state.seq.checked_add(1).context("sequence overflow")?;
        let dir = home.join(n.to_string());
        let path = dir.join("order.json");
        if !path.try_exists()? {
            if !stay {
                break;
            }
            thread::sleep(Duration::from_millis(400));
            continue;
        }
        ensure!(
            value(&home.join("target.json"))? == cfg,
            "target profile changed"
        );
        let mut run_order = || -> Result<()> {
            ensure!(dir.symlink_metadata()?.is_dir(), "invalid order directory");
            state.apply(&mut rt, key, &value(&path)?, &mut log)
        };
        if let Err(error) = run_order() {
            // A corrupt or incomplete upload must not take down an existing native service.
            if !stay
                || state.active == 0
                || state.seq >= n
                || home.join("pending.json").try_exists()?
            {
                return Err(error);
            }
            eprintln!("target rejected order {n} before switch, previous service retained");
            thread::sleep(Duration::from_secs(2));
        }
    }
    Ok(state.summary(&p))
}
