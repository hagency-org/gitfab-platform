//! Deterministic release notes from a local export.
mod runtime;
use chrono::NaiveDate;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    fmt::Write,
    fs,
    process::ExitCode,
};

const HEADERS: [&str; 4] = ["Features", "Fixes", "Documentation", "Other"];

fn group(labels: &[&str], title: &str) -> usize {
    for (i, choices) in [
        ["feature", "enhancement"],
        ["fix", "bug"],
        ["documentation", "docs"],
    ]
    .iter()
    .enumerate()
    {
        if labels.iter().any(|x| choices.contains(x)) {
            return i;
        }
    }
    let title = title.to_ascii_lowercase();
    let prefix = title.split_once(':').map(|(p, _)| p).unwrap_or("");
    if prefix == "feat"
        || (prefix.starts_with("feat(") && prefix.ends_with(')') && prefix.len() > 6)
    {
        0
    } else if prefix == "fix" {
        1
    } else if prefix == "docs" {
        2
    } else {
        3
    }
}

fn render(input: &[u8], version: &str, date: &str) -> Result<String, String> {
    if version.trim().is_empty() || version.contains(['\n', '\r']) {
        return Err("invalid version".into());
    }
    if date.len() != 10 || NaiveDate::parse_from_str(date, "%Y-%m-%d").is_err() {
        return Err("invalid date".into());
    }
    let rows: Vec<Value> =
        serde_json::from_slice(input).map_err(|e| format!("invalid JSON: {e}"))?;
    let mut authors = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut groups: [BTreeMap<&str, String>; 4] = Default::default();
    for (index, row) in rows.iter().enumerate() {
        let error = |field: &str| format!("record {}: missing or invalid {field}", index + 1);
        let get = |k: &str| {
            row.get(k)
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty() && !s.contains(['\n', '\r']))
                .ok_or_else(|| error(k))
        };
        let id = get("id")?;
        if !seen.insert(id) {
            continue;
        }
        if !matches!(get("kind")?, "commit" | "pr") {
            return Err(error("kind"));
        }
        let (title, reference, author) = (get("title")?, get("ref")?, get("author")?);
        let labels = match row.get("labels") {
            None => Vec::new(),
            Some(Value::Array(items)) => items
                .iter()
                .map(|v| v.as_str().ok_or_else(|| error("labels")))
                .collect::<Result<Vec<_>, _>>()?,
            _ => return Err(error("labels")),
        };
        authors.insert(author);
        groups[group(&labels, title)].insert(id, format!("- {title} ({reference}) @{author}"));
    }
    let mut text = format!("# Release {version} ({date})\n");
    for (header, items) in HEADERS.into_iter().zip(groups) {
        if items.is_empty() {
            continue;
        }
        writeln!(&mut text, "\n## {header}").unwrap();
        for item in items.values() {
            writeln!(&mut text, "{item}").unwrap()
        }
    }
    if !authors.is_empty() {
        let names = authors
            .iter()
            .map(|author| format!("@{author}"))
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(&mut text, "\n## Contributors\n{names}").unwrap();
    }
    Ok(text)
}

fn digest(text: &str) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(text.as_bytes())))
}

fn cli(args: &[String]) -> Result<String, String> {
    const USAGE: &str = "usage: relnotes --version VERSION --date YYYY-MM-DD [--digest] INPUT.json";
    let mut args = args.iter();
    let (mut version, mut date, mut path, mut hash) = (None, None, None, false);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--version" if version.is_none() => version = args.next(),
            "--date" if date.is_none() => date = args.next(),
            "--digest" if !hash => hash = true,
            name if !name.starts_with('-') && path.is_none() => path = Some(name),
            _ => return Err(USAGE.into()),
        }
    }
    let data = fs::read(path.ok_or(USAGE)?).map_err(|e| e.to_string())?;
    let text = render(&data, version.ok_or(USAGE)?, date.ok_or(USAGE)?)?;
    Ok(if hash { digest(&text) + "\n" } else { text })
}
fn main() -> ExitCode {
    let args = env::args().skip(1).collect::<Vec<_>>();
    if args == ["serve"] {
        return runtime::serve(65536, |_, _, _| runtime::missing());
    }
    match cli(&args) {
        Ok(text) => {
            print!("{text}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("relnotes: {err}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // @spec: behavior/labels_before_prefix
    #[test]
    fn labels_before_prefix() {
        assert_eq!(group(&["fix", "enhancement"], "docs: x"), 0);
        assert_eq!(group(&["docs"], "fix: y"), 2);
        assert_eq!(group(&[], "FEAT(search): z"), 0);
        assert_eq!(group(&[], "featuring"), 3);
    }
    // @spec: behavior/stable_order_and_first_wins
    #[test]
    fn stable_order_and_first_wins() {
        let data = br##"[
          {"id":"b","kind":"pr","ref":"#2","author":"z","title":"fix: y"},
          {"id":"a","kind":"pr","ref":"#1","author":"a","title":"fix: x"},
          {"id":"b","kind":"pr","ref":"#2","author":"d","title":"docs: z"}
        ]"##;
        let notes = render(data, "v1", "2026-04-01").unwrap();
        assert_eq!(
            notes,
            "# Release v1 (2026-04-01)\n\n## Fixes\n- fix: x (#1) @a\n- fix: y (#2) @z\n\n## Contributors\n@a, @z\n"
        );
        assert_eq!(render(data, "v1", "2026-04-01").unwrap(), notes)
    }
    // @spec: behavior/empty_and_digest
    #[test]
    fn empty_and_digest() {
        assert_eq!(
            render(b"[]", "v1", "2026-01-01").unwrap(),
            "# Release v1 (2026-01-01)\n"
        );
        assert_eq!(
            digest("abc"),
            "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
    // @spec: behavior/errors_locate_bad_record
    #[test]
    fn errors_locate_bad_record() {
        assert!(
            render(b"[{}]", "v1", "2026-04-01")
                .unwrap_err()
                .contains("record 1")
        );
        assert!(render(b"[]", "v1", "2026-02-31").is_err());
    }
}
