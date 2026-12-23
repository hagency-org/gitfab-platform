use super::*;
use gitfab_events::{canonical::sha256, sign::Key};

const PROJECT: &str = "DEMO-01";
const HERE: &str = "https://work.example";
const PEER: &str = "https://partner.example";
const OWNER: &str = "@owner:work.example";
const CODE: &str = "@builder:work.example";
const REVIEW: &str = "@review:partner.example";
const NOW: i64 = 10_000;
const TASK: &str = "gf-0123456789abcdef0123";

struct Lab {
    keys: BTreeMap<&'static str, Key>,
    engine: Engine,
    serial: u32,
    clock: i64,
}
fn signed(k: &Key, row: impl Into<Value>) -> Value {
    let row = row.into();
    k.sign(
        &row,
        if row["actor"] == "workshop" {
            "keys/workshop.pub"
        } else {
            "keys/signer.pub"
        },
    )
    .unwrap()
}
fn ticket(version: u32, role: &str) -> Ticket {
    Ticket {
        task: TASK.into(),
        spec: sha256(b"spec"),
        approval: "$human".into(),
        version,
        team: Agents {
            implementer: CODE.into(),
            reviewer: REVIEW.into(),
        },
        role: role.into(),
        round: 0,
    }
}
impl Lab {
    fn new(budget: u64) -> Self {
        let keys: BTreeMap<_, _> = [HERE, PEER, OWNER, CODE, REVIEW, "meter", "workshop"]
            .into_iter()
            .map(|id| {
                (
                    id,
                    Key::generate(if id == "workshop" {
                        "workshop"
                    } else {
                        "signer"
                    })
                    .unwrap(),
                )
            })
            .collect();
        let policy: Policy =
            serde_json::from_value(json!({"schema_version":"gitfab.fleet-policy.v1",
            "issuer":HERE,"owner":OWNER,"coordinator":"@gitfab:work.example",
            "scope":sha256(b"team"),"projects":[PROJECT],
            "peers":{(PEER):keys[PEER].public_base64()},"meter":keys["meter"].public_base64(),
            "opening":budget,"rate_cpu":2,"rate_gpu":3,"reserve":10,"award":3,"min_score":3}))
            .unwrap();
        let engine = Engine::new(
            policy,
            keys[HERE].public_base64(),
            keys["workshop"].public_base64(),
        )
        .unwrap();
        Self {
            keys,
            engine,
            serial: 0,
            clock: NOW,
        }
    }
    fn event(&mut self, actor: &str, body: impl Into<Value>) -> Value {
        let body = body.into();
        self.serial += 1;
        signed(
            &self.keys[actor],
            json!({"schema_version":"gitfab.fleet-event.v1",
            "scope":self.engine.policy.scope,"project":PROJECT,"actor":actor,
            "nonce":format!("n-{}",self.serial),"issued_ms":self.clock,"body":body}),
        )
    }
    fn send(&mut self, actor: &str, body: Value) -> Result<bool> {
        let v = self.event(actor, body);
        self.engine.apply(&v, self.clock, actor == "workshop")
    }
    fn grant(&self, actor: &str, serial: u32) -> Value {
        let (owner, role, home) = match actor {
            OWNER => (OWNER, "human", HERE),
            CODE => (OWNER, "implementer", HERE),
            _ => ("@member:partner.example", "reviewer", PEER),
        };
        let grant = signed(
            &self.keys[actor],
            json!({
                "schema_version":"gitfab.declaration.v1","scope":self.engine.policy.scope,"project":PROJECT,
                "home":home,"actor":actor,"owner":owner,"generation":serial,
                "public_key":self.keys[actor].public_base64(),"role":role,
                "capabilities":match role{"human"=>vec!["approve"],"reviewer"=>vec!["review"],_=>vec!["code","test"]},
                "node":format!("node-{role}"),"slots":1,"expires_ms":self.clock+500_000,
                "pool":if actor==REVIEW{signed(&self.keys["meter"],json!({"schema_version":"gitfab.pool-grant.v1","scope":self.engine.policy.scope,
                    "project":PROJECT,"actor":actor,"owner":owner,"home":home,"key":self.keys[actor].public_base64(),
                    "role":role,"grant":"grant-1","evidence":sha256(b"pool"),"expires_ms":self.clock+450_000}))}else{Value::Null}
            }),
        );
        json!({"kind":"grant","claim":grant})
    }
    fn pulse(&mut self, actor: &str) -> Result<bool> {
        self.send(actor,json!({"kind":"heartbeat","generation":1,"sequence":1,"available":1,
            "os":"linux","arch":"x86_64","device":"cpu","session":"tmux-2","expires_ms":self.clock+60_000}))
    }
    fn ready(&mut self) {
        for actor in [OWNER, CODE, REVIEW] {
            self.send(HERE, self.grant(actor, 1)).unwrap();
            if actor != OWNER {
                self.pulse(actor).unwrap();
            }
        }
        self.send(
            OWNER,
            json!({"kind":"consent","task":TASK,"spec":sha256(b"spec"),"approval":"$human",
            "team":ticket(3,"implementer").team,"budget":40,"expires_ms":NOW+100_000}),
        )
        .unwrap();
    }
    fn start(&mut self, version: u32, role: &str) -> Result<String> {
        let req = ticket(version, role);
        let placement = self.engine.plan(PROJECT, &req, NOW)?;
        self.send(
            "workshop",
            json!({"kind":"reserve","ticket":req,"placement":placement}),
        )?;
        Ok(req.id())
    }
    fn finish(&mut self, version: u32, actor: &str, outcome: &str, units: u64) -> Result<String> {
        let role = if actor == CODE {
            "implementer"
        } else {
            "reviewer"
        };
        let id = self.start(version, role)?;
        let finish = json!({"kind":"finish","reservation":id,"status":outcome,"commit":"d".repeat(40),
            "response":sha256(actor.as_bytes()),"report":sha256(b"report")});
        self.send("workshop", finish.clone())?;
        self.send(
            actor,
            json!({"kind":"attest","reservation":id,"outcome":digest(&finish)?}),
        )?;
        self.send("meter", usage(&id, units))?;
        Ok(id)
    }
}
fn usage(id: &str, units: u64) -> Value {
    json!({"kind":"usage","reservation":id,"source":sha256(id.as_bytes()),"units":units,
        "model_tokens":123,"pool":if id.ends_with("-5"){json!("grant-1")}else{Value::Null}})
}

// @spec: fleet/identities
#[test]
fn independently_signed_identity_and_owner_capabilities() {
    let mut h = Lab::new(30);
    let grant = h.grant(CODE, 1);
    let mut modified = grant.clone();
    modified["claim"]["actor"] = json!(REVIEW);
    assert!(h.send(HERE, modified).is_err());
    assert!(h.send(PEER, grant.clone()).is_err());
    h.send(HERE, grant.clone()).unwrap();
    assert!(h.send(HERE, grant).is_err());
    let mut v = h.event(CODE, json!({"kind":"heartbeat"}));
    v["scope"] = json!(sha256(b"another"));
    assert!(h.engine.apply(&v, NOW, false).is_err());
    h.pulse(CODE).unwrap();
    assert!(h.pulse(CODE).is_err());
    h.keys.insert(CODE, Key::generate("signer").unwrap());
    assert!(h.pulse(CODE).is_err());
    h.send(HERE, h.grant(CODE, 2)).unwrap();
    assert!(h.pulse(CODE).is_err());
}

// @spec: fleet/routing
#[test]
fn no_unapproved_substitution_or_overbooking() {
    let mut h = Lab::new(40);
    let t = ticket(3, "implementer");
    assert!(h.engine.plan(PROJECT, &t, NOW).is_err());
    h.ready();
    assert!(h.engine.plan(PROJECT, &t, NOW + 60_001).is_err());
    let mut wrong = t.clone();
    wrong.team.implementer = REVIEW.into();
    assert!(h.engine.plan(PROJECT, &wrong, NOW).is_err());
    wrong = t.clone();
    wrong.approval = "$stale".into();
    assert!(h.engine.plan(PROJECT, &wrong, NOW).is_err());
    h.start(3, "implementer").unwrap();
    assert!(h.start(4, "implementer").is_err());
    assert!(h.start(5, "reviewer").is_err());
}

// @spec: fleet/reputation
#[test]
fn a_review_score_follows_the_verified_pair_once() {
    let mut h = Lab::new(50);
    h.ready();
    let a = h.finish(3, CODE, "passed", 2).unwrap();
    let b = h.finish(5, REVIEW, "approved", 1).unwrap();
    let score = json!({"kind":"score","implementation":a,"review":b,"value":4,"evidence":sha256(REVIEW.as_bytes())});
    assert!(h.send(CODE, score.clone()).is_err());
    let mut altered = score.clone();
    altered["review"] = json!("different");
    assert!(h.send(REVIEW, altered).is_err());
    let permit = json!({"kind":"publish","task":TASK,"spec":sha256(b"spec"),"commit":"d".repeat(40),
        "review":b,"expires_ms":NOW+90_000});
    assert!(h.send(OWNER, permit.clone()).is_err());
    let mut wrong = score.clone();
    wrong["evidence"] = json!(sha256(b"unrelated"));
    assert!(h.send(REVIEW, wrong).is_err());
    h.send(REVIEW, score.clone()).unwrap();
    assert!(h.send(REVIEW, score).is_err());
    assert_eq!(h.engine.score(PROJECT, CODE), Some(4));
    assert_eq!(h.engine.balance(PROJECT, OWNER), 47);
    assert!(h.send(REVIEW, permit.clone()).is_err());
    h.send(OWNER, permit).unwrap();
    let mut publication = json!({"kind":"published","task":TASK,"spec":sha256(b"spec"),
        "commit":"f".repeat(40),"archive":sha256(b"archive")});
    assert!(h.send("workshop", publication.clone()).is_err());
    publication["commit"] = json!("d".repeat(40));
    h.send("workshop", publication.clone()).unwrap();
    assert!(h.send("workshop", publication).is_err());
    let mut t = ticket(7, "implementer");
    t.round = 1;
    assert!(h.engine.plan(PROJECT, &t, NOW).is_err());
}

#[test]
fn score_affects_the_next_order_and_a_pool_grant_cannot_be_forged() {
    let mut h = Lab::new(200);
    let mut pool = canonical::payload(&h.grant(REVIEW, 1)["claim"]);
    pool["pool"]["grant"] = json!("replacement");
    let swapped = signed(&h.keys[REVIEW], pool);
    assert!(
        h.send(HERE, json!({"kind":"grant","claim":swapped}))
            .is_err()
    );
    h.ready();
    let a = h.finish(3, CODE, "passed", 1).unwrap();
    let b = h.finish(5, REVIEW, "rejected", 1).unwrap();
    let mut next = ticket(7, "implementer");
    next.round = 1;
    h.engine.plan(PROJECT, &next, NOW).unwrap();
    h.send(
        REVIEW,
        json!({"kind":"score","implementation":a,"review":b,
        "value":2,"evidence":sha256(REVIEW.as_bytes())}),
    )
    .unwrap();
    assert!(h.engine.plan(PROJECT, &next, NOW).is_err());
    assert_eq!(h.engine.balance(PROJECT, OWNER), 196);
}

// @spec: fleet/revocation
#[test]
fn local_or_trusted_home_can_revoke_without_rewriting_history() {
    let mut h = Lab::new(30);
    h.ready();
    let deny = |actor| json!({"kind":"revoke","subject":actor,"generation":1,"evidence":sha256(b"reason")});
    assert!(h.send(PEER, deny(CODE)).is_err());
    h.send(PEER, deny(REVIEW)).unwrap();
    assert!(h.start(3, "implementer").is_err());
    h.send(HERE, deny(CODE)).unwrap();
    assert!(h.send(HERE, h.grant(CODE, 1)).is_err());
    assert!(h.send(HERE, h.grant(CODE, 2)).is_err());
    assert!(h.pulse(CODE).is_err());
}

// @spec: fleet/ledger
#[test]
fn actual_usage_settles_once_and_failed_work_releases_the_remainder() {
    let mut h = Lab::new(9);
    h.ready();
    assert!(h.start(3, "implementer").is_err());
    let mut h = Lab::new(30);
    h.ready();
    let id = h.start(3, "implementer").unwrap();
    assert_eq!(h.engine.balance(PROJECT, OWNER), 20);
    assert!(h.send("meter", usage(&id, 2)).is_err());
    h.send(
        "workshop",
        json!({"kind":"finish","reservation":id,"status":"failed",
        "commit":null,"response":null,"report":null}),
    )
    .unwrap();
    assert!(h.send("meter", usage(&id, 9)).is_err());
    assert!(h.send(CODE, usage(&id, 2)).is_err());
    h.send("meter", usage(&id, 2)).unwrap();
    assert!(h.send("meter", usage(&id, 2)).is_err());
    assert_eq!(h.engine.balance(PROJECT, OWNER), 26);
}

// @spec: fleet/transport
#[test]
fn structured_transports_preserve_the_same_signed_message() {
    let mut h = Lab::new(20);
    let grant = h.grant(CODE, 1);
    let v = h.event(HERE, grant);
    for (i, kind) in ["matrix", "kind111", "activity"].into_iter().enumerate() {
        let wrapper = wire::wrap(kind, &v).unwrap();
        let raw = wire::unwrap(&wrapper).unwrap();
        assert_eq!(raw, v);
        assert_eq!(h.engine.apply(&raw, NOW, false).unwrap(), i == 0);
        let mut changed = wrapper;
        changed["actor"] = json!(REVIEW);
        assert!(wire::unwrap(&changed).is_err());
    }
    let mut changed = v.clone();
    changed["schema_version"] = json!("gitfab.fleet-event.v2");
    assert!(h.engine.apply(&changed, NOW, false).is_err());
    let collision = h.event(HERE, h.grant(REVIEW, 1));
    let mut changed = gitfab_events::canonical::payload(&collision);
    changed["nonce"] = v["nonce"].clone();
    assert!(
        h.engine
            .apply(&signed(&h.keys[HERE], changed), NOW, false)
            .is_err()
    );
}

mod persisted {
    use super::*;
    use crate::{
        domain::{Action, Human, Intake, Job, Run},
        now_ms,
        store::Store,
    };
    use std::{fs, os::unix::fs::PermissionsExt};
    use tempfile::TempDir;

    fn profile(h: &mut Lab) -> (TempDir, Store) {
        let temp = tempfile::tempdir().unwrap();
        let keys = temp.path().join("keys");
        fs::create_dir(&keys).unwrap();
        let k = &h.keys["workshop"];
        fs::write(keys.join("workshop.key"), k.seed_base64()).unwrap();
        fs::set_permissions(keys.join("workshop.key"), fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(keys.join("workshop.pub"), k.public_base64()).unwrap();
        fs::write(
            keys.join("fleet-authority.pub"),
            h.keys[HERE].public_base64(),
        )
        .unwrap();
        let mut cfg: Value =
            serde_json::from_str(include_str!("../../config/space.example.json")).unwrap();
        cfg["mode"] = json!("live");
        cfg["owner"] = json!(OWNER);
        cfg["hagency"]["space"] = Value::Null;
        cfg["hagency"]["room"] = json!("!room:work.example");
        cfg["hagency"]["agents"] = json!(ticket(3, "implementer").team);
        cfg["hagency"]["coordinator"] = json!(h.engine.policy.coordinator);
        cfg["projects"] = json!([{"id":PROJECT,"title":"测试","backend":"github","repo":"team/project",
            "baseline":"a".repeat(40),"branch":"main","port":19001,
            "prd_digest":sha256(b"prd"),"tests_digest":sha256(b"cases")}]);
        fs::write(temp.path().join("config.json"), cfg.to_string()).unwrap();
        let store = Store::open(temp.path()).unwrap();
        h.engine.policy.scope = store.setting("binding").unwrap().unwrap();
        h.clock = now_ms();
        let policy = signed(&h.keys[HERE], json!(h.engine.policy));
        store.fleet_edit(&policy, true).unwrap();
        assert!(store.fleet_edit(&policy, true).is_err());
        (temp, store)
    }

    fn acknowledge(store: &Store) {
        let d = store.next_delivery().unwrap().unwrap();
        store
            .delivered(
                d.seq,
                &format!("$receipt{}", d.seq),
                &format!("cmt_{}", d.seq),
            )
            .unwrap();
    }

    fn queued(h: &mut Lab, store: &Store) -> Run {
        for actor in [OWNER, CODE, REVIEW] {
            let grant = h.event(HERE, h.grant(actor, 1));
            store.fleet_edit(&grant, false).unwrap();
            assert_eq!(store.fleet_edit(&grant, false).unwrap()["accepted"], false);
        }
        let run = store
            .submit(Intake {
                project: PROJECT.into(),
                root: "$root".into(),
                room: "!room:work.example".into(),
                request: "UI 统计筛选结果".into(),
                sender: OWNER.into(),
                matrix: true,
            })
            .unwrap();
        acknowledge(store);
        let r = store
            .apply(
                &run.id,
                run.version,
                OWNER,
                "$human",
                Action::Human(Human::Decide {
                    approve: true,
                    spec_digest: run.spec.digest,
                    revision: run.spec.revision,
                }),
            )
            .unwrap();
        acknowledge(store);
        assert!(store.route_ready(&r, Job::Execute).is_err());
        let consent = h.event(
            OWNER,
            json!({"kind":"consent","task":r.id,"spec":r.spec.digest,"approval":"$human",
            "team":ticket(3,"implementer").team,"budget":30,"expires_ms":h.clock+120_000}),
        );
        store.fleet_edit(&consent, false).unwrap();
        let pulse=h.event(CODE,json!({"kind":"heartbeat","generation":1,"sequence":1,"available":1,
            "os":"macos","arch":"aarch64","device":"cpu","session":"agent-1","expires_ms":h.clock+60_000}));
        store.fleet_edit(&pulse, false).unwrap();
        r
    }

    #[test]
    fn reservation_rolls_back_with_task_restart_preserves_balance_and_revocation() {
        let mut h = Lab::new(40);
        let (_temp, store) = profile(&mut h);
        let r = queued(&mut h, &store);
        let start = || {
            store.apply(
                &r.id,
                r.version,
                "supervisor",
                "step",
                Action::Start(Job::Execute),
            )
        };
        store
            .conn()
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER failed_step BEFORE UPDATE ON runs
            BEGIN SELECT RAISE(ABORT,'fault'); END;",
            )
            .unwrap();
        assert!(start().is_err());
        assert_eq!(
            store.fleet_status(PROJECT).unwrap()["totals"]["reserved"],
            0
        );
        store
            .conn()
            .unwrap()
            .execute_batch("DROP TRIGGER failed_step")
            .unwrap();
        let active = start().unwrap();
        assert_eq!(start().unwrap().version, active.version);
        let opened = Store::open(&store.home).unwrap();
        assert_eq!(
            opened.fleet_status(PROJECT).unwrap()["totals"]["reserved"],
            10
        );
        opened.check_dispatch(&active).unwrap();
        let deny = h.event(
            HERE,
            json!({"kind":"revoke","subject":CODE,"generation":1,"evidence":sha256(b"revoked")}),
        );
        store.fleet_edit(&deny, false).unwrap();
        assert!(opened.check_dispatch(&active).is_err());
        let stopped = opened
            .apply(
                &active.id,
                active.version,
                "supervisor",
                "interrupted",
                Action::Interrupted {
                    reason: "authorization revoked".into(),
                },
            )
            .unwrap();
        let id = format!("{}-{}", r.id, active.version);
        let usage = h.event("meter", usage(&id, 2));
        opened.fleet_edit(&usage, false).unwrap();
        assert_eq!(
            store.fleet_status(PROJECT).unwrap()["totals"]["available"],
            36
        );
        let past = store.fleet_view(&stopped, true).unwrap();
        assert_eq!(past["totals"]["available"], 30);
        assert_eq!(past["totals"]["reserved"], 10);
        assert!(past.get("online").is_none());
        let archive = store.fleet_export().unwrap();
        let tip = archive["tip"].as_str().unwrap();
        let check = |file: &Value| {
            commands::check_archive(
                file,
                &h.keys[HERE].public_base64(),
                &h.keys["workshop"].public_base64(),
                tip,
                PROJECT,
            )
        };
        assert_eq!(check(&archive).unwrap()["totals"]["difference"], 0);
        let mut fake = archive.clone();
        fake["events"][0]["event"]["project"] = json!("DEMO-05");
        assert!(check(&fake).is_err());
        fake = archive.clone();
        fake["events"].as_array_mut().unwrap().pop();
        assert!(check(&fake).is_err());
        assert!(
            store
                .conn()
                .unwrap()
                .execute("DELETE FROM fleet_journal", [])
                .is_err()
        );
        fs::remove_file(store.home.join("keys/fleet-authority.pub")).unwrap();
        assert!(opened.fleet_status(PROJECT).is_err());
    }
}
