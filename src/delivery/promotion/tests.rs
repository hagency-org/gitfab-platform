use super::*;
use crate::delivery::tests::Bundle;
use gitfab_events::sign::Key;

fn profile(b: &Bundle) -> Value {
    let home = b.place.path();
    let dir = online(home);
    fs::create_dir_all(&dir).unwrap();
    for name in ["runner.pub", "workshop.pub"] {
        fs::copy(home.join(name), home.join("config").join(name)).unwrap();
    }
    fs::copy(home.join("runner.pub"), dir.join("runner.pub")).unwrap();
    let key = Key::generate("workshop").unwrap();
    fs::write(dir.join("workshop.pub"), key.public_base64()).unwrap();
    let index: Value =
        serde_json::from_slice(&fs::read(b.folder().join("index.json")).unwrap()).unwrap();
    let projects = index["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            let mut p = row["project"].clone();
            p["branch"] = json!("main");
            p
        })
        .collect::<Vec<_>>();
    json!({"owner":index["owner"],"mode":"live","platform":"linux/amd64",
        "nodes":{"workshop":public_key(&dir.join("workshop.pub")).unwrap(),
          "runner":public_key(&dir.join("runner.pub")).unwrap(),"image":sha256(b"tool")},
        "projects":projects,"hagency":{"base":"https://team.example","space":"!one:team.example",
            "project":"prj_team","coordinator":index["office"],
            "agents":{"implementer":"@implementer:team.example","reviewer":"@reviewer:team.example"}},
        "timeout_secs":600,"registry":"127.0.0.1:4000/example","public_url":"http://127.0.0.1:18180"})
}

// @spec: promotion/authority
#[test]
fn reject_foreign_keys_roles_pins_and_incomplete_anchors() {
    let b = Bundle::make();
    let home = b.place.path();
    let valid = profile(&b);
    let board = b.load().unwrap();
    let read = |data: &Value| {
        fs::write(
            online(home).join("worker.json"),
            serde_json::to_vec(data).unwrap(),
        )
        .unwrap();
        Authority::read(home, &board)
    };
    let authority = read(&valid).unwrap();
    for (pointer, replacement) in [
        ("/nodes/workshop", json!(sha256(b"other"))),
        ("/owner", json!("@else:team.example")),
        ("/mode", json!("rehearsal")),
        ("/hagency/coordinator", valid["owner"].clone()),
        (
            "/hagency/agents/implementer",
            valid["hagency"]["agents"]["reviewer"].clone(),
        ),
        ("/projects/1/branch", json!("feature")),
        (
            "/projects/2/production/protected_digest",
            json!(sha256(b"different")),
        ),
    ] {
        let mut altered = valid.clone();
        *altered.pointer_mut(pointer).unwrap() = replacement;
        assert!(read(&altered).is_err());
    }
    read(&valid).unwrap();
    assert!(load(home, &mut b.load().unwrap()).is_err());
    let invalid = Evidence {
        index: b"{}".to_vec(),
        archive: vec![],
        anchors: b"{}".to_vec(),
    };
    assert!(invalid.inspect(home, &authority, &board).is_err());
    assert!(!path(home).exists());
    fs::write(
        online(home).join("workshop.pub"),
        fs::read(home.join("workshop.pub")).unwrap(),
    )
    .unwrap();
    let mut reused = valid;
    reused["nodes"]["workshop"] = json!(public_key(&home.join("workshop.pub")).unwrap());
    assert!(read(&reused).is_err());
}

fn sample(slot: usize, step: Step) -> Accepted {
    let released = Deployment {
        tag: "v2.0.0".into(),
        sha: "d".repeat(40),
        image: sha256(b"released"),
        image_ref: "local".into(),
        sbom_digest: sha256(b"sbom"),
        receipt_id: "one".into(),
        healthy: true,
        previous: Some("v1.0.0".into()),
    };
    let revision = match step {
        Step::Released => 10,
        Step::RolledBack => 16,
        Step::Restored => 20,
    };
    let mut current = released.clone();
    current.receipt_id = revision.to_string();
    if step == Step::RolledBack {
        current.tag = "v1.0.0".into();
        current.sha = "e".repeat(40);
        current.image = sha256(b"previous");
    }
    Accepted {
        slot,
        step,
        revision,
        run: format!("gf-{slot:020}"),
        spec: sha256(b"spec"),
        issued: released,
        current,
        events: Vec::new(),
        artifact: sha256(format!("{slot}-{revision}").as_bytes()),
        view: json!({"project":format!("DEMO-0{}",slot+1),"state":step.name()}),
    }
}

// @spec: promotion/delivery
#[test]
fn ordered_idempotent_revisions_cannot_replace_a_release() {
    let mut table = History::default();
    let (release, back, restore) = (Step::Released, Step::RolledBack, Step::Restored);
    assert!(table.record(sample(1, release)).is_err());
    assert!(table.record(sample(0, back)).is_err());
    assert!(table.record(sample(0, release)).unwrap());
    assert!(!table.record(sample(0, release)).unwrap());
    assert!(table.record(sample(0, restore)).is_err());
    for change in ["spec", "run", "issued", "revision"] {
        let mut altered = sample(0, back);
        match change {
            "spec" => altered.spec = sha256(b"other"),
            "run" => altered.run = "other".into(),
            "issued" => altered.issued.image = sha256(b"other"),
            _ => altered.revision = 9,
        }
        assert!(table.record(altered).is_err());
    }
    assert!(table.record(sample(0, back)).unwrap());
    assert_eq!(table.plan().unwrap()["targets"][0]["tag"], "v1.0.0");
    assert!(table.record(sample(1, release)).is_err());
    assert!(table.record(sample(0, release)).is_err());
    assert!(table.record(sample(0, restore)).unwrap());
    assert_eq!(table.plan().unwrap()["targets"][0]["tag"], "v2.0.0");
    for slot in 1..5 {
        for stage in [release, back, restore] {
            assert!(table.record(sample(slot, stage)).unwrap());
        }
    }
    assert_eq!(table.changes.len(), 15);
    let mut board = Bundle::make().load().unwrap();
    table.apply(&mut board).unwrap();
    assert_eq!(board.view["projects"][4]["newTask"]["state"], "restored");
    assert_eq!(board.targets["DEMO-05"].tag, "v2.0.0");
    assert_eq!(board.view["projects"][4]["base"]["tag"], "v1.2.3");
}

#[test]
fn accounting_export_is_verbatim_and_frozen_at_the_fifth_release() {
    let doc = b"{\"schema_version\":\"gitfab.task.v1\"}\n{\"schema_version\":\"gitfab.memory.v1\", \"token_delta\":7}\n{\"schema_version\":\"gitfab.identity.v1\"}\n";
    let only = memory_events(doc).unwrap();
    assert_eq!(
        only,
        b"{\"schema_version\":\"gitfab.memory.v1\", \"token_delta\":7}\n"
    );
    assert!(memory_events(b"{}").is_err());
    let mut h = History::default();
    for i in 0..5 {
        let mut a = sample(i, Step::Released);
        a.events = only.clone();
        h.record(a).unwrap();
    }
    for slot in [1, 4] {
        for state in [Step::RolledBack, Step::Restored] {
            let mut b = sample(slot, state);
            b.events = b"changed".to_vec();
            h.record(b).unwrap();
            assert_eq!(h.plan().unwrap()["targets"][1]["events"], sha256(&only));
        }
    }
}

mod workspace {
    use super::*;
    use crate::delivery::monitor::{Reader, query};
    use crate::domain::{Action, Human, Intake};
    use crate::store::Store;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Arc;

    const ID: &str = "DEMO-01";

    fn setup() -> (Bundle, Store, Board) {
        let b = Bundle::make();
        let home = b.place.path();
        let mut worker = profile(&b);
        let conf = home.join("private");
        let keys = conf.join("keys");
        fs::create_dir_all(&keys).unwrap();
        let key = Key::generate("workshop").unwrap();
        let secret = keys.join("workshop.key");
        fs::write(&secret, key.seed_base64()).unwrap();
        fs::set_permissions(&secret, fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(keys.join("workshop.pub"), key.public_base64()).unwrap();
        fs::write(online(home).join("workshop.pub"), key.public_base64()).unwrap();
        fs::copy(online(home).join("runner.pub"), keys.join("runner.pub")).unwrap();
        worker["nodes"]["workshop"] = json!(public_key(&keys.join("workshop.pub")).unwrap());
        fs::write(online(home).join("worker.json"), worker.to_string()).unwrap();
        let mut config = worker.clone();
        config.as_object_mut().unwrap().remove("nodes");
        config["hagency"]["token_file"] = json!("DO_NOT_READ");
        config["hagency"]["reader_token_file"] = json!("NO_SECRET");
        config["bind_port"] = json!(18180);
        fs::write(conf.join("config.json"), config.to_string()).unwrap();
        let store = Store::open(&conf).unwrap();
        let scope = digest(&["https://team.example", "!one:team.example", "prj_team"]).unwrap();
        let sample = json!({
            "schema":"gitfab.space-access.v1","scope":scope,
            "actors":digest(&["@owner:example.org","@coordinator:example.org"]).unwrap(),
            "production":true,"at":chrono::DateTime::parse_from_rfc3339("2026-02-01T12:00:00Z").unwrap().timestamp_millis(),
            "rooms":{"common":1,"eligible":1,"candidates":2,"pairRooms":1,"assigned":1}
        });
        fs::write(b.folder().join("access.json"), sample.to_string()).unwrap();
        b.update("index.json", |i| i["accessScope"] = json!(scope));
        let mut board = b.load().unwrap();
        assert!(
            load(home, &mut board).is_err(),
            "a missing archive must stay fatal"
        );
        fs::rename(online(home), home.join("config/monitor")).unwrap();
        load(home, &mut board).unwrap();
        (b, store, board)
    }
    fn intake(store: &Store) -> Run {
        let mut member = store.clone();
        let h = Arc::make_mut(&mut member.config).hagency.as_mut().unwrap();
        h.space = None;
        h.room = "!channel:team.example".into();
        member
            .submit(Intake {
                sender: store.config.owner.clone(),
                room: "!channel:team.example".into(),
                matrix: true,
                request: "请核对运行版本，不要输出会话正文".into(),
                root: "$internal-request".into(),
                project: ID.into(),
            })
            .unwrap()
    }
    fn confirm(store: &Store, r: &Run) {
        store.bind_board(&r.id, "tsk_workspace").unwrap();
        store
            .apply(
                &r.id,
                r.version,
                &store.config.owner,
                "$internal-approval",
                Action::Human(Human::Decide {
                    approve: true,
                    revision: r.spec.revision,
                    spec_digest: r.spec.digest.clone(),
                }),
            )
            .unwrap();
    }

    fn separate_runner(b: &Bundle, store: &Store) -> (Board, Vec<u8>) {
        let config = b.place.path().join("config");
        let dir = config.join("monitor");
        let public = Key::generate("runner").unwrap().public_base64();
        fs::write(dir.join("runner.pub"), &public).unwrap();
        fs::write(store.home.join("keys/runner.pub"), &public).unwrap();
        let mut worker: Value =
            serde_json::from_slice(&fs::read(dir.join("worker.json")).unwrap()).unwrap();
        worker["nodes"]["runner"] = json!(public_key(&dir.join("runner.pub")).unwrap());
        let raw = serde_json::to_vec(&worker).unwrap();
        fs::write(dir.join("worker.json"), &raw).unwrap();
        b.update("index.json", |i| i["liveWorker"] = json!(sha256(&raw)));
        (b.load().unwrap(), raw)
    }

    // @spec: live-authority/pins
    #[test]
    fn live_profile_needs_both_signed_and_operator_pins() {
        let (b, store, legacy) = setup();
        let home = b.place.path();
        let config = home.join("config");
        let operator = config.join("live-runner.pub");
        let (board, raw) = separate_runner(&b, &store);
        fs::rename(config.join("monitor"), online(home)).unwrap();
        let read = |board: &Board| Authority::read(home, board);
        assert!(read(&board).is_err());
        fs::copy(config.join("runner.pub"), &operator).unwrap();
        assert!(read(&board).is_err());
        fs::copy(online(home).join("runner.pub"), &operator).unwrap();
        read(&board).unwrap();
        assert!(read(&legacy).is_err());
        let profile = online(home).join("worker.json");
        fs::write(&profile, [&raw[..], b"\n"].concat()).unwrap();
        assert!(read(&board).is_err());
        fs::write(&profile, &raw).unwrap();
        let mut worker: Value = serde_json::from_slice(&raw).unwrap();
        for other in ["workshop.pub", "runner.pub"] {
            fs::copy(config.join(other), &operator).unwrap();
            fs::copy(&operator, online(home).join("runner.pub")).unwrap();
            worker["nodes"]["runner"] = json!(public_key(&operator).unwrap());
            let changed = serde_json::to_vec(&worker).unwrap();
            fs::write(&profile, &changed).unwrap();
            b.update("index.json", |i| i["liveWorker"] = json!(sha256(&changed)));
            assert!(read(&b.load().unwrap()).is_err());
        }
        b.update("index.json", |i| i["liveWorker"] = Value::Null);
        assert!(b.load().is_err());
        // Historical evidence can only be verified with the original signer.
        b.update("index.json", |i| i["liveWorker"] = json!(sha256(&raw)));
        proof::load(&b.folder(), &config).unwrap();
        fs::write(
            config.join("runner.pub"),
            Key::generate("runner").unwrap().public_base64(),
        )
        .unwrap();
        assert!(proof::load(&b.folder(), &config).is_err());
    }

    // @spec: live-authority/reader
    #[test]
    fn changing_the_independent_operator_pin_expires_the_reader() {
        let (b, store, legacy) = setup();
        let home = b.place.path();
        let config = home.join("config");
        let operator = config.join("live-runner.pub");
        let active = Reader::open(home, &legacy, &store.home).unwrap();
        let read = |reader: &Reader| query(&legacy, Some(reader), json!({"project":ID}));
        read(&active).unwrap();
        fs::copy(config.join("runner.pub"), &operator).unwrap();
        assert!(read(&active).is_err());
        assert!(Reader::open(home, &legacy, &store.home).is_err());
        let (board, _) = separate_runner(&b, &store);
        assert!(Reader::open(home, &board, &store.home).is_err());
        fs::copy(config.join("monitor/runner.pub"), &operator).unwrap();
        let current = Reader::open(home, &board, &store.home).unwrap();
        let read = || query(&board, Some(&current), json!({"project":ID}));
        assert_eq!(read().unwrap()["state"], "empty");
        fs::copy(config.join("runner.pub"), &operator).unwrap();
        assert!(read().is_err());
        fs::remove_file(&operator).unwrap();
        assert!(read().is_err());
        assert!(Reader::open(home, &board, &store.home).is_err());
    }

    // @spec: workspace/scope
    #[test]
    fn only_the_bound_coordinator_can_supply_records() {
        let (b, store, mut board) = setup();
        let req = json!({"project":ID});
        assert_eq!(
            query(&board, None, req.clone()).unwrap()["state"],
            "unconfigured"
        );
        let home = b.place.path();
        let ok = Reader::open(home, &board, &store.home).unwrap();
        assert_eq!(
            query(&board, Some(&ok), req.clone()).unwrap()["state"],
            "empty"
        );
        for bad in [
            json!({"project":ID,"path":"/tmp"}),
            json!({"project":"other"}),
            json!({"project":ID,"room":"!secret:x"}),
            json!({"project":ID,"op":"confirm"}),
            json!({"project":ID,"replay":{"revision":1,"run":"x","url":"https://example.org"}}),
        ] {
            assert!(query(&board, Some(&ok), bad).is_err());
        }
        let path = store.home.join("config.json");
        let valid = fs::read(&path).unwrap();
        let mut split: Value = serde_json::from_slice(&valid).unwrap();
        split["hagency"]["review_room"] = json!("!else:team.example");
        fs::write(&path, split.to_string()).unwrap();
        assert!(Reader::open(home, &board, &store.home).is_err());
        assert!(query(&board, Some(&ok), req.clone()).is_err());
        for (p, v) in [
            ("/hagency/space", json!("!other:team.example")),
            ("/hagency/coordinator", json!("@other:team.example")),
            ("/hagency/agents/reviewer", json!("@new:team.example")),
            ("/projects/1/baseline", json!("d".repeat(40))),
            ("/mode", json!("rehearsal")),
            ("/registry", json!("other.example/image")),
        ] {
            let mut cfg: Value = serde_json::from_slice(&valid).unwrap();
            *cfg.pointer_mut(p).unwrap() = v;
            fs::write(&path, cfg.to_string()).unwrap();
            assert!(Reader::open(home, &board, &store.home).is_err(), "{p}");
            assert!(query(&board, Some(&ok), req.clone()).is_err(), "{p}");
        }
        fs::write(&path, valid).unwrap();
        board.scope = Some(sha256(b"elsewhere"));
        assert!(Reader::open(home, &board, &store.home).is_err());
    }

    // @spec: workshop-progress/journal
    #[test]
    fn progress_uses_the_latest_verified_stage_without_private_fields() {
        let (b, store, board) = setup();
        let source = Reader::open(b.place.path(), &board, &store.home).unwrap();
        let mut rows = source.progress().unwrap();
        assert_eq!(rows.len(), 5);
        for (n, row) in rows.iter().enumerate() {
            assert_eq!(
                *row,
                json!({"id":format!("DEMO-0{}",n+1),"stage":"empty","status":"未发起","version":0})
            );
        }
        let r = intake(&store);
        rows[0] = json!({"id":ID,"stage":"awaiting_spec","status":"等待确认","version":1});
        assert_eq!(source.progress().unwrap(), rows);
        confirm(&store, &r);
        rows[0] = json!({"id":ID,"stage":"queued","status":"待执行","version":2});
        assert_eq!(source.progress().unwrap(), rows);
        fs::remove_file(store.home.join("keys/runner.pub")).unwrap();
        assert!(source.progress().is_err());
    }

    // @spec: workspace/journal
    #[test]
    fn signed_changes_only_and_no_credentials_or_payloads() {
        let (b, store, board) = setup();
        let r = intake(&store);
        fs::remove_file(store.home.join("keys/workshop.key")).unwrap();
        let source = Reader::open(b.place.path(), &board, &store.home).unwrap();
        let read = || query(&board, Some(&source), json!({"project":ID})).unwrap();
        let pending = read();
        assert_eq!(pending["task"]["confirmed"], false);
        assert!(pending["task"]["modules"].is_null());
        assert_eq!(pending["task"]["events"].as_array().unwrap().len(), 1);
        confirm(&store, &r);
        let now = read();
        assert_eq!(now["state"], "current");
        assert_eq!(now["task"]["confirmed"], true);
        assert_eq!(now["task"]["modules"].as_array().unwrap().len(), 5);
        assert_eq!(now["task"]["tokens"], store.run(&r.id).unwrap().tokens);
        for phrase in [
            "DO_NOT_READ",
            "NO_SECRET",
            "!channel:",
            "请核对运行版本",
            "$internal-approval",
            "$internal-request",
            "@owner:",
            "private",
            "request",
            "comment",
            "prompt",
            "token_file",
        ] {
            assert!(!now.to_string().contains(phrase), "leaked {phrase}");
        }
        assert_eq!(read()["task"], now["task"]);
        assert_eq!(store.run(&r.id).unwrap().version, 2);
    }

    #[test]
    fn monitor_shows_the_signed_agent_state_without_the_assignment_or_sender() {
        use crate::domain::Job;
        use crate::store::signals::{Observation, Signal};
        let (b, store, board) = setup();
        let source = Reader::open(b.place.path(), &board, &store.home).unwrap();
        let r = intake(&store);
        let job = store.next_delivery().unwrap().unwrap();
        store.delivered(job.seq, "$pending", "cmt_1").unwrap();
        confirm(&store, &r);
        let approved = store.run(&r.id).unwrap();
        let children = (1..=5).map(|n| format!("tsk_{n}")).collect::<Vec<_>>();
        store
            .save_modules(&approved, "tsk_workspace", &children)
            .unwrap();
        let job = store.next_delivery().unwrap().unwrap();
        store.delivered(job.seq, "$planned", "cmt_2").unwrap();
        let live = store
            .apply(
                &r.id,
                approved.version,
                "supervisor",
                "start-test",
                Action::Start(Job::Execute),
            )
            .unwrap();
        let assignment = format!("{}-{}-implementer", r.id, live.version);
        store
            .conn()
            .unwrap()
            .execute(
                "INSERT INTO assignments VALUES(?1,?2,?3,'digest','$dispatch',NULL,NULL)",
                rusqlite::params![assignment, r.id, live.version],
            )
            .unwrap();
        let o = Observation {
            run: &live,
            request: "$dispatch",
            role: "implementer",
        };
        let meta = |event: &str, sender: &str| json!({"event_id":event,"sender":sender,"origin_server_ts":live.updated_ms});
        o.sent(
            &store,
            &meta("$dispatch", "@coordinator:example.org"),
            Signal::Dispatched,
        )
        .unwrap();
        o.sent(
            &store,
            &meta("$private-reply", "@implementer:team.example"),
            Signal::Processing,
        )
        .unwrap();
        let fetch = |q| query(&board, Some(&source), q).unwrap();
        let now = fetch(json!({"project":ID}));
        let recent = &now["task"]["records"];
        assert_eq!(recent[0]["state"], "dispatched");
        assert_eq!(recent[1]["state"], "processing");
        assert_eq!(recent[1]["role"], "implementer");
        assert_eq!(now["task"]["version"], 3);
        for word in [
            "$dispatch",
            "$private-reply",
            "@implementer",
            "tsk_workspace",
            "tsk_1",
        ] {
            assert!(!now.to_string().contains(word));
        }
        let prior = fetch(json!({"project":ID,"replay":{"run":r.id,"revision":2}}));
        assert_eq!(prior["task"]["records"], json!([]));
        assert_eq!(prior["task"]["tokens"], approved.tokens);
    }

    // @spec: workshop-progress/isolation
    #[test]
    fn summaries_refuse_unverifiable_tasks_and_never_appear_in_replays() {
        let (b, store, board) = setup();
        let r = intake(&store);
        let source = Reader::open(b.place.path(), &board, &store.home).unwrap();
        assert!(source.progress().is_ok());
        let replay = json!({"project":ID,"replay":{"run":r.id,"revision":1}});
        assert!(
            query(&board, Some(&source), replay)
                .unwrap()
                .get("live")
                .is_none()
        );
        let db = store.conn().unwrap();
        db.execute_batch(
            "DROP TRIGGER history_immutable; UPDATE history SET batch='[]' WHERE revision=1",
        )
        .unwrap();
        drop(db);
        assert!(source.progress().is_err());
    }

    // @spec: workspace/replay
    #[test]
    fn replay_uses_one_signed_prefix_and_ignores_future_state() {
        let (b, store, board) = setup();
        let r = intake(&store);
        confirm(&store, &r);
        let source = Reader::open(b.place.path(), &board, &store.home).unwrap();
        let select = |id: &str, name: &str, revision: u32| {
            query(
                &board,
                Some(&source),
                json!({"project":name,"replay":{"run":id,"revision":revision}}),
            )
        };
        let past = select(&r.id, ID, 1).unwrap();
        assert_eq!(past["state"], "replay");
        assert_eq!(past["nodes"], json!({"state":"replay"}));
        assert_eq!(past["task"]["tokens"], r.tokens);
        assert_eq!(past["task"]["version"], 1);
        assert_eq!(past["task"]["confirmed"], false);
        assert!(past["task"]["modules"].is_null() && past["task"]["receipt"].is_null());
        assert!(!past.to_string().contains("spec_approved"));
        for (run, name, version) in [
            (&*r.id, "DEMO-02", 1),
            (&*r.id, ID, 0),
            (&*r.id, ID, 3),
            ("another", ID, 1),
        ] {
            assert!(select(run, name, version).is_err());
        }
        store
            .conn()
            .unwrap()
            .execute_batch("DROP TRIGGER history_immutable")
            .unwrap();
        store
            .conn()
            .unwrap()
            .execute("UPDATE history SET batch='[]' WHERE revision=2", [])
            .unwrap();
        assert!(select(&r.id, ID, 2).is_err());
        assert!(query(&board, Some(&source), json!({"project":ID})).is_err());
    }
}
