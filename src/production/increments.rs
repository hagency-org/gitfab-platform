//! Additional automated acceptance is stored with the operator, separately from
//! Agent-edited source. Include the digest and intended behavior in the Human review.
use crate::{is_digest, is_sha};
use anyhow::{Context, Result, ensure};
use gitfab_events::canonical::sha256;
use serde_json::{Value, json};

const VERSION: &str = "gitfab.increment.v1";
const HTTP: &str = include_str!("../../acceptance/increments/http.inc");
const KEYS: [&str; 2] = ["behavior", "limits"];

pub(crate) struct Gate {
    pub(crate) text: &'static str,
    pub(crate) digest: String,
    tests: [&'static str; 2],
}

macro_rules! project {
    ($id:literal, $prefix:expr) => {
        (
            include_str!(concat!("../../acceptance/increments/", $id, ".md")),
            include_str!(concat!("../../acceptance/increments/", $id, ".inc")),
            $prefix,
        )
    };
}

pub(crate) fn definition(id: &str) -> Result<Gate> {
    let (text, source, prefix) = match id {
        "DEMO-01" => project!("DEMO-01", HTTP),
        "DEMO-02" => project!("DEMO-02", HTTP),
        "DEMO-03" => project!("DEMO-03", HTTP),
        "DEMO-04" => project!("DEMO-04", ""),
        "DEMO-05" => project!("DEMO-05", ""),
        _ => anyhow::bail!("unknown increment"),
    };
    let digest = sha256(format!("{VERSION}\0{text}\0{prefix}{source}").as_bytes());
    let mut tests = [""; 2];
    for (index, key) in KEYS.iter().enumerate() {
        tests[index] = source
            .split_once(&format!("// @spec: increment/{key}\n#[test]\nfn "))
            .and_then(|(_, rest)| rest.split_once('('))
            .context("missing increment binding")?
            .0;
    }
    Ok(Gate {
        text,
        digest,
        tests,
    })
}

impl Gate {
    pub(crate) fn criteria(&self) -> Result<String> {
        let excerpt = self
            .text
            .split_once("\n## 目标\n")
            .and_then(|(_, rest)| rest.split_once("\n## 相关文档"))
            .context("invalid project criteria")?
            .0;
        Ok(excerpt
            .replace("\n## 验收\n", "\n")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "))
    }

    fn validate(
        &self,
        row: &Value,
        id: &str,
        commit: &str,
        image: &str,
        passed: bool,
    ) -> Result<()> {
        ensure!(
            row["project"] == id
                && row["sha"] == commit
                && is_sha(commit)
                && row["image"] == image
                && is_digest(image)
                && row["gate"] == self.digest
                && row["source"].as_str().is_some_and(is_digest)
                && row["log_digest"].as_str().is_some_and(is_digest)
                && row["verdict"] == if passed { "passed" } else { "missing" }
                && row["exit_code"] == i32::from(!passed),
            "unbound before/after test"
        );
        let items: Vec<_>=self.tests.iter().zip(KEYS).map(|(test,key)|
            json!({"key":key,"test":test,"source":"tests/increment.rs","verdict":if passed{"pass"}else{"fail"}})).collect();
        ensure!(
            row["items"] == Value::Array(items),
            "unexpected increment test"
        );
        Ok(())
    }

    pub(crate) fn control(&self, row: &Value, ci: &Value) -> Result<()> {
        let id = ci["project"].as_str().context("missing project")?;
        let image = ci["image"].as_str().context("missing image")?;
        self.validate(
            row,
            id,
            ci["baseline"].as_str().context("missing baseline")?,
            image,
            false,
        )?;
        ensure!(row["source"] == ci["source_digest"], "different baseline");
        Ok(())
    }

    pub(crate) fn check_pair(&self, ci: &Value) -> Result<()> {
        let pair = &ci["increment"];
        let id = ci["project"].as_str().context("missing project")?;
        let image = ci["image"].as_str().context("missing image")?;
        ensure!(
            pair["schema"] == VERSION
                && pair["spec"] == ci["spec_digest"]
                && pair["spec"].as_str().is_some_and(is_digest)
                && ci["sha"] != ci["baseline"],
            "expected independent verification of the approved increment"
        );
        self.validate(
            &pair["before"],
            id,
            ci["baseline"].as_str().context("missing baseline")?,
            image,
            false,
        )?;
        self.validate(
            &pair["after"],
            id,
            ci["sha"].as_str().context("missing candidate")?,
            image,
            true,
        )?;
        ensure!(
            pair["before"]["source"] != pair["after"]["source"]
                && pair["after"]["source"] == ci["source_digest"],
            "candidate did not change or was not retested"
        );
        Ok(())
    }
}
