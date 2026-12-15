//! Merge the target Cargo graph with Syft's image inventory before signing.
//! Static binaries may have no package data left in the final image.

use std::collections::BTreeSet;

use gitfab_events::canonical::sha256;
use serde_json::{Value, json};

fn list<'a>(v: &'a Value, key: &str) -> Result<&'a Vec<Value>, String> {
    v[key]
        .as_array()
        .ok_or_else(|| format!("missing {key} in inventory"))
}

fn text<'a>(v: &'a Value, key: &str) -> Result<&'a str, String> {
    v[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("missing inventory string {key}"))
}

fn link(document: &Value, graph: &Value) -> Result<Value, String> {
    let containers = list(document, "packages")?
        .iter()
        .filter(|p| p["primaryPackagePurpose"] == "CONTAINER")
        .collect::<Vec<_>>();
    let [container] = containers.as_slice() else {
        return Err("expected a single image package".into());
    };
    let [root] = list(graph, "roots")?.as_slice() else {
        return Err("expected one application".into());
    };
    Ok(
        json!({"spdxElementId":text(container,"SPDXID")?,"relationshipType":"CONTAINS","relatedSpdxElement":root}),
    )
}

fn is_sha(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

/// Verify that the SPDX document includes the exact Cargo graph in the test report.
/// Reject duplicate IDs, dangling dependencies, and a missing or unbound root.
pub fn verify_inventory(document: &Value, graph: &Value) -> Result<(), String> {
    if graph["schema"] != "gitfab.cargo.v1"
        || !text(graph, "lock_digest")?
            .strip_prefix("sha256:")
            .is_some_and(is_sha)
    {
        return Err("unknown Cargo graph or invalid lock digest".into());
    }
    let packages = list(document, "packages")?;
    let mut present = BTreeSet::new();
    for pkg in packages {
        if !present.insert(text(pkg, "SPDXID")?) {
            return Err("duplicate SPDX ID".into());
        }
    }
    let contains = link(document, graph)?;
    let root = text(&contains, "relatedSpdxElement")?;
    let mut names = BTreeSet::new();
    for p in list(graph, "packages")? {
        let id = text(p, "SPDXID")?;
        let fingerprint =
            sha256(format!("{}@{}", text(p, "name")?, text(p, "versionInfo")?).as_bytes());
        if id != format!("SPDXRef-Cargo-{}", &fingerprint[7..27])
            || !names.insert(id)
            || !packages.contains(p)
        {
            return Err("SPDX package does not match locked graph".into());
        }
        text(p, "licenseDeclared")?;
        if root == id {
            if p["primaryPackagePurpose"] != "APPLICATION" {
                return Err("wrong root type".into());
            }
        } else if p["primaryPackagePurpose"] != "LIBRARY"
            || p["checksums"][0]["algorithm"] != "SHA256"
            || !is_sha(text(&p["checksums"][0], "checksumValue")?)
        {
            return Err("missing crate checksum".into());
        }
    }
    if !names.contains(root)
        || present
            .iter()
            .filter(|n| n.starts_with("SPDXRef-Cargo-"))
            .count()
            != names.len()
    {
        return Err("unbound or additional Cargo package".into());
    }
    let relations = list(document, "relationships")?;
    if !relations.contains(&contains) {
        return Err("application missing from container".into());
    }
    let mut edges = BTreeSet::new();
    for edge in list(graph, "relationships")? {
        let src = text(edge, "spdxElementId")?;
        let dst = text(edge, "relatedSpdxElement")?;
        let kind = text(edge, "relationshipType")?;
        if src == dst
            || !names.contains(src)
            || !names.contains(dst)
            || !matches!(kind, "DEPENDS_ON" | "BUILD_DEPENDENCY_OF")
            || !edges.insert((src, dst, kind))
            || !relations.contains(edge)
        {
            return Err("invalid or omitted Cargo dependency".into());
        }
    }
    Ok(())
}

pub(super) fn augment(
    sbom: &[u8],
    report: &[u8],
    lock: &[u8],
    commit: &str,
    image: &str,
) -> Result<Vec<u8>, String> {
    let mut doc: Value = serde_json::from_slice(sbom).map_err(|e| e.to_string())?;
    let test: Value = serde_json::from_slice(report).map_err(|e| e.to_string())?;
    let graph = &test["cargo"];
    if test["passed"] != true
        || test["exit_code"] != 0
        || test["sha"] != commit
        || test["tested_image"] != image
        || graph["lock_digest"] != sha256(lock)
    {
        return Err("test, image, source or Cargo.lock mismatch".into());
    }
    let contains = link(&doc, graph)?;
    for key in ["packages", "relationships"] {
        doc[key]
            .as_array_mut()
            .ok_or_else(|| format!("no {key} in SPDX"))?
            .extend(list(graph, key)?.iter().cloned());
    }
    doc["relationships"]
        .as_array_mut()
        .ok_or("no relationships")?
        .push(contains);
    doc["creationInfo"]["creators"]
        .as_array_mut()
        .ok_or("no SPDX creators")?
        .push(json!(concat!(
            "Tool: gitfab-runner-",
            env!("CARGO_PKG_VERSION")
        )));
    doc["comment"] = json!(format!(
        "Cargo.lock {} at commit {commit}. The locked target graph includes build dependencies and excludes dev-only dependencies.",
        text(graph, "lock_digest")?
    ));
    verify_inventory(&doc, graph)?;
    serde_json::to_vec_pretty(&doc).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn binds_graph_to_image_and_lock() {
        let id = format!("SPDXRef-Cargo-{}", &sha256(b"demo@1")[7..27]);
        let app = json!({"SPDXID":id,"primaryPackagePurpose":"APPLICATION","name":"demo","versionInfo":"1","licenseDeclared":"NOASSERTION"});
        let graph = json!({"schema":"gitfab.cargo.v1","lock_digest":sha256(b"lock"),"roots":[id],"packages":[app],"relationships":[]});
        let report =
            json!({"passed":true,"exit_code":0,"sha":"test","tested_image":"image","cargo":graph})
                .to_string();
        let doc=json!({"packages":[{"SPDXID":"SPDXRef-img","primaryPackagePurpose":"CONTAINER"}],"relationships":[],"creationInfo":{"creators":[]}}).to_string();
        let build = |lock: &[u8], image: &str| {
            augment(doc.as_bytes(), report.as_bytes(), lock, "test", image)
        };
        assert!(build(b"changed", "image").is_err());
        assert!(build(b"lock", "substitute").is_err());
        let mut merged: Value = serde_json::from_slice(&build(b"lock", "image").unwrap()).unwrap();
        verify_inventory(&merged, &graph).unwrap();
        let mut stale = graph.clone();
        stale["relationships"] = json!([{"relationshipType":"DEPENDS_ON","spdxElementId":id,"relatedSpdxElement":"SPDXRef-ghost"}]);
        assert!(verify_inventory(&merged, &stale).is_err());
        merged["relationships"] = json!([]);
        assert!(verify_inventory(&merged, &graph).is_err());
        merged["packages"] = json!([app, app]);
        assert!(verify_inventory(&merged, &graph).is_err());
    }
}
