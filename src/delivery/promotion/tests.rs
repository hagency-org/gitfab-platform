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
