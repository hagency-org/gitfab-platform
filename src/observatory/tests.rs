use super::*;
use anyhow::Result;
use chrono::Days;
use gitfab_events::{canonical::sha256, sign::Key};
use std::fs;

struct Lab {
    place: tempfile::TempDir,
    key: Key,
    measured: i64,
    config: Value,
}

impl Lab {
    fn setup() -> Self {
        let place = tempfile::tempdir().unwrap();
        let home = place.path();
        fs::create_dir(home.join("config")).unwrap();
        let key = Key::generate("workshop").unwrap();
        let config: Value =
            serde_json::from_str(include_str!("../../config/observatory.example.json")).unwrap();
        fs::write(home.join("config/metrics.pub"), key.public_base64()).unwrap();
        fs::write(home.join("config/observatory.json"), config.to_string()).unwrap();
        Self {
            place,
            key,
            measured: Utc::now().timestamp() - 60,
            config,
        }
    }
    fn sample(&self, ts: i64) -> Value {
        let today = chrono::DateTime::from_timestamp(ts, 0)
            .unwrap()
            .date_naive();
        let days = (0..90u64)
            .rev()
            .map(|offset| json!({"day":today-Days::new(offset),"commits":0,"new":0,"authors":1}))
            .collect::<Vec<_>>();
        let items:Vec<_>=self.config["sources"].as_array().unwrap().iter().map(|source|{
            let field=if source["host"]=="github"{5}else{3};
            json!({"source":source,"attempt":ts,"reason":null,
                "metrics":{"stars":7,"forks":1,"issues":3,"prs":2,"issue_field":field,"branch":"main",
                "sha":"1".repeat(40),"latest":ts-100*86400,"success":ts,
                "commits":20,"contributors":1,"cursor":"unchanged","increment":0,"history":days,
                "snapshots":[{"day":today,"stars":7,"forks":1,"issues":3,"prs":2}]}})
        }).collect();
        json!({"schema":"gitfab.observatory.v1","captured":ts,"items":items,"interval":1500})
    }
    fn issue(&self, report: &Value) -> Vec<u8> {
        let body = report.to_string();
        let issued =
            chrono::DateTime::from_timestamp(report["captured"].as_i64().unwrap(), 0).unwrap();
        let manifest = self
            .key
            .sign(
                &json!({"schema_version":"gitfab.manifest.v1","acceptance_run_id":"metrics",
                "algorithm":"sha256","generated_at":issued.to_rfc3339(),"files":[{
                    "path":"snapshot.json","size":body.len(),"sha256":&sha256(body.as_bytes())[7..]
                }]}),
                "keys/workshop.pub",
            )
            .unwrap();
        serde_json::to_vec(&json!({"manifest":manifest,"body":body})).unwrap()
    }
    fn apply(&self, report: &Value) -> Result<Value> {
        import(self.place.path(), &self.issue(report))
    }
}

// @spec: observatory/verify
#[test]
fn signed_scope_and_monotonic_capture_are_required() {
    let lab = Lab::setup();
    let packet = lab.sample(lab.measured);
    let home = lab.place.path();
    let ack = lab.apply(&packet).unwrap();
    assert_eq!(lab.apply(&packet).unwrap(), ack);
    let changed = lab.sample(lab.measured + 5);
    let mut tampered: Value = serde_json::from_slice(&lab.issue(&changed)).unwrap();
    tampered["body"] = json!(packet.to_string());
    assert!(import(home, &serde_json::to_vec(&tampered).unwrap()).is_err());
    for path in [
        "/items/0/source/repo",
        "/items/2/metrics/history/7/day",
        "/items/1/metrics/snapshots/0/forks",
        "/items/0/metrics/issue_field",
        "/items/3/metrics/history/89/authors",
        "/items/2/attempt",
    ] {
        let mut bad = changed.clone();
        *bad.pointer_mut(path).unwrap() = if path.ends_with("repo") {
            json!("other/project")
        } else {
            json!(50)
        };
        assert!(lab.apply(&bad).is_err(), "{path}");
    }
    for ts in [lab.measured - 1, lab.measured + 4000, lab.measured - 5000] {
        assert!(lab.apply(&lab.sample(ts)).is_err());
    }
    assert_eq!(current(home).unwrap()["digest"], ack["digest"]);
    lab.apply(&changed).unwrap();
    assert!(lab.apply(&packet).is_err());
}

// @spec: observatory/risk
#[test]
fn warns_only_from_fresh_confirmed_activity() {
    let lab = Lab::setup();
    lab.apply(&lab.sample(lab.measured)).unwrap();
    let mut state = metrics::load(lab.place.path(), lab.measured).unwrap();
    let row = &mut state.items[0];
    assert_eq!(risk(row, lab.measured, 100), ("stalled", Some(100)));
    assert_eq!(risk(row, lab.measured, 101), ("active", Some(100)));
    assert_eq!(risk(row, lab.measured + 3601, 1), ("stale", None));
    row.reason = Some("rate".into());
    assert_eq!(risk(row, lab.measured, 1), ("stale", None));
    row.reason = None;
    row.metrics.as_mut().unwrap().latest = Some(lab.measured - 300);
    assert_eq!(risk(row, lab.measured, 7), ("active", Some(0)));
    row.metrics.as_mut().unwrap().latest = None;
    assert_eq!(risk(row, lab.measured, 1), ("empty", None));
    row.metrics = None;
    assert_eq!(risk(row, lab.measured, 1), ("missing", None));
}

// @spec: observatory/draft
#[test]
fn turns_an_operator_request_into_a_reviewable_program() {
    let lab = Lab::setup();
    let scope = metrics::approved(lab.place.path()).unwrap();
    let p=plan::parse("请生成 openJiuwen 在 GitHub 和 AtomGit 的运营大屏，近 14 天展示 Stars、PR、贡献者趋势，超过 12 天没提交标红。浅色",&scope).unwrap();
    assert_eq!(p.sources.len(), 2);
    assert_eq!(p.window, 14);
    assert!(!p.dark);
    assert_eq!(p.fields, ["stars", "prs", "contributors"]);
    assert_eq!(p.threshold, 12);
    // Keep both operator guide examples valid without relying on a saved draft.
    for prompt in [
        "比较 openJiuwen 在 GitHub 和 AtomGit 近 90 天的贡献者增长，连续 14 天没有提交标红",
        "对比 openJiuwen 在 GitHub 和 AtomGit 的贡献者曲线，近 90 天，连续 14 天无提交标红。",
    ] {
        let comparison = plan::parse(prompt, &scope).unwrap();
        assert_eq!(
            comparison
                .sources
                .iter()
                .map(|s| s.id.as_str())
                .collect::<Vec<_>>(),
            ["jiuwen-gh", "jiuwen-atom"]
        );
        assert_eq!(comparison.fields, ["contributors"]);
        assert_eq!((comparison.window, comparison.threshold), (90, 14));
    }
    let custom = plan::parse("生成 isulad-gitee 看板，最近一周，停滞阈值 30 天", &scope).unwrap();
    assert_eq!(custom.sources.len(), 1);
    assert_eq!(custom.window, 7);
    assert_eq!(custom.threshold, 30);
    for bad in [
        "这是没法做的需求",
        "生成 GitLab 监控",
        "给 Elastic 生成运营大屏",
        "生成看板，近 67 天",
        "生成大屏，近 7 天，近 30 天",
        "生成大屏，连续 0 天没有提交标红",
        "生成大屏，连续 7 天无提交标红，连续 5 天无提交标红",
        "生成 Gitee 上 openJiuwen 的看板",
        "生成大屏<script>",
        "生成 javascript:alert(1) 看板",
        "生成 https://evil.example 的大屏",
        "生成深色和浅色看板",
        "生成看板，取消告警",
        "生成三平台 GitHub 大屏",
    ] {
        assert!(
            plan::parse(bad, &scope).is_err(),
            "unexpected program for {bad}"
        );
    }
}

// @spec: observatory/publish
#[test]
fn cannot_publish_without_confirming_the_exact_current_spec() {
    let lab = Lab::setup();
    lab.apply(&lab.sample(lab.measured)).unwrap();
    let home = lab.place.path();
    let send = |request| post(home, "a", request);
    let preview = send(json!({"op":"open"})).unwrap();
    assert_eq!(preview["saved"], false);
    assert!(published(home, "latest").is_err());
    let create = |phrase: &str, previous: &Value| {
        send(json!({"op":"draft","text":phrase,"previous":previous})).unwrap()
    };
    let first = create("生成 GitHub 看板，近 7 天", &Value::Null);
    let first_id = &first["draft"]["digest"];
    let approve = |digest: &Value| json!({"op":"publish","digest":digest});
    assert!(post(home, "other", approve(first_id)).is_err());
    assert!(published(home, first_id.as_str().unwrap()).is_err());
    let next = create(
        "生成 iSulad 运营大屏，近 14 天，连续 6 天无提交告警",
        first_id,
    );
    let key = &next["draft"]["digest"];
    assert_ne!(key, first_id);
    assert_eq!(next["draft"]["revision"], 2);
    assert!(send(approve(first_id)).is_err());
    assert!(send(json!({"op":"draft","text":"生成大屏","previous":first_id})).is_err());
    let deployed = send(approve(key)).unwrap();
    assert!(send(approve(key)).is_err());
    let initial = published(home, "latest").unwrap();
    assert!(initial.contains("iSulad") && initial.contains("14 天"));
    assert_eq!(initial, published(home, key.as_str().unwrap()).unwrap());
    assert_eq!(deployed["history"]["head"], 1);
    assert_eq!(
        send(json!({"op":"read","version":key})).unwrap()["data"]["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let other = create("生成三平台大屏，近 90 天", &Value::Null);
    send(approve(&other["draft"]["digest"])).unwrap();
    assert_ne!(initial, published(home, "latest").unwrap());
    let back = |head| json!({"op":"activate","digest":key,"head":head});
    assert!(send(back(1)).is_err());
    assert_eq!(send(back(2)).unwrap()["history"]["head"], 3);
    assert_eq!(initial, published(home, "latest").unwrap());
    assert!(send(json!({"op":"activate","digest":first_id,"head":3})).is_err());
    fs::write(
        home.join("config/observatory.json"),
        json!({"sources":[lab.config["sources"][0]]}).to_string(),
    )
    .unwrap();
    assert!(published(home, "latest").is_err());
}

// @spec: workspace/names
#[test]
fn project_names_containing_source_ids_preserve_the_selected_mirrors() {
    let scope = [
        ("desktop", "Lab-Desktop", "github"),
        ("server", "Lab-Server", "github"),
        ("orbit-gh", "Orbit", "github"),
        ("orbit-code", "Orbit", "gitcode"),
        ("nova-code", "Nova", "gitcode"),
        ("nova-gitee", "Nova", "gitee"),
    ]
    .map(|(id, name, host)| Source {
        id: id.into(),
        name: name.into(),
        host: host.into(),
        repo: format!("lab/{name}"),
    });
    // The editor emits whole projects, a platform filter, or exact IDs for mixed mirrors.
    for (text, selected) in [
        (
            "生成 Lab-Server、Orbit、Nova 的运营大屏，近 14 天，连续 1 天无提交标红。",
            &[1usize, 2, 3, 4, 5][..],
        ),
        (
            "生成 Lab-Desktop 贡献者曲线，近 90 天，连续 14 天无提交标红。",
            &[0],
        ),
        ("生成 Lab-Desktop、Orbit 在 GitHub 的运营大屏", &[0, 2]),
        ("生成 Nova 看板", &[4, 5]),
        ("生成 nova-gitee 看板", &[5]),
        (
            "生成 desktop、server、orbit-code、nova-code、nova-gitee 看板",
            &[0, 1, 3, 4, 5],
        ),
    ] {
        let plan = plan::parse(text, &scope).unwrap_or_else(|e| panic!("{text}: {e}"));
        let expected: Vec<_> = selected.iter().map(|&i| scope[i].clone()).collect();
        assert_eq!(plan.sources, expected, "{text}");
    }
    let mut reversed = scope.clone();
    reversed.reverse();
    for text in [
        "生成 lab/Nova 看板",
        "生成 lab/Lab-Server 看板",
        "生成 Lab-Desktop 在 Gitee 的看板",
        "生成 Lab-Server、desktop 看板",
        "生成 Other-Server 看板",
        "生成 server、Orbit 看板",
        "生成 Lab-Server 在 GitHub 和 Gitee 的看板",
    ] {
        for catalogue in [&scope, &reversed] {
            assert!(plan::parse(text, catalogue).is_err(), "{text}");
        }
    }
}

// @spec: workspace/selection
#[test]
fn selected_sources_and_threshold_must_match_the_parsed_spec() {
    let lab = Lab::setup();
    let home = lab.place.path();
    lab.apply(&lab.sample(lab.measured)).unwrap();
    let tab = uuid::Uuid::new_v4().to_string();
    let scope = metrics::approved(home).unwrap();
    // The first and last repositories are on different projects and different platforms.
    let edit = json!({
        "op":"draft",
        "text":"生成 jiuwen-gh、isulad-gitee 的运营大屏，近 90 天展示贡献者、提交量，连续 14 天无提交标红。深色。",
        "previous":null,
        "selection":{"sources":[scope[0],scope[3]],"fields":["contributors","commits"],
                     "window":90,"threshold":14,"dark":true}
    });
    let result = post(home, &tab, edit.clone()).unwrap();
    let draft = &result["draft"];
    for k in ["sources", "fields", "threshold", "window", "dark"] {
        assert_eq!(draft["plan"][k], edit["selection"][k]);
    }
    assert_eq!(result["data"]["items"].as_array().unwrap().len(), 2);
    for (path, change) in [
        ("/selection/sources/0/repo", json!("else/where")),
        ("/selection/sources/1", json!(scope[0])),
        ("/selection/threshold", json!(2)),
        ("/selection/window", json!(7)),
        ("/selection/dark", json!(false)),
        ("/selection/fields", json!(["stars"])),
        (
            "/text",
            json!("生成三平台运营大屏，近 30 天展示全部指标，连续 7 天无提交标红。"),
        ),
    ] {
        let mut changed = edit.clone();
        changed["previous"] = draft["digest"].clone();
        *changed.pointer_mut(path).unwrap() = change;
        assert_eq!(post(home, &tab, changed).unwrap()["ok"], false);
        let view = post(home, &tab, json!({"op":"open"})).unwrap();
        assert_eq!(view["draft"]["digest"], draft["digest"]);
        assert!(view["history"]["active"].as_str().is_none_or(str::is_empty));
    }
    let natural=post(home,&tab,json!({"op":"draft","previous":draft["digest"],
        "text":"对比 openJiuwen 在 GitHub 和 AtomGit 的贡献者和提交量，近 90 天，连续 14 天无提交标红。"})).unwrap();
    assert_eq!(
        natural["draft"]["plan"]["sources"],
        json!([scope[0], scope[1]])
    );
    assert!(post(home, &tab, json!({"op":"publish","digest":draft["digest"]})).is_err());
    assert!(published(home, "latest").is_err());
}

// @spec: observatory/collectors
#[test]
fn each_collector_updates_only_its_own_signed_rows() {
    let a = Lab::setup();
    let b = Lab::setup();
    let home = a.place.path();
    let sources = &a.config["sources"];
    let groups = json!([
        {"id":"core","sources":[sources[0]["id"],sources[2]["id"]]},
        {"id":"mirror","sources":[sources[1]["id"],sources[3]["id"]]}]);
    let config = home.join("config/collectors.json");
    fs::write(&config, groups.to_string()).unwrap();
    let second = home.join("config/metrics-mirror.pub");
    fs::write(home.join("config/metrics-core.pub"), a.key.public_base64()).unwrap();
    fs::write(&second, b.key.public_base64()).unwrap();
    let part = |ts, offset| {
        let mut v = a.sample(ts);
        v["items"] = json!([v["items"][offset], v["items"][offset + 2]]);
        v
    };
    let t = a.measured;
    let first = part(t, 0usize);
    let other = part(t - 20, 1usize);
    assert!(a.apply(&a.sample(t)).is_err());
    assert!(a.apply(&other).is_err());
    assert!(import(home, &b.issue(&first)).is_err());
    let ack = a.apply(&first).unwrap();
    assert!(current(home).is_err());
    import(home, &b.issue(&other)).unwrap();
    let board = current(home).unwrap();
    assert_eq!(board["captured"], t - 20);
    for x in 0..4 {
        assert_eq!(board["items"][x]["source"], sources[x]);
    }
    assert_ne!(board["digest"], ack["digest"]);
    assert_eq!(a.apply(&first).unwrap(), ack);
    let changed = part(t + 1, 0usize);
    a.apply(&changed).unwrap();
    assert!(a.apply(&first).is_err());
    assert_ne!(board["digest"], current(home).unwrap()["digest"]);
    let state = metrics::load(home, t + MAX_AGE).unwrap();
    assert_eq!(risk(&state.items[0], t + MAX_AGE, 7).0, "stalled");
    assert_eq!(risk(&state.items[1], t + MAX_AGE, 7).0, "stale");
    let mut bad = groups.clone();
    bad[1]["sources"][0] = sources[0]["id"].clone();
    fs::write(&config, bad.to_string()).unwrap();
    assert!(current(home).is_err());
    fs::write(&config, groups.to_string()).unwrap();
    fs::write(&second, a.key.public_base64()).unwrap();
    assert!(current(home).is_err());
}
