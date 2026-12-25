mod gitcode_linux;

use super::*;
use gitfab_events::{canonical::sha256, evidence, sign::Key};

const WHEN: &str = "2026-02-01T12:00:00Z";

pub(super) struct Bundle {
    pub(super) place: tempfile::TempDir,
    editor: Key,
    runner: Key,
}

fn write(dir: &Path, file: &str, data: &Value) {
    fs::write(dir.join(file), serde_json::to_vec(data).unwrap()).unwrap();
}

impl Bundle {
    pub(super) fn make() -> Self {
        let me = Self {
            place: tempfile::tempdir().unwrap(),
            editor: Key::generate("workshop").unwrap(),
            runner: Key::generate("runner").unwrap(),
        };
        fs::create_dir(me.folder()).unwrap();
        for key in [&me.editor, &me.runner] {
            fs::write(
                me.place.path().join(format!("{}.pub", key.id)),
                key.public_base64(),
            )
            .unwrap();
        }
        let rows: Vec<_> = (1..=5).map(|i| me.project(i)).collect();
        write(
            &me.folder(),
            "index.json",
            &json!({"office":"@coordinator:example.org","room":"development",
            "owner":"@owner:example.org","space":"workshop","observed":WHEN,"projects":rows,"image":sha256(b"tools")}),
        );
        me.sign();
        me
    }
    pub(super) fn folder(&self) -> std::path::PathBuf {
        self.place.path().join("board")
    }
    fn sign(&self) {
        let mut manifest = evidence::manifest(&self.folder(), WHEN).unwrap();
        manifest["schema_version"] = json!("gitfab.manifest.v1");
        write(
            &self.folder(),
            "manifest.json",
            &self.editor.sign(&manifest, "workshop.pub").unwrap(),
        );
    }
    pub(super) fn load(&self) -> Result<Board> {
        proof::load(&self.folder(), self.place.path())
    }
    pub(super) fn update(&self, file: &str, edit: impl FnOnce(&mut Value)) {
        let mut current: Value =
            serde_json::from_slice(&fs::read(self.folder().join(file)).unwrap()).unwrap();
        edit(&mut current);
        write(&self.folder(), file, &current);
        self.sign();
    }
    fn project(&self, i: u8) -> Value {
        let id = format!("DEMO-0{i}");
        let folder = self.folder().join(&id);
        fs::create_dir(&folder).unwrap();
        let sha = i.to_string().repeat(40);
        let candidate = "a".repeat(40);
        let repo = format!("example/repo-{i}");
        let release = format!("{id}-v1.2.3");
        let artifact = format!("{release}.spdx.json");
        let image = sha256(id.as_bytes());
        let sbom = json!({"spdxVersion":"SPDX-2.3","name":&id});
        let sbom_hash = sha256(&serde_json::to_vec(&sbom).unwrap());
        write(&folder, &artifact, &sbom);
        let mut receipt = json!({"schema_version":"gitfab.sbom-attestation.v1","project_id":id,"commit_sha":sha,
            "image_digest":image,"tag":"v1.2.3","sbom_ref":format!("sbom/{artifact}"),"runner_id":"worker",
            "sbom_digest":sbom_hash});
        let sign = |s: &Value| self.runner.sign(s, "runner.pub").unwrap();
        write(&folder, &format!("{artifact}.sig"), &sign(&receipt));
        let additional = json!({"schema_version":"gitfab.release.v1","release_id":release,"repo_ref":repo,
            "task_id":"job","git_backend":"github","artifact_digest":image,"image_ref":"private/test",
            "deployed_at":WHEN,"healthcheck":{"git_sha":sha,"version":"v1.2.3","result":"passed","exit_code":0},
            "rollback":{"result":"no_previous_release"}});
        receipt
            .as_object_mut()
            .unwrap()
            .extend(additional.as_object().unwrap().clone());
        write(&folder, "receipt.json", &sign(&receipt));
        let cases = sha256(b"tests");
        write(
            &folder,
            "tests-1.json",
            &json!({"round":1,"sha":sha,"passed":true,"cases_digest":cases,
            "exit_code":0,"platform":"linux/amd64","tested_image":image,
            "blackbox":{"ok":true,"sections":{"startup":{"passed":3,"failed":[]}}}}),
        );
        let proposal = format!("# {id} · 新需求\n\n需求正文");
        let proposal_hash = sha256(proposal.as_bytes());
        let protected = sha256(b"protected");
        write(
            &folder,
            "ci.json",
            &json!({"schema":"gitfab.project-ci.v1","project":id,"repo":repo,
            "sha":candidate,"baseline":candidate,"tree":"b".repeat(40),"source_digest":sha256(b"source"),
            "agent_spec":"2.0.0","log_digest":sha256(b"log"),"platform":"linux/amd64","verified":true,"exit_code":0,
            "proposal_digest":proposal_hash,"protected_digest":protected,"image":sha256(b"tools"),
            "reports":{"delivery":{"id":"delivery","state":"verified","passed":1,"reviewed":0,
                "items":[{"key":"probe","verdict":"pass","test":"check","source":"tests/delivery.rs"}]}}}),
        );
        json!({"project":{"id":id,"title":"check","backend":"github","repo":repo,"port":19200+u16::from(i),
            "branch":"test","baseline":candidate,"tests_digest":cases,"prd_digest":sha256(b"prd"),
            "production":{"schema":"gitfab.project.v1","proposal":proposal,"proposal_digest":proposal_hash,
            "protected_digest":protected,"suites":{"delivery":["probe"]}}},
            "seed":{"id":id,"sha":sha,"registry":image,"version":"v1.2.3","sbom":sbom_hash,"release":release,
                "report":3},"round":1,"run":"job",
            "observation":{"id":id,"platform":"github","slug":repo,"pr":7,
                "url":format!("https://github.com/{repo}/pull/7"),"sha":candidate,
                "target":"main","head_confirmed":true,"merged":false,"state":"open","last_read":WHEN,"ci":[]}})
    }
}

// @spec: readiness/proof
#[test]
fn authenticates_every_deployment_independently_of_the_signed_index() {
    let sample = Bundle::make();
    assert_eq!(sample.load().unwrap().targets.len(), 5);
    let old = fs::read(sample.folder().join("DEMO-02/receipt.json")).unwrap();
    fs::copy(
        sample.folder().join("DEMO-01/receipt.json"),
        sample.folder().join("DEMO-02/receipt.json"),
    )
    .unwrap();
    assert!(sample.load().is_err());
    sample.sign();
    assert!(sample.load().is_err());
    fs::write(sample.folder().join("DEMO-02/receipt.json"), old).unwrap();
    sample.sign();
    assert!(sample.load().is_ok());
    sample.update("DEMO-05/receipt.json", |event| {
        event["deployed_at"] = json!("2026-12-01T12:01:10Z");
    });
    assert!(sample.load().is_err());
    let more = Bundle::make();
    more.update("DEMO-02/DEMO-02-v1.2.3.spdx.json", |sbom| {
        sbom["name"] = json!("other");
    });
    assert!(more.load().is_err());
    let bad = Bundle::make();
    bad.update("DEMO-05/ci.json", |ci| {
        ci["reports"]["delivery"]["items"][0]["verdict"] = json!("fail");
    });
    assert!(bad.load().is_err());
    let repeated = Bundle::make();
    repeated.update("index.json", |idx| {
        idx["projects"][2] = idx["projects"][1].clone();
    });
    assert!(repeated.load().is_err());
}

// @spec: readiness/runtime
#[test]
fn fresh_runtime_checks_retain_only_the_last_confirmed_match() {
    let mut hist = History::default();
    let t = Target {
        sha: "1".repeat(40),
        tag: "v1.2.3".into(),
        image: sha256(b"image"),
    };
    let original = json!({"online":true,"sha":t.sha,"tag":t.tag,"image":t.image,"checked":100});
    assert_eq!(
        hist.project("test", &t, None, 98)["lastSuccess"],
        Value::Null
    );
    assert_eq!(
        hist.project("test", &t, Some(&original), 100)["state"],
        "matched"
    );
    for key in ["tag", "sha", "image", "online", "checked"] {
        let mut r = original.clone();
        r[key] = json!("changed");
        let res = hist.project("test", &t, Some(&r), 120);
        assert_ne!(res["state"], "matched");
        assert_eq!(res["lastSuccess"], 100);
    }
    assert_eq!(
        hist.project("test", &t, Some(&original), 400_001)["state"],
        "clock"
    );
    assert_eq!(hist.project("test", &t, None, 991)["lastSuccess"], 100);
}

// @spec: readiness/actions
#[test]
fn bounds_operations_to_the_selected_project_and_session() {
    let b = Bundle::make().load().unwrap();
    let payload = |msg| {
        serde_json::from_value::<Operation>(msg)
            .map_err(anyhow::Error::from)
            .and_then(|op| op.payload(&b, None))
    };
    let id = "DEMO-02";
    let sha = "2".repeat(40);
    let active = Session {
        remote: "1".repeat(32),
        until: Instant::now() + Duration::from_secs(90),
    };
    let msg = json!({"op":"tasks","id":id,"sha":sha,"task":{"op":"list"}});
    assert!(payload(msg.clone()).is_err());
    let own = serde_json::from_value::<Operation>(msg)
        .unwrap()
        .payload(&b, Some(&active))
        .unwrap();
    assert_eq!(own["task"]["session"], active.remote);
    for args in [
        json!({"op":"get","id":3,"session":active.remote}),
        json!({"op":"start","x":42}),
        json!({"op":"delete","id":7}),
        json!({"op":"add","text":"other"}),
    ] {
        assert!(payload(json!({"op":"tasks","task":args,"id":id,"sha":sha})).is_err());
    }
    assert!(payload(json!({"op":"notes","id":id,"sha":sha})).is_err());
    assert!(
        payload(json!({"op":"notes","id":"DEMO-04","sha":"4".repeat(40),"url":"http://host"}))
            .is_err()
    );
    assert!(payload(json!({"op":"inspect","id":"DEMO-01","sha":"1".repeat(40)})).is_ok());
    assert!(payload(json!({"op":"tasks","task":{"op":"start"},"id":id,"sha":sha})).is_ok());
    assert!(!private_ip(Ipv4Addr::new(192, 168, 1, 1)));
    assert!(private_ip(Ipv4Addr::new(100, 80, 50, 1)));
}

// @spec: readiness/state
#[test]
fn baseline_success_cannot_become_a_new_delivery() {
    let sample = Bundle::make();
    let view = sample.load().unwrap().view;
    assert_eq!(view["projects"].as_array().unwrap().len(), 5);
    for r in view["projects"].as_array().unwrap() {
        assert_eq!(r["candidate"]["state"], "open");
        assert_eq!(r["candidate"]["native"], "missing");
        assert_ne!(r["candidate"]["sha"], r["base"]["sha"]);
        assert!(r["newTask"].is_null());
    }
    sample.update("index.json", |v| {
        v["projects"][0]["observation"]["merged"] = json!(true);
        v["projects"][0]["observation"]["ci"] =
            json!([{"head_sha":"7".repeat(40),"status":"completed","conclusion":"success"}]);
        v["projects"][0]["newTask"] = json!({"state":"completed"});
    });
    let row = &sample.load().unwrap().view["projects"][0];
    assert_eq!(row["candidate"]["state"], "merged");
    assert_eq!(row["candidate"]["native"], "unbound");
    assert!(row["newTask"].is_null());
}

// @spec: dispatch/show
#[test]
fn the_board_does_not_upgrade_preview_or_control_to_approval() {
    let b = Bundle::make();
    let index: Value =
        serde_json::from_slice(&fs::read(b.folder().join("index.json")).unwrap()).unwrap();
    for (i, r) in index["projects"].as_array().unwrap().iter().enumerate() {
        let dir = b.folder().join(format!("DEMO-0{}", i + 1));
        let draft=crate::production::preview(&serde_json::to_vec(&json!({
            "project":r["project"],"request":"核对版本与回退路径","prd":"prd","instructions":"review",
            "current":{"src/main.rs":"fn main(){}"},"scaffold":{"Cargo.toml":"[package]"}
        })).unwrap()).unwrap();
        write(&dir, "preview.json", &draft);
    }
    b.update("index.json", |v| v["drafts"] = json!(true));
    let board = b.load().unwrap().view;
    for r in board["projects"].as_array().unwrap() {
        let d = &r["candidate"]["draft"];
        assert_eq!(d["project"], r["id"]);
        assert!(r["newTask"].is_null());
        assert_eq!(d["mode"], "preview");
        let modules = r["candidate"]["modulePreview"].as_array().unwrap();
        assert_eq!(modules.len(), 5);
        assert_eq!(modules[2]["requires"], json!(["behavior", "limits"]));
        assert!(modules.iter().all(|m| m.get("task_id").is_none()
            && m.get("state").is_none()
            && m.get("spec_digest").is_none()));
        assert!(modules[0]["route"].as_str().unwrap().contains("待授权"));
        assert!(
            d["body"]
                .as_str()
                .unwrap()
                .contains(modules[0]["scope"].as_str().unwrap())
        );
    }
    b.update("DEMO-01/preview.json", |v| {
        v["body"] = json!("pretend approval");
        v["draft_digest"] = json!(sha256(b"pretend approval"));
    });
    assert!(b.load().is_err());
    let b = Bundle::make();
    write(
        &b.folder(),
        "DEMO-01/negative.json",
        &json!({"passed":true}),
    );
    b.update("index.json", |v| v["negative"] = json!(true));
    assert!(b.load().is_err());
}

// @spec: promotion/presentation
#[test]
fn presentation_binds_typed_actions_to_one_displayed_release() {
    let mut board = Bundle::make().load().unwrap();
    let compare = json!({"op":"compare","id":"DEMO-01","sha":"1".repeat(40),"previous":true});
    let payload = |board: &Board, raw: Value| board.operation(raw)?.payload(board, None);
    assert!(payload(&board, compare.clone()).is_err());
    board.view["projects"][0]["newTask"] = json!({"revision":4,"state":"restored"});
    assert!(payload(&board, compare.clone()).is_err());
    let mut raw = compare;
    raw["revision"] = json!(4);
    assert_eq!(
        payload(&board, raw.clone()).unwrap()["op"],
        "compare_previous"
    );
    for (key, value) in [
        ("revision", json!(3)),
        ("sha", json!("2".repeat(40))),
        ("host", json!("localhost")),
        ("expected", json!("3".repeat(40))),
        ("url", json!("https://example.invalid/")),
    ] {
        let mut edited = raw.clone();
        edited[key] = value;
        assert!(payload(&board, edited).is_err());
    }
    board.view["projects"][0]["newTask"]["state"] = json!("rolled_back");
    assert!(payload(&board, raw).is_err());
    board.view["projects"][1]["newTask"] = json!({"revision":9,"state":"released"});
    let s = Session {
        remote: "a".repeat(32),
        until: Instant::now() + Duration::from_secs(42),
    };
    for name in ["all", "open", "done", "../", "", "ALL"] {
        let raw = json!({"op":"tasks","id":"DEMO-02","sha":"2".repeat(40),"revision":9,
            "task":{"op":"view","filter":name}});
        let accepted = board
            .operation(raw)
            .and_then(|op| op.payload(&board, Some(&s)));
        if matches!(name, "all" | "open" | "done") {
            let data = accepted.unwrap();
            assert_eq!(data["revision"], 9);
            assert_eq!(data["task"]["filter"], name);
        } else {
            assert!(accepted.is_err());
        }
    }
}

// @spec: access/proof
#[test]
fn signed_space_facts_are_scoped_and_contain_no_directory_or_aliases() {
    let b = Bundle::make();
    assert!(b.load().unwrap().view["access"].is_null());
    let sample = json!({
        "schema":"gitfab.space-access.v1","scope":sha256(b"project"),
        "actors":crate::digest(&["@owner:example.org","@coordinator:example.org"]).unwrap(),
        "production":false,
        "at":chrono::DateTime::parse_from_rfc3339(WHEN).unwrap().timestamp_millis(),
        "rooms":{"common":2,"eligible":2,"candidates":1,"pairRooms":0,"assigned":0}
    });
    write(&b.folder(), "access.json", &sample);
    assert!(b.load().is_err());
    b.update("index.json", |i| i["accessScope"] = sample["scope"].clone());
    let view = b.load().unwrap().view["access"].clone();
    assert_eq!(view["rooms"], sample["rooms"]);
    for field in ["scope", "actors"] {
        assert!(view.get(field).is_none());
    }
    for (key, invalid) in [
        ("scope", json!(sha256(b"other"))),
        ("actors", json!(sha256(b"wrong"))),
        ("at", json!(sample["at"].as_i64().unwrap() + 90_000)),
        ("room", json!("!other:server")),
        ("production", json!("true")),
    ] {
        let mut record = sample.clone();
        record[key] = invalid;
        write(&b.folder(), "access.json", &record);
        b.sign();
        assert!(b.load().is_err());
    }
    for key in ["eligible", "candidates", "pairRooms", "assigned"] {
        let mut record = sample.clone();
        record["rooms"][key] = json!(3);
        write(&b.folder(), "access.json", &record);
        b.sign();
        assert!(b.load().is_err());
    }
}

// @spec: check-binding/display
#[test]
fn matching_a_check_requires_the_local_receipt_and_the_pinned_candidate() {
    let b = Bundle::make();
    let read = || b.load().unwrap().view["projects"][0]["candidate"]["external"].clone();
    b.update("index.json", |d| {
        d["projects"][0]["observation"]["external"] = json!([["gitfab/linux-project", "success"]]);
    });
    assert_eq!(read(), "unbound");
    let ci: Value =
        serde_json::from_slice(&fs::read(b.folder().join("DEMO-01/ci.json")).unwrap()).unwrap();
    let proof = json!({"schema":"gitfab.github-check.v1","number":7,"repo":ci["repo"],
        "sha":ci["sha"],"context":"gitfab/linux-project","status_id":43,
        "receipt_digest":crate::production::checks::receipt_digest(&ci).unwrap(), "state":"success"});
    b.update("index.json", |d| {
        d["projects"][0]["observation"]["github_check"] = proof.clone();
    });
    assert_eq!(read(), "success");
    b.update("index.json", |d| {
        d["projects"][0]["observation"]["external"] = json!([["gitfab/linux-project", "failure"]]);
    });
    assert_eq!(read(), "failure");
    b.update("index.json", |d| {
        d["projects"][0]["observation"]["external"] = json!([["gitfab/linux-project", "success"]]);
        d["projects"][0]["observation"]["github_check"]["repo"] = json!("another/project");
    });
    assert_eq!(read(), "unbound");
    b.update("index.json", |d| {
        d["projects"][0]["observation"]["github_check"] = proof;
    });
    b.update("DEMO-01/ci.json", |data| {
        data["log_digest"] = json!(sha256(b"another run"));
    });
    assert_eq!(read(), "unbound");
}

// @spec: access/refresh
#[test]
fn role_updates_are_private_monotonic_and_specific_to_one_signed_board() {
    let mut sample = json!({
        "schema":"gitfab.space-access.v1","scope":sha256(b"project"),
        "actors":crate::digest(&["@owner:example.org","@coordinator:example.org"]).unwrap(),
        "production":false, "at":crate::now_ms()-5000,
        "rooms":{"common":2,"eligible":1,"candidates":0,"pairRooms":0,"assigned":0}
    });
    let b = Bundle::make();
    let home = b.place.path();
    let config = home.join("config");
    fs::create_dir(&config).unwrap();
    for name in ["runner.pub", "workshop.pub"] {
        fs::copy(home.join(name), config.join(name)).unwrap();
    }
    let archived = json!({"at":chrono::DateTime::parse_from_rfc3339(WHEN).unwrap().timestamp_millis(),
        "rooms":sample["rooms"],"actors":sample["actors"],"scope":sample["scope"],
        "schema":"gitfab.space-access.v1","production":false});
    write(&b.folder(), "access.json", &archived);
    b.update("index.json", |d| d["accessScope"] = sample["scope"].clone());
    let board = b.load().unwrap();
    assert!(readings::Feed::open(home, &board).unwrap().is_none());
    let sk = Key::generate("access").unwrap();
    fs::write(config.join("access.pub"), b.editor.public_base64()).unwrap();
    assert!(readings::Feed::open(home, &board).is_err());
    fs::write(config.join("access.pub"), sk.public_base64()).unwrap();
    let f = readings::Feed::open(home, &board).unwrap().unwrap();
    let mut payload = json!({"board": board.view});
    f.attach(&board, &mut payload);
    assert_eq!(payload["accessUpdate"]["state"], "unavailable");
    assert!(readings::save(home, &board, &b.editor, &sample).is_err());
    assert!(readings::save(home, &board, &Key::generate("access").unwrap(), &sample).is_err());
    for (field, bad) in [
        ("scope", json!(sha256(b"unknown"))),
        ("actors", json!(sha256(b"unexpected"))),
        ("member", json!("private")),
        ("at", json!(crate::now_ms() - 400_000)),
        ("at", json!(crate::now_ms() + 180_000)),
    ] {
        let mut row = sample.clone();
        row[field] = bad;
        assert!(readings::save(home, &board, &sk, &row).is_err());
    }
    let first = readings::save(home, &board, &sk, &sample).unwrap();
    f.attach(&board, &mut payload);
    assert_eq!(payload["accessUpdate"], first);
    assert_eq!(first["state"], "verified");
    assert_eq!(first["access"]["rooms"]["eligible"], 1);
    assert!(first["access"].get("actors").is_none());
    assert!(first["access"].get("scope").is_none());
    let file = f.path();
    let old = fs::read(file).unwrap();
    let stale = sample.clone();
    sample["at"] = json!(crate::now_ms());
    sample["rooms"]["candidates"] = json!(2);
    sample["rooms"]["pairRooms"] = json!(1);
    let updated = readings::save(home, &board, &sk, &sample).unwrap();
    assert!(readings::save(home, &board, &sk, &stale).is_err());
    f.attach(&board, &mut payload);
    assert_eq!(payload["accessUpdate"], updated);
    assert_eq!(payload["board"], b.load().unwrap().view);
    let latest = fs::read(file).unwrap();
    fs::write(file, old).unwrap();
    f.attach(&board, &mut payload);
    assert_eq!(payload["accessUpdate"], json!({"state":"unavailable"}));
    let mut bad: Value = serde_json::from_slice(&latest).unwrap();
    bad["reading"]["rooms"]["assigned"] = json!(1);
    fs::write(file, bad.to_string()).unwrap();
    f.attach(&board, &mut payload);
    assert_eq!(payload["accessUpdate"], json!({"state":"unavailable"}));
    b.update("index.json", |d| d["room"] = json!("newly signed"));
    let changed = b.load().unwrap();
    let other = readings::Feed::open(home, &changed).unwrap().unwrap();
    fs::write(other.path(), latest).unwrap();
    other.attach(&changed, &mut payload);
    assert_eq!(payload["accessUpdate"], json!({"state":"unavailable"}));
}
