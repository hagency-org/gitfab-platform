use super::*;
use crate::{
    bridge::{board_comment, card, message, subtasks::Mirror},
    store::Store,
};
use gitfab_events::sign::Key;
use std::{fs, os::unix::fs::PermissionsExt};

const PARENT: &str = "tsk_root";

#[derive(Default, Clone)]
struct Board {
    tasks: BTreeMap<String, Value>,
    keys: BTreeMap<String, (Value, Value)>,
    lose: Option<usize>,
    moves: usize,
}

impl Board {
    fn invoke(&mut self, read: bool, path: &str, data: Option<Value>) -> Result<Value> {
        ensure!(read == data.is_none(), "incorrect access");
        if path == "/tasks/tsk_root" {
            return Ok(
                json!({"task":{"createdBy":BOT,"id":PARENT,"parentId":null,"projectId":"prj_test",
                "description":"Thread $request","archivedAt":null},"subtasks":self.tasks.values().collect::<Vec<_>>() }),
            );
        }
        if read {
            let id = path.strip_prefix("/tasks/").unwrap();
            return Ok(json!({"task":self.tasks.get(id).context("no such child")?}));
        }
        let m = data.unwrap();
        let key = m["idempotencyKey"].as_str().unwrap();
        assert!(key.len() <= 128);
        if let Some((intent, result)) = self.keys.get(key) {
            ensure!(intent == &m, "conflicting native request");
            return Ok(result.clone());
        }
        let result = if path == "/tasks" {
            let id = format!("tsk_{}", self.tasks.len());
            let mut t = m["fields"].clone();
            assert!(t.get("assigneeMxid").is_none());
            assert!(t["title"].as_str().unwrap().chars().count() <= 240);
            let mut labels: Vec<String> = serde_json::from_value(t["labels"].clone()).unwrap();
            labels.sort();
            t["labels"] = json!(labels);
            t["createdBy"] = json!(BOT);
            t["id"] = json!(id);
            t["state"] = m["state"].clone();
            t["version"] = json!(1);
            t["projectId"] = json!("prj_test");
            t["archivedAt"] = Value::Null;
            self.tasks.insert(id, t.clone());
            json!({"task":t})
        } else {
            let id = path
                .strip_prefix("/tasks/")
                .unwrap()
                .strip_suffix("/move")
                .unwrap();
            let t = self.tasks.get_mut(id).unwrap();
            ensure!(m["expectedVersion"] == t["version"], "stale update");
            t["version"] = json!(t["version"].as_i64().unwrap() + 1);
            t["state"] = m["state"].clone();
            self.moves += 1;
            json!({"task":t})
        };
        self.keys.insert(key.to_owned(), (m, result.clone()));
        if self.lose == Some(self.keys.len()) {
            self.lose = None;
            anyhow::bail!("lost response");
        }
        Ok(result)
    }
    fn sync(
        &mut self,
        r: &Run,
        ids: Option<&[String]>,
        prior: Option<&Run>,
    ) -> Result<Vec<String>> {
        let mirror = Mirror {
            run: r,
            project: "prj_test",
            parent: PARENT,
            owner: BOT,
        };
        mirror.sync(ids, prior, |a, b, c| self.invoke(a, b, c))
    }
}

// @spec: modules/board
#[test]
fn retry_partial_creation_lost_moves_and_refuse_user_conflicts() {
    let mut board = Board {
        lose: Some(3),
        ..Default::default()
    };
    let mut r = request();
    assert!(board.sync(&r, None, None).is_err());
    assert!(board.keys.is_empty());
    r.advance(&decision(&r), OWNER, "$approved", 110).unwrap();
    assert!(board.sync(&r, None, None).is_err());
    assert_eq!(board.tasks.len(), 3);
    let ids = board.sync(&r, None, None).unwrap();
    assert_eq!(ids.len(), 5);
    assert_eq!(board.sync(&r, None, None).unwrap(), ids);
    assert_eq!(board.tasks.len(), 5);
    assert_eq!(board.moves, 0);
    let active = in_progress();
    for (field, value) in [
        ("createdBy", json!(OWNER)),
        ("projectId", json!("prj_other")),
        ("state", json!("done")),
        ("description", json!("changed")),
        ("title", json!("wrong")),
        ("labels", json!([])),
        ("archivedAt", json!("yesterday")),
        ("parentId", json!("tsk_other")),
    ] {
        let mut changed = board.clone();
        changed.tasks.get_mut(&ids[4]).unwrap()[field] = value;
        assert!(
            changed.sync(&active, Some(&ids), Some(&r)).is_err(),
            "{field}"
        );
        assert_eq!(changed.moves, 0);
    }
    let mut missing = board.clone();
    missing.tasks.remove(&ids[2]);
    assert!(missing.sync(&active, Some(&ids), Some(&r)).is_err());
    assert_eq!(missing.keys.len(), 5);
    board.lose = Some(6);
    assert!(board.sync(&active, Some(&ids), Some(&r)).is_err());
    board.sync(&active, Some(&ids), Some(&r)).unwrap();
    assert_eq!(board.moves, 2);
    let (mut reviewed, mut verdict) = candidate();
    board.sync(&reviewed, Some(&ids), Some(&active)).unwrap();
    let prior = reviewed.clone();
    verdict.verdict = Decision::Reject;
    reviewed
        .advance(&Action::Reviewed(verdict), "agent/reviewer", "verdict", 150)
        .unwrap();
    board.sync(&reviewed, Some(&ids), Some(&prior)).unwrap();
    assert_eq!(board.tasks.len(), 5);
    assert!(board.tasks.values().all(|v| v["state"] == "todo"));
}

fn temporary_store() -> (tempfile::TempDir, Store) {
    let temp = tempfile::tempdir().unwrap();
    let keys = temp.path().join("keys");
    fs::create_dir(&keys).unwrap();
    for name in ["workshop", "runner"] {
        let key = Key::generate(name).unwrap();
        let file = keys.join(format!("{name}.key"));
        fs::write(&file, key.seed_base64()).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(keys.join(format!("{name}.pub")), key.public_base64()).unwrap();
    }
    fs::write(
        temp.path().join("config.json"),
        serde_json::to_vec(&profile()).unwrap(),
    )
    .unwrap();
    let mut store = Store::open(temp.path()).unwrap();
    store.config = std::sync::Arc::new(scoped().0);
    (temp, store)
}

// @spec: modules/record
#[test]
fn long_approval_and_signed_module_readback_stay_on_the_same_task() {
    let (temp, store) = temporary_store();
    let mut r = store.submit(scoped().1).unwrap();
    let id = r.id.clone();
    let mut long = r.clone();
    long.spec.body = "确".repeat(3000);
    let url = "https://workshop.example";
    let body = message(&long, PARENT, "task_created", url);
    let note = board_comment(&long, &body);
    assert!(body.len() > 8192 && note.len() < 8192 && note.contains(&sha256(body.as_bytes())));
    let full = card(&long, PARENT, &body).unwrap();
    assert_eq!(
        full["org.octos.approval_request"]["summary"],
        long.spec.body
    );
    assert_eq!(full["body"], body);
    assert_eq!(board_comment(&long, &"x".repeat(8192)).len(), 8192);
    let first = store.next_delivery().unwrap().unwrap();
    store.bind_board(&id, PARENT).unwrap();
    store.delivered(first.seq, "$intake", "cmt_1").unwrap();
    r = store
        .apply(&id, r.version, OWNER, "$approved", decision(&r))
        .unwrap();
    let mut b = Board::default();
    let ids = b.sync(&r, None, None).unwrap();
    store.save_modules(&r, PARENT, &ids).unwrap();
    assert!(store.module_ids(&r, "tsk_other").is_err());
    let mut swapped = ids.clone();
    swapped.swap(0, 1);
    assert!(store.save_modules(&r, PARENT, &swapped).is_err());
    let row = store.next_delivery().unwrap().unwrap();
    let body = message(&r, PARENT, &row.action, url);
    let text = card(&r, PARENT, &body).unwrap();
    assert_eq!(board_comment(&r, &body), body);
    assert_eq!(
        text["io.gitfab.task.v1"]["modules"],
        json!(r.module_cards())
    );
    assert_eq!(text["m.mentions"]["user_ids"], json!([]));
    assert!(text.get("org.octos.approval_request").is_none());
    assert!(
        store
            .apply(
                &id,
                r.version,
                "supervisor",
                "start",
                Action::Start(Job::Execute)
            )
            .is_err()
    );
    store.delivered(row.seq, "$plan", "cmt_2").unwrap();
    let active = store
        .apply(
            &id,
            r.version,
            "supervisor",
            "start",
            Action::Start(Job::Execute),
        )
        .unwrap();
    drop(store);
    let store = Store::open(temp.path()).unwrap();
    assert_eq!(store.module_ids(&active, PARENT).unwrap().unwrap(), ids);
    let (summary, events, _) = store.verify(&id).unwrap();
    let journal: Vec<Value> = events
        .lines()
        .map(|e| serde_json::from_str(e).unwrap())
        .filter(|e: &Value| e["schema_version"] == "gitfab.task.v1")
        .collect();
    assert_eq!(journal.len(), 3);
    assert_eq!(journal[0]["modules"], json!([]));
    assert_eq!(journal[1]["modules"], json!(r.module_cards()));
    assert_eq!(journal[2]["modules"], json!(active.module_cards()));
    assert_eq!(summary["token_total"], 2);
    assert!(
        store
            .conn()
            .unwrap()
            .execute("DELETE FROM module_bindings", [])
            .is_err()
    );
}

// @spec: modules/display
#[test]
fn studio_checks_the_plan_scope_before_showing_module_state() {
    use std::{io::Write, process::Stdio};
    let (r, _) = candidate();
    let mut child = Command::new("node")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .arg("tests/modules.cjs")
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let view = json!({"verified":true,"ids":["tsk_a","tsk_b","tsk_c","tsk_d","tsk_e"],"cards":r.module_cards()});
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&serde_json::to_vec(&json!({"run":r,"view":view})).unwrap())
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn child_queries_are_views_of_one_commit_and_replay_hides_newer_ids() {
    let (_temp, store) = temporary_store();
    let mut r = store.submit(scoped().1).unwrap();
    let id = r.id.clone();
    store.bind_board(&id, PARENT).unwrap();
    let intake = store.next_delivery().unwrap().unwrap();
    store.delivered(intake.seq, "$first", "cmt_1").unwrap();
    r = store
        .apply(&id, r.version, OWNER, "$approved", decision(&r))
        .unwrap();
    let plan = store.next_delivery().unwrap().unwrap();
    store.delivered(plan.seq, "$plan", "cmt_2").unwrap();
    let start = || {
        store.apply(
            &id,
            r.version,
            "supervisor",
            "start",
            Action::Start(Job::Execute),
        )
    };
    assert!(start().is_err());
    let ids = Board::default().sync(&r, None, None).unwrap();
    store.save_modules(&r, PARENT, &ids).unwrap();
    let active = start().unwrap();
    let snapshot = store.snapshot(&id).unwrap();
    let current = store.module_view(&snapshot, false, None).unwrap();
    assert_eq!(current["ids"], json!(ids));
    let mut previous = store.snapshot(&id).unwrap();
    previous.run = r.clone();
    let history = store.module_view(&previous, true, None).unwrap();
    assert!(history["ids"].is_null());
    assert_eq!(history["cards"][0]["state"], "todo");
    assert_eq!(current["cards"][0]["state"], "in_progress");
    assert!(
        store
            .module_view(&snapshot, false, Some(&json!({"verified":false})))
            .is_err()
    );
    let mut fake = snapshot;
    fake.run.module_plan.as_mut().unwrap().items[0].route = BOT.into();
    assert!(store.module_view(&fake, false, None).is_err());
    let (built, _) = candidate();
    store
        .apply(
            &id,
            active.version,
            "supervisor",
            "result",
            Action::Built(built.build.unwrap()),
        )
        .unwrap();
    let verified = store.sync_git(&id).unwrap();
    let get = |name| {
        store
            .search(&id, Some(name), Some(&r.spec.digest), Some("supervisor"))
            .unwrap()
    };
    let execute = get("execute");
    assert_eq!(execute.len(), 2);
    for key in ["card/behavior", "card/limits", "card/checks"] {
        assert_eq!(get(key), execute);
    }
    for key in ["card/delivery", "card/review", "card/unknown"] {
        assert_eq!(get(key).len(), 0);
    }
    assert_eq!(verified["token_total"], 7);
    assert_eq!(store.verify(&id).unwrap().0, verified);
}
