//! A separate drill runner may prove a switch, never a new release or a live user approval.
use super::{Snapshot, field, read, verify};
use crate::{Project, is_digest};
use anyhow::{Result, ensure};
use gitfab_events::{canonical::sha256, identity, schema, sign::Keyring};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path};

fn attest(snapshot: &Snapshot<'_>, ring: &Keyring, folder: &str, r: &Value) -> Result<()> {
    let file = field(r, "sbom_ref")?;
    let filename = format!(
        "sbom/{}-{}.spdx.json",
        field(r, "project_id")?,
        field(r, "tag")?
    );
    ensure!(
        file == filename
            && filename[5..]
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b".-".contains(&c)),
        "unexpected material list path"
    );
    let path = format!("{folder}/{file}");
    let document = snapshot.bytes(&path)?;
    let sig = snapshot.json(&format!("{path}.sig"))?;
    verify(ring, "runner", &sig)?;
    let hash = sha256(&document);
    ensure!(
        sig["schema_version"] == "gitfab.sbom-attestation.v1"
            && r["sbom_digest"] == hash
            && serde_json::from_slice::<Value>(&document)?["spdxVersion"] == "SPDX-2.3"
            && snapshot.bytes(&format!("{path}.sha256"))?
                == format!("{}  {}\n", &hash[7..], &filename[5..]).as_bytes(),
        "invalid material list"
    );
    for field in [
        "tag",
        "project_id",
        "runner_id",
        "image_digest",
        "commit_sha",
        "sbom_ref",
        "sbom_digest",
    ] {
        ensure!(r[field] == sig[field], "invalid material list identity");
    }
    Ok(())
}

fn chain(events: &[Value], key: &Keyring, p: &Project, base: &Value) -> Result<Vec<Value>> {
    ensure!(
        events.len() == 8 && identity::check(events).is_empty(),
        "missing exercise records"
    );
    let mut unique = BTreeSet::new();
    let mut output = vec![];
    for pair in events.as_chunks::<2>().0 {
        let r = &pair[0];
        verify(key, "runner", r)?;
        let id = field(r, "release_id")?;
        let expected = identity::for_event(
            r,
            &format!("identity:{id}"),
            field(r, "deployed_at")?,
            "system",
        );
        ensure!(
            schema::validate(r)? == schema::RELEASE
                && expected.as_ref() == Some(&pair[1])
                && unique.insert(id)
                && r["project_id"] == p.id
                && r["repo_ref"] == p.repo
                && r["git_backend"] == p.backend
                && r["artifact_digest"] == r["image_digest"]
                && is_digest(field(r, "image_digest")?)
                && r["healthcheck"]["result"] == "passed"
                && r["healthcheck"]["exit_code"] == 0
                && r["healthcheck"]["git_sha"] == r["commit_sha"]
                && r["healthcheck"]["version"] == r["tag"],
            "drill receipt failed validation"
        );
        output.push(json!({"tag":r["tag"],"sha":r["commit_sha"],"time":r["deployed_at"],"image":r["image_digest"],
            "receipt":id,"digest":r["signature"]["payload_digest"],"sbom":r["sbom_digest"]}));
    }
    let (seed, new, back, restored) = (&events[0], &events[2], &events[4], &events[6]);
    ensure!(
        seed["commit_sha"] == base["sha"]
            && seed["tag"] == base["tag"]
            && seed["task_id"] == base["run"]
            && seed["commit_sha"] != new["commit_sha"]
            && seed["tag"] != new["tag"]
            && seed["image_digest"] != new["image_digest"]
            && new["rollback"]["target_release_id"] == seed["release_id"],
        "no distinct verified release pair"
    );
    crate::receipt::switch(new, back, &seed["release_id"])?;
    crate::receipt::switch(back, restored, &new["release_id"])?;
    for (before, after) in [(seed, back), (new, restored)] {
        for field in [
            "task_id",
            "tag",
            "commit_sha",
            "image_digest",
            "image_ref",
            "sbom_ref",
            "sbom_digest",
        ] {
            ensure!(before[field] == after[field], "changed rollback target");
        }
    }
    Ok(output)
}

pub(super) fn load(
    snapshot: &Snapshot<'_>,
    keys: &Path,
    p: &Project,
    base: &Value,
) -> Result<Value> {
    let text = String::from_utf8(read(&keys.join("exercise.pub"))?)?;
    for name in ["workshop", "runner"] {
        ensure!(
            String::from_utf8(read(&keys.join(format!("{name}.pub")))?)?.trim() != text.trim(),
            "drill must have its own signing key"
        );
    }
    let mut key = Keyring::default();
    key.insert("runner", text.trim())?;
    let folder = format!("{}/exercise", p.id);
    let data = String::from_utf8(snapshot.bytes(&format!("{folder}/receipts.jsonl"))?)?;
    let events = data
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<Vec<Value>, _>>()?;
    let result = chain(&events, &key, p, base)?;
    attest(snapshot, &key, &folder, &events[0])?;
    attest(snapshot, &key, &folder, &events[2])?;
    Ok(json!(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gitfab_events::sign::Key;

    fn project() -> Project {
        Project {
            id: "DEMO-01".into(),
            title: "version".into(),
            backend: "github".into(),
            repo: "team/r".into(),
            port: 18001,
            branch: "main".into(),
            baseline: "3".repeat(40),
            prd_digest: sha256(b"prd"),
            tests_digest: sha256(b"tests"),
            production: None,
        }
    }

    fn append(log: &mut Vec<Value>, key: &Key, tag: &str, id: &str, hop: &Value) {
        let at = "2026-11-01T12:00:00Z";
        let sha = tag.repeat(40);
        let image = sha256(tag.as_bytes());
        let r=key.sign(&json!({
            "schema_version":"gitfab.release.v1","release_id":id,"repo_ref":"team/r",
            "task_id":tag,"git_backend":"github","artifact_digest":image,"image_ref":"registry/local",
            "deployed_at":at,"project_id":"DEMO-01","commit_sha":sha,"image_digest":image,"tag":tag,
            "sbom_ref":"sbom/s.spdx.json","runner_id":"drill","sbom_digest":sha256(b"inventory"),
            "healthcheck":{"git_sha":sha,"version":tag,"result":"passed","exit_code":0},"rollback":hop
        }),"runner.pub").unwrap();
        let who = identity::for_event(&r, &format!("identity:{id}"), at, "system").unwrap();
        log.extend([r, who]);
    }

    // @spec: restore/exercise
    #[test]
    fn requires_an_independent_ordered_signed_drill() {
        let key = Key::generate("runner").unwrap();
        let mut keys = Keyring::default();
        keys.insert("runner", &key.public_base64()).unwrap();
        let mut log = vec![];
        append(
            &mut log,
            &key,
            "a",
            "one",
            &json!({"result":"no_previous_release"}),
        );
        append(
            &mut log,
            &key,
            "b",
            "two",
            &json!({"result":"available","target_release_id":"one"}),
        );
        append(
            &mut log,
            &key,
            "a",
            "three",
            &json!({"result":"passed","exit_code":0,"from_release_id":"two","target_release_id":"one"}),
        );
        append(
            &mut log,
            &key,
            "b",
            "four",
            &json!({"result":"passed","exit_code":0,"from_release_id":"three","target_release_id":"two"}),
        );
        let p = project();
        let base = json!({"sha":"a".repeat(40),"tag":"a","run":"a"});
        assert_eq!(chain(&log, &keys, &p, &base).unwrap().len(), 4);
        assert!(chain(&log, &Keyring::default(), &p, &base).is_err());
        assert!(chain(&log[..6], &keys, &p, &base).is_err());
        let mut bad = log.clone();
        bad[7]["task_id"] = json!("other");
        assert!(chain(&bad, &keys, &p, &base).is_err());
        let mut bad = log.clone();
        bad[2]["tag"] = json!("a");
        assert!(chain(&bad, &keys, &p, &base).is_err());
        log.swap(0, 4);
        log.swap(1, 5);
        assert!(chain(&log, &keys, &p, &base).is_err());
    }
}
