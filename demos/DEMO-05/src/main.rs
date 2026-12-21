//! Independent, offline verifier for the GitFab demonstration ledger.
mod runtime;

use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::DateTime;
use ed25519_dalek::{Signature, VerifyingKey};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{BufRead, BufReader},
    path::Path,
    process::ExitCode,
};

const GROUPS: [&str; 4] = ["project", "module", "spec", "contributor"];
const DATA: [&str; 14] = [
    "event_id",
    "schema_version",
    "task_id",
    "project",
    "module",
    "spec",
    "contributor",
    "timestamp",
    "action",
    "input_digest",
    "output_digest",
    "token_delta",
    "signature",
    "corrects",
];

fn digest_form(s: &str) -> bool {
    s.strip_prefix("sha256:").is_some_and(|v| {
        v.len() == 64
            && v.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    })
}

fn verify(row: &Value, keys: &Path) -> Result<(), &'static str> {
    let fields = row.as_object().ok_or("invalid_field")?;
    if fields.keys().any(|k| !DATA.contains(&k.as_str())) {
        return Err("invalid_field");
    }
    if row["token_delta"].is_f64() {
        return Err("non_integer");
    }
    if !row["token_delta"].is_i64() {
        return Err("invalid_field");
    }
    for &k in &DATA[..11] {
        if !row[k].as_str().is_some_and(|v| !v.trim().is_empty()) {
            return Err("invalid_field");
        }
    }
    if fields
        .get("corrects")
        .is_some_and(|x| x.as_str().is_none_or(str::is_empty))
        || !matches!(
            row["schema_version"].as_str(),
            Some("gitfab.memory.v1" | "gitfab.token.v1")
        )
        || DateTime::parse_from_rfc3339(row["timestamp"].as_str().unwrap()).is_err()
        || !digest_form(row["input_digest"].as_str().unwrap())
        || !digest_form(row["output_digest"].as_str().unwrap())
    {
        return Err("invalid_field");
    }
    let sig = &row["signature"];
    if sig["algorithm"] != "ed25519"
        || sig.as_object().is_none_or(|s| s.len() != 5)
        || !sig["public_key_ref"]
            .as_str()
            .is_some_and(|r| !r.is_empty())
    {
        return Err("invalid_field");
    }
    let key_id = sig["key_id"].as_str().ok_or("invalid_field")?;
    if key_id.is_empty()
        || key_id.len() > 120
        || !key_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    {
        return Err("invalid_field");
    }
    // Trust only a file in the supplied keyring, never the reference advertised by an event.
    let file = keys.join(format!("{key_id}.pub"));
    if !fs::symlink_metadata(&file).is_ok_and(|m| m.is_file()) {
        return Err("unknown_key");
    }
    let public = fs::read_to_string(file).map_err(|_| "unknown_key")?;
    let bytes: [u8; 32] = STANDARD
        .decode(public.trim())
        .ok()
        .and_then(|v| v.try_into().ok())
        .ok_or("unknown_key")?;
    let key = VerifyingKey::from_bytes(&bytes).map_err(|_| "unknown_key")?;
    let raw: [u8; 64] = STANDARD
        .decode(sig["signature_base64"].as_str().ok_or("invalid_field")?)
        .ok()
        .and_then(|v| v.try_into().ok())
        .ok_or("bad_signature")?;
    let mut payload = fields.clone();
    payload.remove("signature");
    // serde_json's default map is a BTreeMap. We deliberately do not enable preserve_order.
    let canonical = Value::Object(payload).to_string();
    let hash = format!(
        "sha256:{}",
        hex::encode(Sha256::digest(canonical.as_bytes()))
    );
    if sig["payload_digest"] != hash {
        return Err("bad_signature");
    }
    key.verify_strict(canonical.as_bytes(), &Signature::from_bytes(&raw))
        .map_err(|_| "bad_signature")
}

#[derive(Default)]
struct Ledger {
    rows: BTreeMap<String, (usize, Value)>,
    duplicates: usize,
    events: usize,
    conflicts: Vec<Value>,
    errors: Vec<Value>,
}

impl Ledger {
    fn consume(&mut self, line: usize, text: &str, keys: &Path) {
        if text.trim().is_empty() {
            return;
        }
        self.events += 1;
        let parsed = serde_json::from_str::<Value>(text)
            .map_err(|_| "invalid_json")
            .and_then(|row| {
                verify(&row, keys)?;
                Ok(row)
            });
        match parsed {
            Err(code) => self.errors.push(json!({"line":line,"code":code})),
            Ok(row) => {
                let id = row["event_id"].as_str().unwrap();
                match self.rows.get(id) {
                    Some((_, existing)) if existing == &row => self.duplicates += 1,
                    Some((first, _)) => self
                        .conflicts
                        .push(json!({"event_id":id,"lines":[first,line]})),
                    None => {
                        self.rows.insert(id.to_string(), (line, row));
                    }
                }
            }
        }
    }
    fn result(mut self) -> Value {
        let mut total = 0i128;
        let mut groups: [BTreeMap<&str, i128>; 4] = Default::default();
        for (line, row) in self.rows.values() {
            if let Some(target) = row["corrects"].as_str() {
                if target == row["event_id"] || !self.rows.contains_key(target) {
                    self.errors
                        .push(json!({"line":line,"code":"invalid_field"}));
                }
            }
            let delta = i128::from(row["token_delta"].as_i64().unwrap());
            total += delta;
            for (i, field) in GROUPS.iter().enumerate() {
                *groups[i].entry(row[*field].as_str().unwrap()).or_default() += delta;
            }
        }
        if i64::try_from(total).is_err()
            || groups
                .iter()
                .any(|items| items.values().any(|v| i64::try_from(*v).is_err()))
        {
            self.errors
                .push(json!({"line":self.events,"code":"invalid_field"}));
        }
        if !self.conflicts.is_empty() || !self.errors.is_empty() {
            return json!({"ok":false,"conflicts":self.conflicts,"errors":self.errors});
        }
        let mut result =
            json!({"ok":true,"events":self.events,"duplicates":self.duplicates,"total":total});
        for (name, groups) in GROUPS.iter().zip(groups) {
            result[format!("by_{name}")] = json!(groups);
        }
        result
    }
}

fn read(args: &[String]) -> Result<(Value, bool), String> {
    const USAGE: &str = "usage: ledger --keys DIR [--report md] FILE.jsonl ...";
    let mut args = args.iter();
    let mut md = false;
    let mut keys = None;
    let mut paths = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--keys" if keys.is_none() => keys = args.next().map(Path::new),
            "--report" if !md && args.next().is_some_and(|kind| kind == "md") => md = true,
            file if !file.starts_with('-') => paths.push(file),
            _ => return Err(USAGE.into()),
        }
    }
    if paths.is_empty() {
        return Err(USAGE.into());
    }
    let dir = keys.filter(|k| k.is_dir()).ok_or(USAGE)?;
    let mut ledger = Ledger::default();
    let mut line = 0;
    for path in paths {
        let file = fs::File::open(path).map_err(|e| format!("{path}: {e}"))?;
        for row in BufReader::new(file).lines() {
            line += 1;
            ledger.consume(line, &row.map_err(|e| e.to_string())?, dir);
        }
    }
    Ok((ledger.result(), md))
}
fn main() -> ExitCode {
    let args = env::args().skip(1).collect::<Vec<_>>();
    if args == ["serve"] {
        return runtime::serve(65536, |_, _, _| runtime::missing());
    }
    match read(&args) {
        Err(e) => {
            eprintln!("ledger: {e}");
            ExitCode::from(2)
        }
        Ok((result, md)) => {
            if result["ok"] != true {
                println!("{result}");
                return ExitCode::from(1);
            }
            if md {
                println!(
                    "# Open Token 演示账本\n\n共 {} 条记录，去重 {} 条，合计 {} 单位。",
                    result["events"], result["duplicates"], result["total"]
                );
                for group in GROUPS {
                    println!("\n## {group}\n");
                    for (name, amount) in result[format!("by_{group}")].as_object().unwrap() {
                        println!("- {name}　{amount}")
                    }
                }
            } else {
                println!("{result}")
            }
            ExitCode::SUCCESS
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn check(name: &str) -> Value {
        read(&[
            "--keys".into(),
            "tests/fixtures/keys".into(),
            format!("tests/fixtures/{name}.jsonl"),
        ])
        .unwrap()
        .0
    }
    // @spec: behavior/valid_and_duplicate
    #[test]
    fn valid_and_duplicate() {
        let valid = check("valid");
        assert_eq!(valid["total"], 13);
        assert_eq!(valid["by_module"]["ledger"], 9);
        let duplicate = check("duplicate");
        assert_eq!(duplicate["events"], 5);
        assert_eq!(duplicate["duplicates"], 1);
        assert_eq!(duplicate["total"], 13);
    }
    // @spec: behavior/conflicts_exclude_total
    #[test]
    fn conflicts_exclude_total() {
        let result = check("conflict");
        assert_eq!(
            result["conflicts"][0],
            json!({"event_id":"m2","lines":[2,5]})
        );
        assert!(result.get("total").is_none())
    }
    // @spec: behavior/invalid_amounts_or_signatures
    #[test]
    fn invalid_amounts_or_signatures() {
        assert_eq!(
            check("float")["errors"][0],
            json!({"code":"non_integer","line":2})
        );
        assert_eq!(
            check("tampered")["errors"][0],
            json!({"code":"bad_signature","line":1})
        )
    }
    // @spec: behavior/no_keys_no_credit
    #[test]
    fn no_keys_no_credit() {
        let mut ledger = Ledger::default();
        ledger.consume(
            1,
            include_str!("../tests/fixtures/valid.jsonl")
                .lines()
                .next()
                .unwrap(),
            Path::new("tests"),
        );
        ledger.consume(2, "{", Path::new("tests"));
        let result = ledger.result();
        assert_eq!(result["errors"][0]["code"], "unknown_key");
        assert_eq!(result["errors"][1]["code"], "invalid_json");
        assert_eq!(result["ok"], false);
    }
}
