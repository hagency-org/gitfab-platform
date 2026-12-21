//! demo01: health and version service (PRD-DEMO-01 v1). Standard library only.
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub port: u16,
    pub release: String,
    pub git_sha: String,
}

/// Reads the configuration. The error is `<VARIABLE> <reason>` and never carries a value.
pub fn load(get: impl Fn(&str) -> Option<String>) -> Result<Config, String> {
    let release = get("DEMO_RELEASE_VERSION").ok_or("DEMO_RELEASE_VERSION missing")?;
    if !is_release(&release) {
        return Err("DEMO_RELEASE_VERSION must be v<major>.<minor>.<patch>".into());
    }
    let git_sha = get("DEMO_GIT_SHA").ok_or("DEMO_GIT_SHA missing")?;
    if git_sha.len() != 40
        || !git_sha
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("DEMO_GIT_SHA must be 40 lowercase hex characters".into());
    }
    if let Some(token) = get("DEMO_ADMIN_TOKEN") {
        if token.chars().count() < 16 {
            return Err("DEMO_ADMIN_TOKEN must be at least 16 characters".into());
        }
    }
    let port = match get("PORT") {
        None => 8080,
        Some(p) => p
            .parse::<u16>()
            .map_err(|_| "PORT must be a port number".to_string())?,
    };
    Ok(Config {
        port,
        release,
        git_sha,
    })
}

fn is_release(v: &str) -> bool {
    let Some(rest) = v.strip_prefix('v') else {
        return false;
    };
    let parts: Vec<&str> = rest.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

/// Status and JSON body for one request.
pub fn route(method: &str, path: &str, cfg: &Config) -> (u16, String) {
    let path = path.split('?').next().unwrap_or("");
    let body = match path {
        "/health" => r#"{"status":"ok","service":"demo01","checks":{"config":"ok"}}"#.to_string(),
        "/version" => format!(
            r#"{{"version":"{}","git_sha":"{}"}}"#,
            cfg.release, cfg.git_sha
        ),
        _ => return (404, r#"{"error":"not_found"}"#.into()),
    };
    if method != "GET" {
        return (405, r#"{"error":"method_not_allowed"}"#.into());
    }
    (200, body)
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
        _ => "Error",
    }
}

fn handle(mut stream: TcpStream, cfg: &Config) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") && buf.len() < 8192 {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    }
    let head = String::from_utf8_lossy(&buf);
    let mut parts = head.lines().next().unwrap_or("").split_whitespace();
    let (status, body) = match (parts.next(), parts.next()) {
        (Some(m), Some(p)) => route(m, p, cfg),
        _ => (400, r#"{"error":"bad_request"}"#.into()),
    };
    let response = format!(
        "HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        reason(status),
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
}

fn main() {
    let cfg = match load(|k| std::env::var(k).ok()) {
        Ok(cfg) => cfg,
        Err(e) => {
            eprintln!("config error: {e}");
            std::process::exit(2);
        }
    };
    let listener = TcpListener::bind(("0.0.0.0", cfg.port)).unwrap_or_else(|e| {
        eprintln!("listen error: port {}: {e}", cfg.port);
        std::process::exit(1);
    });
    for stream in listener.incoming().flatten() {
        let cfg = cfg.clone();
        std::thread::spawn(move || handle(stream, &cfg));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    const SHA: &str = "4fa2fdcaf52caefee590db3471706a7d3a8fad91";

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let m: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |k| m.get(k).cloned()
    }

    fn cfg() -> Config {
        load(env(&[
            ("DEMO_RELEASE_VERSION", "v1.2.3"),
            ("DEMO_GIT_SHA", SHA),
        ]))
        .unwrap()
    }

    // @spec: behavior/valid_config_defaults_the_port
    #[test]
    fn valid_config_defaults_the_port() {
        assert_eq!(cfg().port, 8080);
        let c = load(env(&[
            ("DEMO_RELEASE_VERSION", "v0.1.0"),
            ("DEMO_GIT_SHA", SHA),
            ("PORT", "9000"),
        ]))
        .unwrap();
        assert_eq!(c.port, 9000);
    }

    // @spec: behavior/missing_values_are_named
    #[test]
    fn missing_values_are_named() {
        let e = load(env(&[("DEMO_GIT_SHA", SHA)])).unwrap_err();
        assert!(e.starts_with("DEMO_RELEASE_VERSION "));
        let e = load(env(&[("DEMO_RELEASE_VERSION", "v1.2.3")])).unwrap_err();
        assert!(e.starts_with("DEMO_GIT_SHA "));
    }

    // @spec: behavior/malformed_values_are_refused_without_echo
    #[test]
    fn malformed_values_are_refused_without_echo() {
        for (k, v) in [
            ("DEMO_RELEASE_VERSION", "1.2.3"),
            ("DEMO_RELEASE_VERSION", "v1.2"),
            ("DEMO_GIT_SHA", "not-a-sha-value-x9"),
        ] {
            let mut pairs = vec![("DEMO_RELEASE_VERSION", "v1.2.3"), ("DEMO_GIT_SHA", SHA)];
            pairs.retain(|(n, _)| *n != k);
            pairs.push((k, v));
            let e = load(env(&pairs)).unwrap_err();
            assert!(e.starts_with(k), "{e}");
            assert!(!e.contains(v), "{e}");
        }
        let upper = SHA.to_uppercase();
        assert!(
            load(env(&[
                ("DEMO_RELEASE_VERSION", "v1.2.3"),
                ("DEMO_GIT_SHA", &upper)
            ]))
            .is_err()
        );
    }

    // @spec: behavior/short_admin_token_is_refused_without_echo
    #[test]
    fn short_admin_token_is_refused_without_echo() {
        let e = load(env(&[
            ("DEMO_RELEASE_VERSION", "v1.2.3"),
            ("DEMO_GIT_SHA", SHA),
            ("DEMO_ADMIN_TOKEN", "tok-7Q2x"),
        ]))
        .unwrap_err();
        assert!(e.starts_with("DEMO_ADMIN_TOKEN "));
        assert!(!e.contains("tok-7Q2x"));
        let minimum_token = "x".repeat(16);
        assert!(
            load(env(&[
                ("DEMO_RELEASE_VERSION", "v1.2.3"),
                ("DEMO_GIT_SHA", SHA),
                ("DEMO_ADMIN_TOKEN", minimum_token.as_str())
            ]))
            .is_ok()
        );
    }

    // @spec: behavior/health_and_version
    #[test]
    fn health_and_version() {
        assert_eq!(
            route("GET", "/health", &cfg()),
            (
                200,
                r#"{"status":"ok","service":"demo01","checks":{"config":"ok"}}"#.into()
            )
        );
        assert_eq!(
            route("GET", "/version?x=1", &cfg()),
            (200, format!(r#"{{"version":"v1.2.3","git_sha":"{SHA}"}}"#))
        );
    }

    // @spec: behavior/unknown_path_and_wrong_method
    #[test]
    fn unknown_path_and_wrong_method() {
        assert_eq!(route("GET", "/does-not-exist", &cfg()).0, 404);
        assert_eq!(
            route("POST", "/health", &cfg()),
            (405, r#"{"error":"method_not_allowed"}"#.into())
        );
        assert_eq!(route("DELETE", "/version", &cfg()).0, 405);
    }

    // @spec: behavior/serves_over_tcp
    #[test]
    fn serves_over_tcp() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let c = cfg();
        std::thread::spawn(move || {
            let (s, _) = listener.accept().unwrap();
            handle(s, &c);
        });
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(b"GET /version HTTP/1.1\r\nHost: x\r\n\r\n")
            .unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        assert!(out.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(out.contains("Content-Type: application/json"));
        assert!(out.ends_with(&format!(r#"{{"version":"v1.2.3","git_sha":"{SHA}"}}"#)));
    }
}
