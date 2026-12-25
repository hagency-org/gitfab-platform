use super::*;

// @spec: promotion/timeline
#[test]
fn a_missing_spec_revision_cannot_be_disguised_as_a_private_readback() {
    let task = json!({
        "event_id":"gf-a-2", "actor_id":"@owner:lab", "phase":"spec", "status":"queued",
        "timestamp":"2026-12-01T12:00:00Z",
        "signature":{"payload_digest":"digest","signature_base64":"signature"}
    });
    let memory = json!({"action":"spec_revised", "token_delta":1});
    let row = json!({
        "revision":2, "event_id":"gf-a-2", "actor":"@owner:lab", "action":"spec_revised",
        "phase":"spec", "status":"queued", "at":"2026-12-01T12:00:00Z",
        "digest":"digest", "signature":"signature", "key_event":null, "delta":1,
        "thread":"$new", "comment":"cmt_new"
    });
    check_event_row(&row, 2, &task, &memory).unwrap();
    for (field, value) in [
        ("revision", json!(7)),
        ("event_id", json!("gf-a-3")),
        ("action", json!("readback_verified")),
        ("actor", json!("@different:lab")),
        ("delta", json!(0)),
        ("digest", json!("another")),
        ("signature", json!("another")),
        ("key_event", json!("task_created")),
    ] {
        let mut other = row.clone();
        other[field] = value;
        assert!(
            check_event_row(&other, 2, &task, &memory).is_err(),
            "{field}"
        );
    }
}
