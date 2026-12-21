//! Deterministic Markdown checks. No URL is ever fetched.
mod runtime;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    env,
    fs::File,
    io::{self, Read},
    process::ExitCode,
};

const LIMIT: usize = 1024 * 1024;

fn empty_links(text: &str) -> usize {
    // Match equal-length runs of backticks, with unmatched delimiters treated as literal text.
    let bytes = text.as_bytes();
    let mut ticks = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'`' {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && bytes[i] == b'`' {
            i += 1
        }
        ticks.push((start, i - start));
    }
    let mut nexts = vec![None; ticks.len()];
    let mut last = std::collections::BTreeMap::new();
    for (i, &(_, width)) in ticks.iter().enumerate().rev() {
        nexts[i] = last.insert(width, i)
    }
    let mut spans = Vec::new();
    let mut t = 0;
    while t < ticks.len() {
        if let Some(close) = nexts[t] {
            spans.push((ticks[t].0, ticks[close].0 + ticks[close].1));
            t = close + 1;
        } else {
            t += 1
        }
    }
    let mut spans = spans.into_iter().peekable();
    let (mut hits, mut depth) = (0, 0usize);
    i = 0;
    while i < bytes.len() {
        if let Some(&(start, end)) = spans.peek() {
            if i == start {
                i = end;
                spans.next();
                continue;
            }
            if i > start {
                spans.next();
                continue;
            }
        }
        match bytes[i] {
            b'\\' => {
                i += 2;
                continue;
            }
            b'[' => depth += 1,
            b']' if depth > 0 => {
                depth -= 1;
                if bytes.get(i + 1) == Some(&b'(') {
                    let mut j = i + 2;
                    while bytes.get(j).is_some_and(u8::is_ascii_whitespace) {
                        j += 1
                    }
                    if bytes.get(j) == Some(&b')') {
                        hits += 1;
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
    hits
}

fn inspect(doc: &str) -> (u8, Value) {
    let mut seen = BTreeSet::new();
    let mut h1 = false;
    let mut fence: Option<(&str, usize)> = None;
    let mut findings = Vec::new();
    for (index, text) in doc.lines().enumerate() {
        let line = index + 1;
        if let Some((marker, _)) = fence {
            if text
                .strip_prefix(marker)
                .is_some_and(|suffix| suffix.trim().is_empty())
            {
                fence = None;
            }
            continue;
        }
        let mark = text.as_bytes().first().copied();
        if matches!(mark, Some(b'`' | b'~')) {
            let n = text.bytes().take_while(|&c| Some(c) == mark).count();
            if n >= 3 {
                fence = Some((&text[..n], line));
                continue;
            }
        }
        let level = text.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&level) && text.as_bytes().get(level) == Some(&b' ') {
            h1 |= level == 1;
            if !seen.insert((level, text[level + 1..].trim())) {
                findings.push((line, "MD003", "warning", "同级标题重复"));
            }
        }
        for _ in 0..empty_links(text) {
            findings.push((line, "MD002", "error", "链接目标为空"));
        }
    }
    if !h1 {
        findings.push((1, "MD001", "error", "缺少一级标题"))
    }
    if let Some((_, line)) = fence {
        findings.push((line, "MD004", "error", "代码围栏未关闭"))
    }
    findings.sort_unstable();
    let errors = findings.iter().filter(|item| item.2 == "error").count();
    let warnings = findings.len() - errors;
    let data = findings
        .iter()
        .map(|(line, id, severity, msg)| {
            json!({
                "line":line,"rule_id":id,"severity":severity,"message":msg
            })
        })
        .collect::<Vec<_>>();
    (
        u8::from(errors > 0),
        json!({"findings":data,"summary":{"error":errors,"warning":warnings}}),
    )
}

fn read_input(reader: impl Read) -> io::Result<String> {
    let mut doc = String::new();
    reader.take(LIMIT as u64 + 1).read_to_string(&mut doc)?;
    if doc.len() > LIMIT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "input exceeds 1 MiB",
        ));
    }
    Ok(doc)
}
fn main() -> ExitCode {
    let args = env::args_os().skip(1).collect::<Vec<_>>();
    let input = match args.as_slice() {
        [cmd] if cmd == "serve" => {
            return runtime::serve(LIMIT, |method, path, body| {
                if (method, path) != ("POST", "/check") {
                    return runtime::missing();
                }
                std::str::from_utf8(body).map_or((400, json!({"error":"invalid_utf8"})), |text| {
                    (200, inspect(text).1)
                })
            });
        }
        [] => read_input(io::stdin().lock()),
        [file] => File::open(file).and_then(read_input),
        _ => {
            eprintln!("usage: mdcheck [FILE | serve]");
            return ExitCode::from(2);
        }
    };
    match input {
        Ok(doc) => {
            let (code, data) = inspect(&doc);
            println!("{data}");
            ExitCode::from(code)
        }
        Err(e) => {
            eprintln!("mdcheck: {e}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // @spec: behavior/empty_and_mixed
    #[test]
    fn empty_and_mixed() {
        assert_eq!(inspect("").1["summary"]["error"], 1);
        let (status, data) = inspect("[x]()\n## A\n## A  \n~~~\n# hidden\n```");
        assert_eq!(status, 1);
        assert_eq!(data["summary"], json!({"error":3,"warning":1}));
        assert_eq!(data["findings"][0]["rule_id"], "MD001");
        assert_eq!(data["findings"][3]["line"], 4);
    }
    // @spec: behavior/ignores_code
    #[test]
    fn ignores_code() {
        let doc = "# 标题\n``a ` [x]()``\n```rs\n# 标题\n[y]( )\n```";
        assert_eq!(inspect(doc).1["findings"], json!([]));
        assert_eq!(empty_links("`x` [x]() `[y]()` [z](  )"), 2);
    }
    // @spec: behavior/warnings_do_not_fail
    #[test]
    fn warnings_do_not_fail() {
        let (status, result) = inspect("# A\n## A\n## A ");
        assert_eq!(status, 0);
        assert_eq!(result["summary"]["warning"], 1);
    }
    // @spec: behavior/bounded
    #[test]
    fn bounded() {
        assert!(read_input(&vec![b'x'; LIMIT][..]).is_ok());
        assert!(read_input(&vec![b'x'; LIMIT + 1][..]).is_err())
    }
}
