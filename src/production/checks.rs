//! Verify the public commit status against the private Linux receipt.
use anyhow::{Result, ensure};
use gitfab_events::canonical::{canonical, sha256};
use serde_json::{Value, json};
use std::fmt::Write as _;

/// Keep the existing Python status protocol, including JSON's ASCII escapes.
/// This digest is separate from `GitFab`'s UTF-8 event signatures.
pub(crate) fn receipt_digest(receipt: &Value) -> Result<String> {
    let encoded = canonical(receipt)?;
    if encoded.bytes().all(|b| (0x20..=0x7e).contains(&b)) {
        return Ok(sha256(encoded.as_bytes()));
    }
    let mut ascii = String::with_capacity(encoded.len());
    for unit in encoded.encode_utf16() {
        if (0x20..=0x7e).contains(&unit) {
            ascii.push(char::from(u8::try_from(unit)?));
        } else {
            write!(&mut ascii, "\\u{unit:04x}")?;
        }
    }
    Ok(sha256(ascii.as_bytes()))
}

pub(crate) fn check(proof: &Value, number: u64, receipt: &Value) -> Result<()> {
    let status = proof["status_id"].as_u64().unwrap_or(0);
    ensure!(
        number > 0
            && status > 0
            && receipt["verified"] == true
            && receipt["exit_code"] == 0
            && proof
                == &json!({"schema":"gitfab.github-check.v1","number":number,
           "repo":receipt["repo"],"sha":receipt["sha"],"context":"gitfab/linux-project",
           "status_id":status,"receipt_digest":receipt_digest(receipt)?,"state":"success"}),
        "GitHub check does not match this project receipt"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // @spec: check-binding/archive
    #[test]
    fn github_projection_is_bound_to_the_exact_receipt() {
        // Reference created with Python json.dumps(sort_keys=True, separators=(",", ":")).
        assert_eq!(
            receipt_digest(&json!({"z":7,"a":"核对🚢\u{7f}\n"})).unwrap(),
            "sha256:616fe1fbcbb612933a6729ada99ae64c082fe22a9c791607d57c48a8ec10398b"
        );
        let ci = json!({"repo":"team/demo","sha":"2".repeat(40),"verified":true,
                   "exit_code":0,"detail":"已核对","log_digest":sha256(b"log")});
        let proof = json!({"schema":"gitfab.github-check.v1","number":3,"state":"success",
                    "repo":ci["repo"],"sha":ci["sha"],"context":"gitfab/linux-project",
                    "status_id":123,"receipt_digest":receipt_digest(&ci).unwrap()});
        check(&proof, 3, &ci).unwrap();
        assert!(check(&proof, 4, &ci).is_err());
        for (key, bad) in [
            ("context", json!("other")),
            ("receipt_digest", json!(sha256(b"other"))),
            ("repo", json!("team/elsewhere")),
            ("state", json!("pending")),
            ("sha", json!("3".repeat(40))),
            ("status_id", json!(0)),
            ("credential", json!("no extra fields")),
        ] {
            let mut changed = proof.clone();
            changed[key] = bad;
            assert!(check(&changed, 3, &ci).is_err(), "accepted {key}");
        }
        let mut repeated = ci;
        repeated["log_digest"] = json!(sha256(b"different log"));
        assert!(check(&proof, 3, &repeated).is_err());
    }
}
