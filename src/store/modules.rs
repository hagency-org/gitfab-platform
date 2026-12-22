//! Native card IDs are outside the immutable task journal. Bind them once, after
//! independent readback. They never grant authority or contribute to the ledger.
use super::{
    Context, Keyring, OptionalExtension, Result, Run, Store, Value, digest, ensure, json, params,
};
use std::collections::BTreeSet;

pub(crate) fn binding(r: &Run, parent: &str, ids: &[String]) -> Result<Value> {
    let plan = r.module_plan.as_ref().context("no module plan")?;
    ensure!(
        ids.len() == plan.items.len()
            && !ids.is_empty()
            && ids.iter().collect::<BTreeSet<_>>().len() == ids.len()
            && ids
                .iter()
                .all(|id| id != parent && crate::bridge::child_id(id)),
        "invalid module bindings"
    );
    Ok(
        json!({"schema_version":"gitfab.module-bindings.v1","run":r.id,"spec":r.spec.digest,
        "parent":parent,"plan":digest(plan)?,"ids":ids}),
    )
}

impl Store {
    // This transient diagnostic is local to one revision. It grants no execution
    // authority and must never appear as a signed event or in historical replay.
    pub(crate) fn mark_module_hold(&self, r: &Run, held: bool) -> Result<()> {
        let key = format!("module-hold:{}", r.id);
        let previous = self.setting(&key)?;
        let current = if held {
            r.version.to_string()
        } else {
            String::new()
        };
        if previous.as_deref().unwrap_or_default() != current {
            self.put(&key, &current)?;
            self.notify();
        }
        Ok(())
    }

    pub(crate) fn module_view(
        &self,
        s: &super::Snapshot,
        history: bool,
        monitor: Option<&Value>,
    ) -> Result<Value> {
        let r = &s.run;
        let Some(plan) = &r.module_plan else {
            return Ok(Value::Null);
        };
        if let Some(m) = monitor {
            ensure!(m["verified"] == true, "unverified activity");
        } else {
            self.verify_history(&r.id, Some(r))?;
        }
        let ids = if history {
            None
        } else {
            self.module_ids(r, s.board_id.as_deref().context("missing task board")?)?
        };
        ensure!(
            history || s.pending > 0 || ids.is_some(),
            "missing signed child binding"
        );
        let held = !history
            && self.setting(&format!("module-hold:{}", r.id))? == Some(r.version.to_string());
        Ok(
            json!({"verified":true,"plan":digest(plan)?,"cards":r.module_cards(),"ids":ids,"history":history, "held":held}),
        )
    }

    pub(crate) fn module_ids(&self, r: &Run, parent: &str) -> Result<Option<Vec<String>>> {
        self.read_modules(&*self.conn()?, r, parent)
    }

    pub(super) fn read_modules(
        &self,
        c: &super::Connection,
        r: &Run,
        parent: &str,
    ) -> Result<Option<Vec<String>>> {
        let raw: Option<String> = c
            .query_row(
                "SELECT binding FROM module_bindings WHERE run=?",
                [&r.id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(raw) = raw else { return Ok(None) };
        let mut ring = Keyring::default();
        ring.insert("workshop", &self.public_key)?;
        let mut value: Value = serde_json::from_str(&raw)?;
        ring.verify(&value)?;
        value
            .as_object_mut()
            .context("invalid binding")?
            .remove("signature");
        let ids: Vec<String> = serde_json::from_value(value["ids"].clone())?;
        ensure!(binding(r, parent, &ids)? == value, "module link changed");
        Ok(Some(ids))
    }

    pub(crate) fn save_modules(&self, r: &Run, parent: &str, ids: &[String]) -> Result<()> {
        let signed = self
            .key
            .as_ref()
            .context("read-only store")?
            .sign(&binding(r, parent, ids)?, "keys/workshop.pub")?;
        self.conn()?.execute(
            "INSERT OR IGNORE INTO module_bindings (run,binding)
            SELECT id,?1 FROM runs WHERE id=?2 AND board_id=?3",
            params![serde_json::to_string(&signed)?, r.id, parent],
        )?;
        ensure!(
            self.module_ids(r, parent)?.as_deref() == Some(ids),
            "conflicting module assignments"
        );
        Ok(())
    }
}

// A scoped query selects existing signed events. A shared commit can match
// several cards but there is only one memory record and one ledger entry.
pub(super) fn matches(name: &str, event: &Value, run: &Value) -> bool {
    let Some(key) = name.strip_prefix("card/") else {
        return event["module"] == name;
    };
    let Some(items) = run["module_plan"]["items"].as_array() else {
        return false;
    };
    if !items.iter().any(|item| item["key"] == key) {
        return false;
    }
    let phase = event["module"].as_str();
    match key {
        "behavior" | "limits" | "checks" => phase == Some("execute"),
        "review" => phase == Some("review"),
        "delivery" => matches!(phase, Some("release" | "deploy")),
        _ => false,
    }
}
