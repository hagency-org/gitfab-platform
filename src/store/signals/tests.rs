use super::*;

fn notice(name: &str) -> Value {
    json!({
        "type":"m.room.message","event_id":"$q","room_id":"!room:x","sender":"@impl:x",
        "content":{"body":"private text","msgtype":"m.notice",
           "m.relates_to":{"rel_type":"m.thread","event_id":"$job","is_falling_back":false},
           "org.hagency.request_event_id":"$job",
           "org.hagency.request_notice":{"version":1,"kind":name,"deviceState":"offline",
               "requestEventId":"$job","deviceName":"private device","observedAtMs":500}
        }
    })
}

// @spec: monitoring/source
#[test]
fn accept_only_the_intended_structured_status() {
    let ok = |v: &Value| Notice::candidate(v, "!room:x", "@impl:x", "$job");
    let waiting = notice("waiting");
    assert!(ok(&waiting));
    let known = Notice::from_content(&waiting["content"], "$job").unwrap();
    assert_eq!(known.device, "offline");
    assert_eq!(known.at, 500);
    assert!(!format!("{known:?}").contains("private"));
    for (k, v) in [
        ("sender", json!("@other:x")),
        ("room_id", json!("!other:x")),
        ("state_key", json!("")),
        ("type", json!("m.reaction")),
        ("event_id", json!("$job")),
        ("unsigned", json!({"redacted_because":{}})),
        ("unsigned", json!({"m.relations":{"m.replace":{}}})),
    ] {
        let mut other = waiting.clone();
        other[k] = v;
        assert!(!ok(&other));
    }
    for (k, v) in [
        ("msgtype", json!("m.text")),
        ("m.new_content", json!({})),
        ("org.hagency.request_event_id", json!("$other")),
        ("org.hagency.request_notice", json!({})),
        (
            "m.relates_to",
            json!({"rel_type":"m.thread","event_id":"$other"}),
        ),
    ] {
        let mut other = waiting.clone();
        other["content"][k] = v;
        assert!(!ok(&other));
    }
    for (k, v) in [
        ("version", json!(2)),
        ("requestEventId", json!("$other")),
        ("kind", json!("unknown")),
        ("observedAtMs", json!(-1)),
    ] {
        let mut other = waiting.clone();
        other["content"]["org.hagency.request_notice"][k] = v;
        assert!(!ok(&other));
    }
}

// @spec: monitoring/history
#[test]
fn append_only_history_survives_restart_and_rejects_tampering() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("history.db");
    let key = Key::generate("workshop").unwrap();
    let make = |version, state: &str, id: &str, request: &str| {
        json!({
            "schema_version":FORMAT,"run":"demo","revision":version,"state":state,
            "event":id,"request":request,"at":200
        })
    };
    let db = Connection::open(&file).unwrap();
    db.execute_batch(include_str!("../../schema.sql")).unwrap();
    db.execute_batch(
        "INSERT INTO runs VALUES('demo',4,10,'{}',NULL);
        INSERT INTO assignments VALUES('a','demo',2,'digest','$1',NULL,NULL);
        INSERT INTO assignments VALUES('b','demo',4,'digest','$3',NULL,NULL);",
    )
    .unwrap();
    let processing = make(2, "processing", "$2", "$1");
    assert!(append(&db, &key, "a", &processing).is_err());
    assert!(append(&db, &key, "a", &make(2, "dispatched", "$1", "$1")).unwrap());
    assert!(append(&db, &key, "a", &processing).unwrap());
    assert!(!append(&db, &key, "a", &processing).unwrap());
    assert!(append(&db, &key, "a", &make(2, "failed", "$2", "$1")).is_err());
    assert!(append(&db, &key, "b", &make(4, "dispatched", "$3", "$3")).unwrap());
    drop(db);
    let db = Connection::open(&file).unwrap();
    let public = key.public_base64();
    assert_eq!(read(&db, &public, "demo", 1).unwrap(), [] as [Value; 0]);
    assert_eq!(read(&db, &public, "demo", 2).unwrap().len(), 2);
    assert_eq!(read(&db, &public, "demo", 4).unwrap().len(), 3);
    let other = Key::generate("workshop").unwrap();
    assert!(read(&db, &other.public_base64(), "demo", 4).is_err());
    assert!(
        db.execute("UPDATE assignment_observations SET signed='{}'", [])
            .is_err()
    );
    assert!(
        db.execute("DELETE FROM assignment_observations", [])
            .is_err()
    );
    db.execute_batch("DROP TRIGGER assignment_observations_frozen;
       UPDATE assignment_observations SET signed=replace(signed,'processing','waiting') WHERE event='$2';").unwrap();
    assert!(read(&db, &public, "demo", 4).is_err());
}

// @spec: monitoring/workflow
#[test]
fn no_notice_can_be_mistaken_for_a_completed_action() {
    for (label, failure) in [
        ("waiting", false),
        ("processing", false),
        ("delivery", false),
        ("rejected", true),
        ("expired", true),
        ("interrupted", true),
        ("failed", true),
    ] {
        let state = Notice::from_content(&notice(label)["content"], "$job")
            .unwrap()
            .state;
        assert_eq!(state.terminal(), failure);
        assert_ne!(state, Signal::Received);
        assert_ne!(state, Signal::Dispatched);
    }
    for label in ["approved", "received", "dispatched", "success", "recovered"] {
        assert!(Notice::from_content(&notice(label)["content"], "$job").is_none());
    }
}
