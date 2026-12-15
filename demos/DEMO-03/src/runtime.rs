//! Common Linux HTTP contract for the four standalone sample projects.
use serde_json::{Value, json};
use std::{env, io::Read, process::ExitCode};
use tiny_http::{Header, Response, Server};

pub type Reply = (u16, Value);

pub fn missing() -> Reply {
    (404, json!({"error":"not_found"}))
}

pub fn serve(limit: usize, mut handle: impl FnMut(&str, &str, &[u8]) -> Reply) -> ExitCode {
    let Ok(port) = env::var("PORT")
        .unwrap_or_else(|_| "8080".into())
        .parse::<u16>()
    else {
        eprintln!("Invalid PORT");
        return ExitCode::from(2);
    };
    let Ok(server) = Server::http(("0.0.0.0", port)) else {
        eprintln!("Could not bind listener");
        return ExitCode::from(2);
    };
    let version = json!({
        "version":env::var("DEMO_RELEASE_VERSION").unwrap_or_else(|_|"dev".into()),
        "git_sha":env::var("DEMO_GIT_SHA").unwrap_or_else(|_|"unknown".into())
    });
    let content_type =
        Header::from_bytes("Content-Type", "application/json; charset=utf-8").unwrap();
    for mut req in server.incoming_requests() {
        let mut body = Vec::new();
        let (status, output) = if req.body_length().is_some_and(|n| n > limit) {
            (413, json!({"error":"payload_too_large"}))
        } else if req
            .as_reader()
            .take(limit as u64 + 1)
            .read_to_end(&mut body)
            .is_err()
        {
            (400, json!({"error":"invalid_body"}))
        } else if body.len() > limit {
            (413, json!({"error":"payload_too_large"}))
        } else {
            let path = req.url().split('?').next().unwrap_or_default();
            match (req.method().as_str(), path) {
                ("GET", "/health") => (200, json!({"status":"ok"})),
                ("GET", "/version") => (200, version.clone()),
                (method, path) => handle(method, path, &body),
            }
        };
        let bytes = if status == 204 {
            Vec::new()
        } else {
            output.to_string().into_bytes()
        };
        let _ = req.respond(
            Response::from_data(bytes)
                .with_status_code(status)
                .with_header(content_type.clone()),
        );
    }
    ExitCode::SUCCESS
}
