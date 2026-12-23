//! Process-independent reservations for a single step, including its final projection.
use crate::Project;
use anyhow::{Context, Result, ensure};
use gitfab_events::canonical::sha256;
use std::{
    fs::{File, OpenOptions, TryLockError},
    path::Path,
};

pub(super) struct Reservation {
    _locks: Vec<File>,
}

pub(crate) fn limit(input: Option<&str>) -> Result<usize> {
    let n = input
        .unwrap_or("1")
        .parse::<usize>()
        .context("invalid GITFAB_PARALLELISM")?;
    ensure!((1..=5).contains(&n), "GITFAB_PARALLELISM must be 1..5");
    Ok(n)
}

pub(super) fn reserve(home: &Path, p: &Project) -> Result<Option<Reservation>> {
    let names = [
        format!("project/{}", p.id),
        format!("repository/{}/{}", p.backend, p.repo.to_ascii_lowercase()),
        format!("port/{}", p.port),
    ];
    let mut locks = Vec::with_capacity(names.len());
    for name in names {
        // Hash namespace + key. No path component is sourced directly from the board.
        let id = sha256(name.as_bytes());
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(home.join(format!("step-{}.lock", &id[7..])))?;
        match file.try_lock() {
            Ok(()) => locks.push(file),
            Err(TryLockError::WouldBlock) => return Ok(None),
            Err(TryLockError::Error(err)) => return Err(err.into()),
        }
    }
    Ok(Some(Reservation { _locks: locks }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::{Arc, Barrier},
        thread,
    };

    fn project(i: u16) -> Project {
        Project {
            id: format!("DEMO-0{i}"),
            repo: format!("team/app-{i}"),
            title: String::new(),
            backend: "github".into(),
            branch: "main".into(),
            baseline: "1".repeat(40),
            prd_digest: String::new(),
            tests_digest: String::new(),
            production: None,
            port: 18000 + i,
        }
    }

    // @spec: coordination/isolation
    #[test]
    fn four_distinct_slots_hold_and_release_their_own_resources() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        assert_eq!(limit(None).unwrap(), 1);
        assert_eq!(limit(Some("4")).unwrap(), 4);
        for bad in ["", "0", "6", "all"] {
            assert!(limit(Some(bad)).is_err());
        }
        let gate = Arc::new(Barrier::new(5));
        thread::scope(|s| {
            for i in 1..=4 {
                let gate = gate.clone();
                s.spawn(move || {
                    let held = reserve(home, &project(i));
                    gate.wait();
                    gate.wait();
                    assert!(held.unwrap().is_some());
                });
            }
            gate.wait();
            let mut alias = project(5);
            alias.repo = project(1).repo.to_ascii_uppercase();
            let mut remap = project(5);
            remap.port = project(2).port;
            let mut same = project(5);
            same.id = project(3).id;
            let tests = [project(4), alias, remap, same, project(5)]
                .map(|p| reserve(home, &p).unwrap().is_some());
            gate.wait();
            assert_eq!(tests, [false, false, false, false, true]);
        });
        for i in 1..=5 {
            assert!(reserve(home, &project(i)).unwrap().is_some());
        }
        let result = std::panic::catch_unwind(|| {
            let _slot = reserve(home, &project(1)).unwrap().unwrap();
            panic!("test unwinding a worker");
        });
        assert!(result.is_err());
        assert!(reserve(home, &project(1)).unwrap().is_some());
    }
}
