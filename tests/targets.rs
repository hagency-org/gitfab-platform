//! No production key, cluster, display, network peer or container required.
use gitfab_events::sign::Key;
use gitfab_runner::targets;
use serde_json::{Value, json};
use std::{fs, net::TcpListener, path::Path, process::Command};

fn key(name: &str) -> Key {
    Key::generate(name).unwrap()
}
fn profile(a: &Key, b: &Key) -> Value {
    let port = TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    json!({"schema_version":"gitfab.target.v1","node":"isolated-test","lane":"qualification",
        "project":"DEMO-01","os":std::env::consts::OS,"arch":std::env::consts::ARCH,"device":"cpu",
        "runtime":"native","port":port,"wait_seconds":2,"approver":a.public_base64(),
        "runner":b.public_base64()})
}

fn prepare(dir: &Path, sequence: u32, app: &Path) {
    let folder = dir.join(sequence.to_string());
    fs::create_dir(&folder).unwrap();
    fs::copy(app, folder.join(targets::PROGRAM)).unwrap();
    fs::write(
        folder.join("sbom.json"),
        json!({"spdxVersion":"SPDX-2.3","SPDXID":"SPDXRef-DOCUMENT",
        "packages":[{"name":"qualification-probe","versionInfo":"0.1.0"}]})
        .to_string(),
    )
    .unwrap();
    fs::write(folder.join("delivery.json"),json!({"id":"delivery","passed":1,"reviewed":0,
        "state":"verified","items":[{"key":"probe","verdict":"pass","source":"tests/delivery.rs","test":"health"}]}).to_string()).unwrap();
    fs::write(
        folder.join("candidate.json"),
        json!({"schema_version":"gitfab.qualification.v1",
        "project":"DEMO-01","tag":format!("v0.0.{sequence}"),"sha":format!("{sequence:040x}")})
        .to_string(),
    )
    .unwrap();
}

fn seal(dir: &Path, n: u32, previous: u32, rollback: Option<u32>, a: &Key) {
    let intent = targets::authorize(dir, n, previous, rollback, a, 300).unwrap();
    fs::create_dir_all(dir.join(n.to_string())).unwrap();
    fs::write(dir.join(format!("{n}/order.json")), intent.to_string()).unwrap();
}

// @spec: targets/matrix
#[test]
fn unsupported_target_combinations_are_refused() {
    let a = key("approver");
    let b = key("runner");
    let cfg = profile(&a, &b);
    targets::validate(&cfg).unwrap();
    for changes in [
        json!({"device":"apple","os":"windows"}),
        json!({"os":"linux","runtime":"hypervisor"}),
        json!({"os":"macos","arch":"x86_64","device":"apple"}),
        json!({"device":"unknown"}),
        json!({"project":"../demo"}),
        json!({"lane":"release"}),
        json!({"runner":a.public_base64()}),
        json!({"runtime":"kubernetes","os":"linux"}),
        json!({"runtime":"docker","os":"macos"}),
        json!({"runtime":"docker","os":"linux","docker_socket":"tcp://host:4400"}),
        json!({"runtime":"docker","os":"linux","docker_socket":"/run/user/1001/../docker.sock"}),
        json!({"runtime":"native","docker_socket":"/run/user/1001/docker.sock"}),
    ] {
        let mut item = cfg.clone();
        item.as_object_mut()
            .unwrap()
            .extend(changes.as_object().unwrap().clone());
        assert!(targets::validate(&item).is_err(), "{changes}");
    }
}

// @spec: targets/trust
#[test]
fn changing_artifact_or_authorization_never_starts_a_process() {
    let a = key("approver");
    let b = key("runner");
    let mut cfg = profile(&a, &b);
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let config = home.join("target.json");
    fs::write(&config, cfg.to_string()).unwrap();
    let placeholder = home.join("not-an-executable");
    fs::write(&placeholder, b"untrusted").unwrap();
    prepare(home, 1, &placeholder);
    assert!(targets::authorize(home, 1, 0, None, &a, 0).is_err());
    assert!(targets::authorize(home, 1, 0, None, &a, 86_401).is_err());
    assert!(targets::authorize(home, 1, 0, None, &key("approver"), 300).is_err());
    seal(home, 1, 0, None, &a);
    for name in ["sbom.json", "delivery.json", targets::PROGRAM] {
        let path = home.join("1").join(name);
        let saved = fs::read(&path).unwrap();
        fs::write(&path, "bad").unwrap();
        assert!(targets::run(home, &b, false).is_err());
        fs::write(path, saved).unwrap();
    }
    cfg["node"] = json!("changed");
    fs::write(&config, cfg.to_string()).unwrap();
    assert!(targets::run(home, &b, false).is_err());
    cfg["lane"] = json!("release");
    cfg["publisher"] = json!(key("publisher").public_base64());
    fs::write(&config, cfg.to_string()).unwrap();
    assert!(targets::authorize(home, 1, 0, None, &a, 300).is_err());
    assert!(targets::run(home, &b, false).is_err());
}

fn compile_probe(home: &Path) -> std::path::PathBuf {
    let source = home.join("target_probe.rs");
    fs::write(&source, include_bytes!("fixtures/target_probe.rs")).unwrap();
    let app = home.join(targets::PROGRAM);
    assert!(
        Command::new("rustc")
            .arg("--edition=2024")
            .arg(source)
            .arg("-o")
            .arg(&app)
            .status()
            .unwrap()
            .success()
    );
    app
}

// @spec: targets/native
#[test]
fn probe_failure_restores_old_native_process_and_archives_verifiable_result() {
    let a = key("approver");
    let b = key("runner");
    let cfg = profile(&a, &b);
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    fs::write(home.join("target.json"), cfg.to_string()).unwrap();
    let app = compile_probe(home);
    for (n, prev) in [(1, 0), (2, 1), (3, 1)] {
        prepare(home, n, &app);
        seal(home, n, prev, None, &a);
    }
    seal(home, 4, 3, Some(1), &a);
    let result = targets::run(home, &b, false).unwrap();
    assert_eq!(result["active"], 1);
    assert_eq!(result["count"], 4);
    let text = fs::read_to_string(home.join("receipts.jsonl")).unwrap();
    let rows: Vec<Value> = text
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(rows[0]["status"], "healthy");
    assert_eq!(rows[1]["status"], "auto_rollback");
    assert_eq!(rows[1]["diagnosis"], "version_mismatch");
    assert_eq!(rows[2]["active"], 3);
    assert_eq!(rows[3]["status"], "rolled_back");
    assert_eq!(targets::run(home, &b, false).unwrap()["count"], 4);
    let tip = result["tip"].as_str().unwrap();
    targets::verify(&cfg, &text, tip).unwrap();
    assert!(targets::verify(&cfg, &text.replace("auto_rollback", "healthy"), tip).is_err());
    assert!(targets::verify(&cfg, &text, "wrong").is_err());
    let port = u16::try_from(cfg["port"].as_u64().unwrap()).unwrap();
    assert!(TcpListener::bind(("127.0.0.1", port)).is_ok());
}

// @spec: targets/cluster
#[test]
fn patch_is_bound_to_resource_version_original_image_and_gpu() {
    let (mut cfg, old, new, mut deployment) = cluster_fixture();
    let patch = targets::cluster_patch(&cfg, &deployment, &old, &new).unwrap();
    assert_eq!(patch[0]["value"], "17");
    assert_eq!(patch[1]["value"], "demo");
    assert_eq!(patch[2]["value"], old);
    assert_eq!(patch[3]["value"], new);
    assert!(targets::cluster_patch(&cfg, &deployment, &new, &old).is_err());
    assert!(
        targets::cluster_patch(&cfg, &deployment, &old, "registry.example/app:latest").is_err()
    );
    deployment["metadata"]["namespace"] = json!("other");
    assert!(targets::cluster_patch(&cfg, &deployment, &old, &new).is_err());
    cfg["cluster"]["namespace"] = json!("other");
    cfg["device"] = json!("amd");
    assert!(targets::cluster_patch(&cfg, &deployment, &old, &new).is_err());
}

fn cluster_fixture() -> (Value, String, String, Value) {
    let mut cfg = profile(&key("approver"), &key("runner"));
    cfg["device"] = json!("nvidia");
    cfg["runtime"] = json!("kubernetes");
    cfg["os"] = json!("linux");
    cfg["arch"] = json!("x86_64");
    cfg["cluster"] = json!({"context":"team-prod","namespace":"app","deployment":"demo",
        "container":"demo","service":"demo","config_digest":format!("sha256:{}","1".repeat(64))});
    let old = format!("registry.example/app@sha256:{}", "a".repeat(64));
    let new = format!("registry.example/app@sha256:{}", "b".repeat(64));
    let deployment = json!({"kind":"Deployment","apiVersion":"apps/v1",
        "metadata":{"namespace":"app","name":"demo","resourceVersion":"17"},
        "spec":{"template":{"spec":{"nodeSelector":{"kubernetes.io/os":"linux","kubernetes.io/arch":"amd64"},
            "containers":[{"name":"demo","image":old,"resources":{"limits":{"nvidia.com/gpu":"1"}}}]}}}});
    (cfg, old, new, deployment)
}

// @spec: targets/recovery
#[test]
fn interrupted_or_expired_orders_cannot_replace_a_verified_process() {
    use std::{thread, time::Duration};

    let a = key("approver");
    let b = key("runner");
    let cfg = profile(&a, &b);
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let config = home.join("target.json");
    fs::write(&config, cfg.to_string()).unwrap();
    let app = compile_probe(home);
    prepare(home, 1, &app);
    seal(home, 1, 0, None, &a);
    let pending = home.join("pending.json");
    fs::write(&pending, "{}").unwrap();
    assert!(targets::run(home, &b, false).is_err());
    fs::remove_file(pending).unwrap();
    let mut wrong = cfg.clone();
    wrong["arch"] = json!(if std::env::consts::ARCH == "aarch64" {
        "x86_64"
    } else {
        "aarch64"
    });
    fs::write(&config, wrong.to_string()).unwrap();
    assert!(
        targets::run(home, &b, false)
            .unwrap_err()
            .to_string()
            .contains("architecture")
    );
    fs::write(&config, cfg.to_string()).unwrap();

    let order_file = home.join("1/order.json");
    let mut order: Value = serde_json::from_slice(&fs::read(&order_file).unwrap()).unwrap();
    order["issued_ms"] = json!(1);
    order["expires_ms"] = json!(2);
    let expired = a.sign(&order, "keys/approver.pub").unwrap();
    fs::write(order_file, expired.to_string()).unwrap();
    assert!(
        targets::run(home, &b, false)
            .unwrap_err()
            .to_string()
            .contains("expired")
    );
    assert_eq!(
        fs::read(home.join("receipts.jsonl")).unwrap(),
        [] as [u8; 0]
    );
    seal(home, 1, 0, None, &a);
    let initial = targets::run(home, &b, false).unwrap();
    let port = u16::try_from(cfg["port"].as_u64().unwrap()).unwrap();

    // A truncated following order must not kill the resumed, verified service.
    fs::create_dir(home.join("2")).unwrap();
    fs::write(home.join("2/order.json"), "{").unwrap();
    let (observed, rejected, restarted) = thread::scope(|scope| {
        let worker = scope.spawn(|| targets::run(home, &b, true));
        let probe = (0..60).find_map(|_| {
            thread::sleep(Duration::from_millis(50));
            gitfab_runner::http_get(port, "/version", Duration::from_secs(1)).ok()
        });
        thread::sleep(Duration::from_millis(300));
        let observed = probe.is_some_and(|r| r.0 == 200 && r.1.contains("v0.0.1"))
            && gitfab_runner::http_get(port, "/version", Duration::from_secs(1))
                .is_ok_and(|r| r.0 == 200 && r.1.contains("v0.0.1"));
        let rejected = targets::run(home, &b, false)
            .is_err_and(|e| e.to_string().contains("another target process"));
        fs::write(home.join("stop"), "").unwrap();
        (observed, rejected, worker.join().unwrap().unwrap())
    });
    assert!(observed);
    assert!(rejected);
    assert_eq!(restarted, initial);
}

// @spec: targets/release
#[test]
fn target_approval_considers_the_exact_artifact_and_an_independent_publisher() {
    use gitfab_events::canonical::sha256;
    let a = key("approver");
    let b = key("runner");
    let publisher = key("publisher");
    let mut cfg = profile(&a, &b);
    cfg["lane"] = json!("release");
    cfg["publisher"] = json!(publisher.public_base64());
    cfg["project"] = json!("DEVICE");
    assert!(targets::validate(&cfg).is_err());
    cfg["project"] = json!("DEMO-01");
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    fs::write(home.join("target.json"), cfg.to_string()).unwrap();
    let app = home.join("never-execute");
    fs::write(&app, "test-artifact").unwrap();
    prepare(home, 1, &app);
    let job = home.join("1");
    let proof = json!({"schema_version":"gitfab.target-release.v1","project":"DEMO-01",
        "task":"gf-0123456789abcdef0123","tag":"v1.0.0","sha":"e".repeat(40),
        "archive":sha256(b"archive"),"release":sha256(b"release"),"spec":sha256(b"spec"),
        "source_sbom":sha256(b"sbom"),"report":sha256(b"report")});
    let save = |who: &Key| {
        fs::write(
            job.join("candidate.json"),
            who.sign(&proof, "keys/publisher.pub").unwrap().to_string(),
        )
        .unwrap();
    };
    save(&publisher);
    let issue = || targets::authorize(home, 1, 0, None, &a, 60);
    assert!(issue().is_err());
    let path = job.join("delivery.json");
    let mut report: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for k in ["sha", "tag", "project"] {
        report[k] = proof[k].clone();
    }
    for k in ["os", "arch", "device"] {
        report[k] = cfg[k].clone();
    }
    report["artifact"] = json!(sha256(b"test-artifact"));
    report["sbom"] = json!(sha256(&fs::read(job.join("sbom.json")).unwrap()));
    fs::write(&path, report.to_string()).unwrap();
    assert!(issue().is_ok());
    save(&key("publisher"));
    assert!(issue().is_err());
    save(&publisher);
    for field in [
        "sha", "tag", "project", "os", "arch", "device", "sbom", "artifact",
    ] {
        let mut bad = report.clone();
        bad[field] = json!("other");
        fs::write(&path, bad.to_string()).unwrap();
        assert!(issue().is_err(), "{field}");
    }
}
