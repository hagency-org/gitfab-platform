//! Compare the current loopback service to the selected delivery. A receipt is historical.
use crate::{
    Mode,
    domain::{Deployment, Run, Stage},
    is_digest, is_sha,
    store::Store,
    worker,
};
use anyhow::{Context, Result, ensure};
use reqwest::{blocking::Client, redirect::Policy};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{fs::OpenOptions, io::Read, process::Command, time::Duration};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Example {
    run: String,
    revision: u32,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    sample: Option<String>,
    #[serde(default)]
    task: Option<TaskAction>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct TaskAction {
    op: String,
    session: Option<String>,
    id: Option<u64>,
}

impl TaskAction {
    fn validate(&self, text: Option<&str>) -> Result<()> {
        let session = self.session.as_deref().is_some_and(|s| {
            s.len() == 32
                && s.bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        });
        let item = self
            .id
            .is_some_and(|n| (1..=9_007_199_254_740_991).contains(&n));
        let valid = match self.op.as_str() {
            "start" => self.session.is_none() && self.id.is_none(),
            "list" | "add" | "close" => session && self.id.is_none(),
            "get" | "complete" | "delete" => session && item,
            _ => false,
        };
        ensure!(
            valid && text.is_some() == (self.op == "add"),
            "invalid list operation"
        );
        Ok(())
    }
}

impl Example {
    fn validate(&self, project: &str) -> Result<()> {
        validate_text(project, self.text.as_deref())?;
        if let Some(action) = &self.task {
            ensure!(
                project == "DEMO-02" && self.sample.is_none(),
                "wrong project for list"
            );
            action.validate(self.text.as_deref())?;
        }
        if let Some(sample) = self.sample.as_deref() {
            ensure!(
                self.text.is_none()
                    && matches!(
                        (project, sample),
                        ("DEMO-03" | "DEMO-04", "inputs")
                            | (
                                "DEMO-05",
                                "valid" | "duplicate" | "conflict" | "tampered" | "float"
                            )
                    ),
                "unknown frozen sample"
            );
        }
        Ok(())
    }
}

fn delivery<'a>(store: &Store, run: &'a Run) -> Result<&'a Deployment> {
    ensure!(
        matches!(run.stage, Stage::Complete | Stage::RolledBack)
            && run.mode == store.config.mode
            && &run.project == store.config.project(&run.project.id)?,
        "requires a finished task in the configured project"
    );
    let receipt = if run.stage == Stage::RolledBack {
        run.rollback.as_ref()
    } else {
        run.deployment.as_ref()
    }
    .context("missing deployment")?;
    ensure!(
        receipt.healthy && is_digest(&receipt.image) && is_sha(&receipt.sha),
        "invalid receipt"
    );
    Ok(receipt)
}

fn get(client: &Client, port: u16, path: &str) -> Result<Value> {
    let response = client
        .get(format!("http://127.0.0.1:{port}/{path}"))
        .send()?;
    ensure!(response.status().as_u16() == 200, "service not ready");
    let mut bytes = Vec::new();
    response.take(4097).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 4096, "service response too large");
    Ok(serde_json::from_slice(&bytes)?)
}

fn probe(port: u16, receipt: &Deployment) -> Result<Value> {
    // Do not proxy or follow redirects, even if a project has been replaced on this port.
    let client = Client::builder()
        .no_proxy()
        .redirect(Policy::none())
        .timeout(Duration::from_secs(2))
        .build()?;
    let health = get(&client, port, "health")?;
    ensure!(health["status"] == "ok", "health check failed");
    let version = get(&client, port, "version")?;
    let tag = version["version"].as_str().context("version")?;
    let sha = version["git_sha"].as_str().context("commit")?;
    ensure!(
        is_sha(sha)
            && !tag.is_empty()
            && tag.len() <= 96
            && tag
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".+-_".contains(&b)),
        "invalid version"
    );
    Ok(json!({"healthy": true, "tag":tag,"sha":sha,
        "matches":tag==receipt.tag && sha==receipt.sha}))
}

pub(crate) fn inspect(store: &Store, id: &str) -> Result<Value> {
    let run = store.run(id)?;
    let receipt = delivery(store, &run)?;
    store.verify(id)?;
    let active = probe(run.project.port, receipt).ok();
    Ok(
        json!({"run":id,"revision":run.version,"checked":crate::now_ms(),
        "project":run.project.id, "port":run.project.port,
        "expected":{"tag":receipt.tag,"sha":receipt.sha},"active":active}),
    )
}

fn validate_text(project: &str, input: Option<&str>) -> Result<()> {
    if let Some(text) = input {
        let valid = match project {
            "DEMO-02" => !text.trim().is_empty() && text.chars().count() <= 200,
            "DEMO-03" => text.len() <= 8192,
            _ => false,
        };
        ensure!(valid, "unsupported example input");
    }
    Ok(())
}

pub(crate) fn exercise(store: &Store, request: &Example) -> Result<Value> {
    ensure!(
        store.config.mode == Mode::Rehearsal,
        "samples only run in rehearsal"
    );
    let run = store.run(&request.run)?;
    ensure!(request.revision == run.version, "stale task");
    let receipt = delivery(store, &run)?;
    request.validate(&run.project.id)?;
    let closing = request.task.as_ref().is_some_and(|t| t.op == "close");
    let lock = OpenOptions::new()
        .create(true)
        .append(true)
        .open(store.home.join("samples.lock"))?;
    // A tab leaving DEMO-02 closes its container with a keepalive request.
    // Give that cleanup time to finish before the next page runs its sample.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        match fs2::FileExt::try_lock_exclusive(&lock) {
            Ok(()) => break,
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => return Err(e).context("another example is running"),
        }
    }
    store.verify(&run.id)?;
    ensure!(
        closing || probe(run.project.port, receipt)?["matches"] == true,
        "different deployed version"
    );
    let root = worker::root()?;
    let mut cmd = Command::new("python3");
    cmd.args(["-I", "-B"])
        .arg(root.join("scripts/service_examples.py"))
        .current_dir(&root)
        .env_clear();
    for key in [
        "PATH",
        "HOME",
        "USER",
        "TMPDIR",
        "XDG_RUNTIME_DIR",
        "DOCKER_HOST",
        "DOCKER_CONTEXT",
        "DOCKER_CONFIG",
    ] {
        if let Some(v) = std::env::var_os(key) {
            cmd.env(key, v);
        }
    }
    // Service ports, release metadata, the image and paths never come from the browser.
    let data = json!({"project":run.project.id,"port":run.project.port,"tests":run.project.tests_digest,
        "run":run.id,"revision":run.version,"task":request.task,"sample":request.sample,
        "image":receipt.image,"sha":receipt.sha,"tag":receipt.tag,"text":request.text});
    let (status, bytes) = worker::run_bounded(
        &mut cmd,
        &serde_json::to_vec(&data)?,
        Duration::from_secs(90),
    )?;
    ensure!(status.success(), "sample failed");
    let result: Value = serde_json::from_slice(&bytes)?;
    ensure!(
        result.is_object()
            && store.run(&run.id)?.version == request.revision
            && (closing || probe(run.project.port, receipt)?["matches"] == true),
        "service changed during test"
    );
    Ok(json!({"run":run.id, "revision":run.version,"checked":crate::now_ms(),"result":result}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        thread,
    };

    fn serve(responses: Vec<(&'static str, String)>) -> u16 {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            for (path, body) in responses {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut line = String::new();
                let mut input = BufReader::new(&stream);
                input.read_line(&mut line).unwrap();
                assert_eq!(line, format!("GET /{path} HTTP/1.1\r\n"));
                for line in input.lines() {
                    if line.unwrap().is_empty() {
                        break;
                    }
                }
                let status = if body == "redirect" {
                    "302 Found\r\nLocation: /other"
                } else {
                    "200 OK"
                };
                write!(stream,"HTTP/1.1 {status}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
            }
        });
        port
    }

    fn receipt() -> Deployment {
        Deployment {
            tag: "v1.0".into(),
            sha: "a".repeat(40),
            healthy: true,
            previous: None,
            image: format!("sha256:{}", "2".repeat(64)),
            image_ref: String::new(),
            sbom_digest: String::new(),
            receipt_id: String::new(),
        }
    }

    #[test]
    fn checks_both_tag_and_commit_on_the_running_service() {
        let sent = receipt();
        for (tag, sha, matched) in [
            ("v1.0", sent.sha.clone(), true),
            ("v1.1", sent.sha.clone(), false),
            ("v1.0", "b".repeat(40), false),
        ] {
            let port = serve(vec![
                ("health", json!({"status":"ok"}).to_string()),
                ("version", json!({"version":tag,"git_sha":sha}).to_string()),
            ]);
            let seen = probe(port, &sent).unwrap();
            assert_eq!(seen["matches"], matched);
            assert_eq!(seen["sha"], sha);
        }
    }

    #[test]
    fn invalid_health_missing_service_and_bad_build_identity_are_not_ready() {
        let sent = receipt();
        let port = TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        assert!(probe(port, &sent).is_err());
        for body in [
            "redirect".to_owned(),
            json!({"status":"down"}).to_string(),
            "x".repeat(4100),
        ] {
            assert!(probe(serve(vec![("health", body)]), &sent).is_err());
        }
        let port = serve(vec![
            ("health", json!({"status":"ok"}).to_string()),
            (
                "version",
                json!({"version":"v1","git_sha":"short"}).to_string(),
            ),
        ]);
        assert!(probe(port, &sent).is_err());
    }

    #[test]
    fn restrict_examples_to_their_own_projects_and_parameters() {
        let id = "a".repeat(32);
        let example = |project: &str, mut args: Value| {
            args["run"] = json!("test");
            args["revision"] = json!(1);
            serde_json::from_value::<Example>(args).is_ok_and(|v| v.validate(project).is_ok())
        };
        assert!(example("DEMO-02", json!({"task":{"op":"start"}})));
        let add = json!({"task":{"op":"add","session":id},"text":"新建"});
        assert!(example("DEMO-02", add.clone()));
        assert!(!example("DEMO-03", add));
        for invalid in [
            json!({"op":"start","session":id}),
            json!({"op":"start","port":8080}),
            json!({"op":"delete","session":id,"id":0}),
            json!({"op":"complete","session":id,"id":9_007_199_254_740_992_u64}),
            json!({"op":"add","session":id}),
            json!({"op":"close","session":"../wrong"}),
            json!({"op":"list","session":id,"id":1}),
            json!({"op":"other","session":id}),
        ] {
            assert!(!example("DEMO-02", json!({"task":invalid})));
        }
        assert!(example("DEMO-04", json!({"sample":"inputs"})));
        assert!(!example(
            "DEMO-03",
            json!({"sample":"inputs","text":"edited"})
        ));
        assert!(!example("DEMO-01", json!({"sample":"inputs"})));
        assert!(example("DEMO-05", json!({"sample":"conflict"})));
        assert!(!example("DEMO-05", json!({"sample":"conflict.jsonl"})));
    }

    #[test]
    fn only_text_examples_accept_user_input() {
        assert!(validate_text("DEMO-01", Some("x")).is_err());
        assert!(validate_text("DEMO-02", Some("   ")).is_err());
        assert!(validate_text("DEMO-02", Some(&"清".repeat(200))).is_ok());
        assert!(validate_text("DEMO-02", Some(&"清".repeat(201))).is_err());
        assert!(validate_text("DEMO-03", Some("")).is_ok());
        assert!(validate_text("DEMO-03", Some(&"清".repeat(2800))).is_err());
        assert!(validate_text("DEMO-04", Some("--file")).is_err());
        assert!(validate_text("DEMO-05", Some("filename")).is_err());
        assert!(validate_text("DEMO-05", None).is_ok());
    }
}
