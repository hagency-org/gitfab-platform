use super::*;

#[test]
fn each_post_needs_its_own_board_comment_even_after_revision_gaps() {
    let mut observed = json!({
        "coordinator":"@bot:t", "room":"!team:t", "request_event_id":"$request",
        "root":{"event_id":"$idea","sender":"@owner:t","origin_server_ts":10},
        "approval":{"event_id":"$ok","sender":"@owner:t","origin_server_ts":12},
        "events":[
            {"revision":1,"event_id":"$request","sender":"@bot:t","origin_server_ts":11,"comment_id":"cmt_one"},
            {"revision":3,"event_id":"$other","sender":"@bot:t","origin_server_ts":20,"comment_id":"cmt_two"}
        ]
    });
    check_observations(&observed).unwrap();
    observed["events"][1]["comment_id"] = json!("cmt_one");
    assert!(check_observations(&observed).is_err());
}

// @spec: promotion/handoff
#[test]
fn bind_each_handoff_and_observed_decision_to_the_archived_task() {
    let task = json!({
        "run": {
            "version": 6,
            "spec": {"digest":"spec-v2","approved_by":"@owner:t","approval_event":"$yes"},
            "input": {"matrix":true,"room":"!work:t","sender":"@owner:t","root":"$idea"},
            "build":{"pr":"pull/3","report":"tests/2"},
            "release":{"url":"releases/1"}
        },
        "events": [
            {"revision":1,"action":"task_created","thread":"$old","comment":"cmt_1"},
            {"revision":2,"action":"spec_denied","thread":"$no","comment":"cmt_2"},
            {"revision":3,"action":"spec_revised","thread":"$new","comment":"cmt_3"},
            {"revision":4,"action":"spec_approved","thread":"$ok","comment":"cmt_4"},
            {"revision":5,"action":"readback_verified"},
            {"revision":6,"action":"rollback_result","thread":"$back","comment":"cmt_6"}
        ]
    });
    let ix = json!({"revision":6,"spec":"spec-v2","pr":"pull/3","tests":"tests/2","release":"releases/1"});
    let observed = json!({
        "room":"!work:t", "request_event_id":"$new",
        "root":{"sender":"@owner:t","event_id":"$idea"},
        "approval":{"sender":"@owner:t","event_id":"$yes"},
        "events":[
            {"revision":1,"action":"task_created","event_id":"$old","comment_id":"cmt_1"},
            {"revision":2,"action":"spec_denied","event_id":"$no","comment_id":"cmt_2"},
            {"revision":3,"action":"spec_revised","event_id":"$new","comment_id":"cmt_3"},
            {"revision":4,"action":"spec_approved","event_id":"$ok","comment_id":"cmt_4"},
            {"revision":6,"action":"rollback_result","event_id":"$back","comment_id":"cmt_6"}
        ]
    });
    check_references(&task, &ix, None).unwrap();
    check_references(&task, &ix, Some(&observed)).unwrap();
    for field in ["revision", "spec", "pr", "tests", "release"] {
        let mut other = ix.clone();
        other[field] = Value::Null;
        assert!(check_references(&task, &other, None).is_err(), "{field}");
    }
    for (path, value) in [
        ("/request_event_id", json!("$old")),
        ("/room", json!("!else:t")),
        ("/root/event_id", json!("$other")),
        ("/approval/event_id", json!("$other")),
        ("/events/0/action", json!("spec_revised")),
        ("/events/4/revision", json!(5)),
        ("/events/3/event_id", json!("$other")),
        ("/events/2/comment_id", json!("cmt_else")),
    ] {
        let mut other = observed.clone();
        *other.pointer_mut(path).unwrap() = value;
        assert!(
            check_references(&task, &ix, Some(&other)).is_err(),
            "{path}"
        );
    }
    let mut other = observed.clone();
    other["root"]["sender"] = json!("@another:t");
    other["approval"]["sender"] = json!("@another:t");
    assert!(check_references(&task, &ix, Some(&other)).is_err());
    for i in 0..5 {
        let mut other = observed.clone();
        other["events"].as_array_mut().unwrap().remove(i);
        assert!(check_references(&task, &ix, Some(&other)).is_err());
    }
    let mut invalid = task;
    invalid["run"]["input"]["matrix"] = json!(false);
    assert!(check_references(&invalid, &ix, Some(&observed)).is_err());
}
