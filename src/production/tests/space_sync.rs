//! Exercise Space polling, signed SQLite state and HTTP board synchronization
//! together. No model, repository credentials, or non-loopback address is used.
use super::*;
use crate::{bridge::Bridge, store::Store};
use gitfab_events::sign::Key;
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::fs::PermissionsExt,
    process::{Child, ChildStdout, Stdio},
    sync::Arc,
};

struct Peer {
    child: Child,
    reader: BufReader<ChildStdout>,
    base: String,
    room: String,
    home: tempfile::TempDir,
}

impl Drop for Peer {
    fn drop(&mut self) {
        self.child.stdin.take();
        let _ = self.child.wait();
    }
}

fn receive(reader: &mut impl BufRead) -> Value {
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    serde_json::from_str(&line).expect("fixture closed or returned invalid data")
}

impl Peer {
    fn start(multiline: bool) -> Self {
        let home = tempfile::tempdir().unwrap();
        let mut child = Command::new("python3")
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", home.path())
            .env("PYTHONUTF8", "1")
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args(["-B", "tests/space_board_peer.py"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut reader = BufReader::new(child.stdout.take().unwrap());
        let hello = receive(&mut reader);
        let text = |k: &str| hello[k].as_str().unwrap().to_owned();
        let base = text("base");
        let port: u16 = base
            .strip_prefix("http://127.0.0.1:")
            .unwrap()
            .parse()
            .unwrap();
        assert!(port > 0);
        let path = home.path();
        let secret = |name: &str, value: &str| {
            let file = path.join(name);
            fs::write(&file, value).unwrap();
            fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
            file
        };
        fs::create_dir(path.join("keys")).unwrap();
        for name in ["workshop", "runner"] {
            let key = Key::generate(name).unwrap();
            secret(&format!("keys/{name}.key"), &key.seed_base64());
            fs::write(path.join(format!("keys/{name}.pub")), key.public_base64()).unwrap();
        }
        let mut cfg = profile();
        cfg.owner = text("owner");
        let h = cfg.hagency.as_mut().unwrap();
        h.base = "https://space.example.invalid".to_string();
        h.project = text("project");
        h.space = Some(text("space"));
        h.coordinator = text("coordinator");
        h.reader_token_file = secret("reader", "reader-fixture");
        h.token_file = secret("writer", "writer-fixture");
        let agents = h.agents.as_mut().unwrap();
        agents.implementer = text("impl");
        agents.reviewer = text("review");
        let template = cfg.projects.pop().unwrap();
        for n in 1..=5 {
            let mut p = template.clone();
            p.port = 19000 + n;
            p.id = format!("DEMO-0{n}");
            p.repo = format!("team/app{n}");
            if n == 1 || n == 3 {
                p.backend = "gitcode".into();
            }
            let pin = p.production.as_mut().unwrap();
            pin.proposal = pin.proposal.replace("DEMO-01", &p.id);
            if n == 5 {
                if multiline {
                    pin.proposal.push_str(&"x\n".repeat(1430));
                } else {
                    pin.proposal.push_str(&"长提案。\n".repeat(222));
                }
            }
            pin.proposal_digest = sha256(pin.proposal.as_bytes());
            cfg.projects.push(p);
        }
        cfg.validate().unwrap();
        fs::write(path.join("config.json"), serde_json::to_vec(&cfg).unwrap()).unwrap();
        Self {
            child,
            reader,
            base,
            room: text("room"),
            home,
        }
    }

    fn command(&mut self, request: &str) -> Value {
        writeln!(self.child.stdin.as_mut().unwrap(), "{request}").unwrap();
        receive(&mut self.reader)
    }

    fn connect(&self) -> (Store, Bridge) {
        let mut store = Store::open(self.home.path()).unwrap();
        // Only this test in-memory transport uses a local peer. On-disk
        // validation still rejects a loopback production configuration.
        Arc::make_mut(&mut store.config)
            .hagency
            .as_mut()
            .unwrap()
            .base
            .clone_from(&self.base);
        assert!(store.config.validate().is_err());
        let mut bridge = Bridge::new(store.clone()).unwrap();
        bridge.check().unwrap();
        (store, bridge)
    }

    fn submit(&mut self, store: &Store, bridge: &mut Bridge, n: usize) -> Run {
        let event = self.command(&format!("request DEMO-0{n}"));
        assert_eq!(bridge.poll(0).unwrap(), 1, "intake DEMO-0{n}");
        assert_eq!(bridge.flush().unwrap(), 1);
        let runs = store.runs().unwrap();
        assert_eq!(runs.len(), n);
        let r = runs
            .iter()
            .find(|r| r.input.root == event["event_id"])
            .unwrap();
        assert_eq!(r.stage, Stage::AwaitingSpec);
        assert_eq!(r.input.room, self.room);
        assert!(r.module_plan.is_none());
        let bad = self.command("wrong");
        assert_eq!(bad["tasks"].as_array().unwrap().len(), (n - 1) * 6 + 1);
        assert_eq!(bridge.poll(0).unwrap(), 0);
        assert_eq!(bridge.flush().unwrap(), 0);
        assert_eq!(store.run(&r.id).unwrap().stage, Stage::AwaitingSpec);
        self.command("approve");
        assert_eq!(bridge.poll(0).unwrap(), 1);
        let next = store.run(&r.id).unwrap();
        assert_eq!(next.stage, Stage::Queued);
        assert_eq!(next.version, 2);
        assert_eq!(next.spec.digest, r.spec.digest);
        next
    }
}

// @spec: modules/space_sync
#[test]
fn five_space_orders_share_one_cursor_and_keep_distinct_task_families() {
    let mut peer = Peer::start(false);
    let (store, mut bridge) = peer.connect();
    assert_eq!(bridge.poll(0).unwrap(), 0);
    for n in 1..=5 {
        let r = peer.submit(&store, &mut bridge, n);
        assert_eq!(bridge.flush().unwrap(), 1);
        assert_eq!(bridge.poll(0).unwrap(), 0);
        assert_eq!(bridge.flush().unwrap(), 0);
        let data = peer.command("snapshot");
        let cards = data["tasks"].as_array().unwrap();
        assert_eq!(cards.len(), n * 6);
        assert_eq!(data["observed"].as_array().unwrap().len(), cards.len());
        assert_eq!(data["assignments"], 0);
        let first = 6 * (n - 1);
        let main = cards[first]["id"].as_str().unwrap();
        let ids = store.module_ids(&r, main).unwrap().unwrap();
        assert_eq!(ids.len(), 5);
        for (id, task) in ids.iter().zip(&cards[first + 1..]) {
            assert_eq!(task["parentId"], main);
            assert_eq!(task["id"], *id);
            let details = task["description"].as_str().unwrap();
            for v in [&r.id, &r.spec.digest, &r.input.root] {
                assert!(details.contains(v));
            }
        }
        let posts = data["delivery"].as_array().unwrap();
        assert_eq!(posts.len(), n * 2);
        if n == 5 {
            let first_comment = cards[first]["comments"][0]["body"].as_str().unwrap();
            let original = posts[posts.len() - 2][1]["body"].as_str().unwrap();
            assert!(
                original.len() > 8192,
                "fixture too short: {} bytes",
                original.len()
            );
            assert!(first_comment.contains(&sha256(original.as_bytes())));
        }
        for post in &posts[posts.len() - 2..] {
            assert_eq!(post[0], peer.room);
            let c = &post[1];
            let task = &c["io.gitfab.task.v1"];
            assert_eq!(c["m.relates_to"]["event_id"], r.input.root);
            assert_eq!(task["task_id"], r.id);
            assert_eq!(task["board_id"], main);
            assert_eq!(task["spec"], r.spec.digest);
        }
        assert_eq!(
            posts[posts.len() - 2][1]["org.octos.approval_request"]["summary"],
            r.spec.body
        );
        assert_eq!(
            posts.last().unwrap()[1]["io.gitfab.task.v1"]["modules"],
            json!(r.module_cards())
        );
        store.verify(&r.id).unwrap();
    }
}

// @spec: modules/restart
#[test]
fn lost_ack_restart_and_membership_change_preserve_the_only_task_family() {
    let mut peer = Peer::start(false);
    let r = {
        let (store, mut bridge) = peer.connect();
        assert_eq!(bridge.poll(0).unwrap(), 0);
        let r = peer.submit(&store, &mut bridge, 1);
        peer.command("lose");
        let pending = store.next_delivery().unwrap().unwrap();
        assert!(bridge.publish(&pending).is_err());
        assert!(store.module_ids(&r, "tsk_0").unwrap().is_none());
        r
    };
    let before = peer.command("leave");
    assert_eq!(before["tasks"].as_array().unwrap().len(), 4);
    let (store, mut bridge) = peer.connect();
    let pending = store.next_delivery().unwrap().unwrap();
    assert_eq!(pending.run.id, r.id);
    assert!(bridge.publish(&pending).is_err());
    assert_eq!(peer.command("rejoin")["tasks"], before["tasks"]);
    assert_eq!(bridge.flush().unwrap(), 1);
    let after = peer.command("snapshot");
    assert_eq!(after["tasks"].as_array().unwrap().len(), 6);
    assert_eq!(after["replayed"], 3);
    assert_eq!(
        &after["tasks"].as_array().unwrap()[1..4],
        &before["tasks"].as_array().unwrap()[1..]
    );
    assert!(store.next_delivery().unwrap().is_none());
    store
        .apply(
            &r.id,
            r.version,
            "supervisor",
            "job-1",
            Action::Start(Job::Execute),
        )
        .unwrap();
    let changed = peer.command("tamper");
    let next = store.next_delivery().unwrap().unwrap();
    assert!(bridge.publish(&next).is_err());
    let observed = peer.command("snapshot");
    assert_eq!(observed["tasks"], changed["tasks"]);
    assert_eq!(observed["delivery"], after["delivery"]);
    assert_eq!(observed["assignments"], 0);
    assert_eq!(store.next_delivery().unwrap().unwrap().seq, next.seq);
}

// @spec: modules/intake_size
#[test]
fn bounded_chinese_request_is_preserved_and_bad_inputs_cannot_starve_it() {
    let mut peer = Peer::start(true);
    let (store, mut bridge) = peer.connect();
    assert_eq!(bridge.poll(0).unwrap(), 0);
    let ids = peer.command("invalid");
    assert_eq!(bridge.poll(0).unwrap(), 1);
    assert_eq!(bridge.flush().unwrap(), 1);
    let snapshot = peer.command("snapshot");
    assert_eq!(snapshot["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(snapshot["assignments"], 0);
    let runs = store.runs().unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].input.request, "界".repeat(1000));
    assert!(runs[0].spec.body.contains(&runs[0].input.request));
    assert_eq!(runs[0].input.root, ids["accepted"]);
    let notices = snapshot["notices"].as_array().unwrap();
    assert_eq!(notices.len(), 4);
    for (n, reply) in notices.iter().enumerate() {
        assert_eq!(reply["room_id"], peer.room);
        let c = &reply["content"];
        assert_eq!(c["m.mentions"]["user_ids"], json!([]));
        assert_eq!(c["m.relates_to"]["rel_type"], "m.thread");
        assert_eq!(c["m.relates_to"]["event_id"], ids["rejected"][n]);
        let text = c["body"].as_str().unwrap();
        assert!(text.contains("未创建任务"));
        assert!(text.contains(["3000", "凭据", "正文", "9000"][n]));
        for word in ["界", "sensitive-placeholder", "Bearer", "@"] {
            assert!(!c.to_string().contains(word));
        }
    }
    assert_eq!(bridge.poll(0).unwrap(), 0);
    assert_eq!(bridge.flush().unwrap(), 0);
}

// @spec: modules/before_work
#[test]
fn a_card_edited_after_readback_only_holds_its_order_before_work_starts() {
    use crate::worker::{next_ready, work_one};
    let mut peer = Peer::start(false);
    let (store, mut bridge) = peer.connect();
    assert_eq!(bridge.poll(0).unwrap(), 0);
    let first = peer.submit(&store, &mut bridge, 1);
    assert_eq!(bridge.flush().unwrap(), 1);
    let held = |history| {
        store
            .module_view(&store.snapshot(&first.id).unwrap(), history, None)
            .unwrap()["held"]
            == true
    };
    assert_eq!(next_ready(&store).unwrap().unwrap().id, first.id);
    peer.command("suspend");
    assert!(next_ready(&store).is_err());
    assert!(held(false));
    assert!(!held(true));
    peer.command("resume");
    assert_eq!(next_ready(&store).unwrap().unwrap().id, first.id);
    assert!(!held(false));
    let changed = peer.command("tamper");
    assert!(work_one(&store).is_err());
    assert!(held(false));
    assert_eq!(store.run(&first.id).unwrap().version, first.version);
    let after = peer.command("snapshot");
    assert_eq!(after["assignments"], 0);
    assert_eq!(after["tasks"], changed["tasks"]);
    assert_eq!(after["delivery"], changed["delivery"]);
    let second = peer.submit(&store, &mut bridge, 2);
    assert_eq!(bridge.flush().unwrap(), 1);
    assert_eq!(next_ready(&store).unwrap().unwrap().id, second.id);
    assert!(held(false));
    peer.command("restore");
    assert_eq!(next_ready(&store).unwrap().unwrap().id, first.id);
    assert!(!held(false));
    peer.command("edit");
    assert_eq!(next_ready(&store).unwrap().unwrap().id, second.id);
    assert!(held(false));
    assert_eq!(store.run(&first.id).unwrap().version, first.version);
    assert_eq!(peer.command("snapshot")["assignments"], 0);
}

// @spec: matrix-mcp/order
#[test]
fn monitor_rechecks_the_bound_order_without_signed_side_effects() {
    let mut peer = Peer::start(false);
    let (store, mut bridge) = peer.connect();
    assert_eq!(bridge.poll(0).unwrap(), 0);
    let r = peer.submit(&store, &mut bridge, 1);
    let mut monitor = Store::open_read_only(peer.home.path()).unwrap();
    assert!(monitor.observer());
    assert!(
        monitor
            .conn()
            .unwrap()
            .execute("DELETE FROM settings", [])
            .is_err()
    );
    // As in Peer::connect, only the test transport points at a loopback peer.
    Arc::make_mut(&mut monitor.config)
        .hagency
        .as_mut()
        .unwrap()
        .base
        .clone_from(&peer.base);
    let mut observer = Bridge::new(monitor).unwrap();
    let mut read = |source: &mut Peer| {
        let before = source.command("snapshot");
        let result = observer.monitor_task(&r.id);
        let after = source.command("snapshot");
        for key in ["assignments", "tasks", "delivery"] {
            assert_eq!(before[key], after[key]);
        }
        assert_eq!(store.run(&r.id).unwrap().version, r.version);
        result
    };
    assert!(read(&mut peer).is_err());
    assert_eq!(bridge.flush().unwrap(), 1);
    let record = read(&mut peer).unwrap();
    assert_eq!(record["project"], "DEMO-01");
    assert_eq!(record["stage"], "queued");
    assert_eq!(record["version"], r.version);
    assert_eq!(record["revision"], r.spec.revision);
    assert_eq!(record["specDigest"], r.spec.digest);
    assert_eq!(record["executionHeld"], false);
    store.mark_module_hold(&r, true).unwrap();
    assert_eq!(read(&mut peer).unwrap()["executionHeld"], true);
    store.mark_module_hold(&r, false).unwrap();
    assert_eq!(record["modules"].as_array().unwrap().len(), 5);
    assert_eq!(record["requires"].as_object().unwrap().len(), 5);
    assert_eq!(
        record["planDigest"],
        digest(r.module_plan.as_ref().unwrap()).unwrap()
    );
    let output = record.to_string();
    for secret in [
        &r.input.sender,
        &r.id,
        &r.input.room,
        &r.input.root,
        &r.input.request,
        &peer.base,
    ] {
        assert!(!output.contains(secret));
    }
    for (revoke, restore) in [
        ("suspend", "resume"),
        ("leave", "rejoin"),
        ("tamper", "restore"),
    ] {
        peer.command(revoke);
        assert!(read(&mut peer).is_err(), "{revoke}");
        peer.command(restore);
        assert!(read(&mut peer).is_ok(), "{restore}");
    }
    peer.command("edit");
    assert!(read(&mut peer).is_err());
}
