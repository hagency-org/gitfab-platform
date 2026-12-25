//! Same project and coordinator as the original order, with a separate reader.
//! Every create has a stable intent, independent of the current attempt or round.
use super::{Bridge, Context, Pending, Result, Run, Value, ensure, json, txt};
use crate::production::modules::Module;
use std::collections::BTreeSet;

pub(crate) fn child_id(s: &str) -> bool {
    s.strip_prefix("tsk_").is_some_and(|v| {
        !v.is_empty() && v.len() <= 124 && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    })
}

pub(crate) struct Mirror<'a> {
    pub run: &'a Run,
    pub project: &'a str,
    pub owner: &'a str,
    pub parent: &'a str,
}

struct Move {
    id: String,
    state: String,
    key: String,
    version: u64,
}

impl Mirror<'_> {
    fn fields(&self, m: &Module) -> Value {
        let r = self.run;
        let dependency = m
            .requires
            .iter()
            .map(|k| k.name())
            .collect::<Vec<_>>()
            .join(" + ");
        let deps = if dependency.is_empty() {
            "批准 Spec"
        } else {
            &dependency
        };
        json!({"parentId":self.parent,
            "title":format!("{} · {}",r.project.id,m.title),
            "labels":[r.project.id,"GitFab",m.key.name()],
            "description":format!("{} · {} · Spec v{}\n{}\n\n要求　{}\n验收　{}\n能力　{}\n执行　{}\n前置　{}\n\n原讨论串 {}\n进度由 GitFab 从主任务同步。移动本卡不会触发执行。",
            r.id,m.key.name(),r.spec.revision,r.spec.digest,m.scope,m.test,m.capability,m.route,deps,r.input.root)})
    }

    fn common(&self, task: &Value, id: &str) -> Result<()> {
        ensure!(
            child_id(id)
                && task["id"] == id
                && task["projectId"] == self.project
                && task["createdBy"] == self.owner
                && task.get("archivedAt") == Some(&Value::Null),
            "模块卡所属项目、创建人或归档状态已变化"
        );
        Ok(())
    }

    fn check_root(&self, task: &Value) -> Result<()> {
        self.common(task, self.parent)?;
        ensure!(
            task.get("parentId") == Some(&Value::Null)
                && txt(task, "description")?.contains(&self.run.input.root),
            "主卡关联已变更"
        );
        Ok(())
    }

    fn check(&self, t: &Value, id: &str, fields: &Value) -> Result<()> {
        self.common(t, id)?;
        ensure!(
            t["parentId"] == self.parent
                && t["title"] == fields["title"]
                && t["labels"] == fields["labels"]
                && t["description"] == fields["description"],
            "模块卡内容或父级已变化，请核对原任务"
        );
        Ok(())
    }

    // Empty bindings are only accepted during the original spec_approved delivery.
    // A lost create response replays the exact same native idempotency key.
    pub(crate) fn sync(
        &self,
        bound: Option<&[String]>,
        prior: Option<&Run>,
        mut board: impl FnMut(bool, &str, Option<Value>) -> Result<Value>,
    ) -> Result<Vec<String>> {
        let r = self.run;
        r.check_modules()?;
        let plan = r.module_plan.as_ref().context("missing plan")?;
        ensure!(child_id(self.parent), "invalid parent");
        let root = format!("/tasks/{}", self.parent);
        self.check_root(&board(true, &root, None)?["task"])?;
        let desired = r.module_cards();
        let previous = prior.map_or_default(Run::module_cards);
        let mut ids = vec![];
        let mut versions = vec![];
        let mut moves = vec![];
        if let Some(ids) = bound {
            ensure!(ids.len() == plan.items.len(), "incomplete task binding");
        }
        for (i, m) in plan.items.iter().enumerate() {
            let fields = self.fields(m);
            let key = format!("{}-s{}-{}", r.id, r.spec.revision, m.key.name());
            let id = if let Some(ids) = bound {
                ids[i].clone()
            } else {
                ensure!(
                    prior.is_none() && r.stage == crate::domain::Stage::Queued && r.round == 0,
                    "不可补建已关联的任务"
                );
                let cmd = json!({"idempotencyKey":format!("{key}-create"),"state":"todo","fields":fields});
                let created = board(false, "/tasks", Some(cmd))?;
                txt(&created["task"], "id")?.to_owned()
            };
            ensure!(
                child_id(&id) && id != self.parent && !ids.contains(&id),
                "invalid child receipt"
            );
            let row = board(true, &format!("/tasks/{id}"), None)?;
            let t = &row["task"];
            self.check(t, &id, &fields)?;
            let want = txt(&desired[i], "state")?;
            let current = txt(t, "state")?;
            let version = t["version"]
                .as_u64()
                .filter(|n| *n > 0)
                .context("child version missing")?;
            if current != want {
                ensure!(
                    previous
                        .get(i)
                        .is_some_and(|p| p["key"] == desired[i]["key"] && p["state"] == current),
                    "子任务已由其他操作修改，停止同步"
                );
                moves.push(Move {
                    id: id.clone(),
                    key: format!("{key}-v{}-move-{version}", r.version),
                    version,
                    state: want.to_owned(),
                });
            }
            ids.push(id);
            versions.push((version, current != want));
        }
        // Check the whole set before moving any child. Conditional updates protect
        // against a concurrent edit between readback and the individual move.
        for op in moves {
            board(
                false,
                &format!("/tasks/{}/move", op.id),
                Some(json!({
                "idempotencyKey":op.key,"expectedVersion":op.version,
                "state":op.state,"position":"append"})),
            )?;
        }
        let detail = board(true, &root, None)?;
        self.check_root(&detail["task"])?;
        let children = detail["subtasks"]
            .as_array()
            .context("no child task list")?;
        let mut seen = BTreeSet::new();
        for (i, id) in ids.iter().enumerate() {
            let t = children
                .iter()
                .find(|v| v["id"] == *id)
                .context("原卡缺少子任务")?;
            self.common(t, id)?;
            let (v, changed) = versions[i];
            ensure!(
                t["state"] == desired[i]["state"]
                    && t["parentId"] == self.parent
                    && v.checked_add(u64::from(changed))
                        .is_some_and(|n| t["version"] == n)
                    && seen.insert(id),
                "子任务版本或阶段回读不一致"
            );
        }
        Ok(ids)
    }
}

impl Bridge {
    /// Validate the *last published* revision before starting a new operation.
    /// The next revision will have different card states, so a check performed
    /// only while publishing that revision cannot protect the dispatch.
    pub(crate) fn before_work(&mut self, r: &Run, job: crate::domain::Job) -> Result<()> {
        use crate::domain::Job;
        r.check_order(self.h.agents.as_ref(), self.h.review_room.as_deref())?;
        r.check_modules()?;
        let snapshot = self.store.snapshot(&r.id)?;
        ensure!(
            snapshot.run.version == r.version
                && snapshot.pending == 0
                && r.project == *self.store.config.project(&r.project.id)?
                && r.stage.job() == Some(job),
            "stale queue entry"
        );
        let parent = snapshot.board_id.context("unbound project card")?;
        self.store.verify(&r.id)?;
        self.check()?;
        let mut source = self.authorized_origin(&r.input.room)?;
        if matches!(job, Job::Execute | Job::Review) {
            self.verify_team(&mut source)?;
        } else if matches!(job, Job::Release | Job::Deploy | Job::Restore) {
            self.review_binding(r)?;
        }
        source
            .check_assignment_approval(r)
            .context("原讨论串的确认回读失败")?;
        source.verify_modules(r, &parent)?;
        Ok(())
    }

    pub(super) fn sync_modules(&mut self, item: &Pending, parent: &str) -> Result<()> {
        let r = &item.run;
        if r.module_plan.is_none() {
            return Ok(());
        }
        let h = self.h.clone();
        let mirror = Mirror {
            run: r,
            project: &h.project,
            owner: &h.coordinator,
            parent,
        };
        let bound = self.store.module_ids(r, parent)?;
        let prior = if item.action == "spec_approved" {
            None
        } else {
            ensure!(bound.is_some(), "missing original child bindings");
            Some(
                self.store
                    .view_at(&r.id, r.version.checked_sub(1).context("first revision")?)?,
            )
        };
        let ids = mirror.sync(bound.as_deref(), prior.as_ref(), |read, path, data| {
            self.board(read, path, data)
        })?;
        if bound.is_none() {
            self.store.save_modules(r, parent, &ids)?;
        }
        Ok(())
    }

    pub(super) fn verify_modules(&mut self, r: &Run, parent: &str) -> Result<Vec<String>> {
        let h = self.h.clone();
        let mirror = Mirror {
            run: r,
            project: &h.project,
            owner: &h.coordinator,
            parent,
        };
        let ids = self
            .store
            .module_ids(r, parent)?
            .context("missing signed child IDs")?;
        mirror.sync(Some(&ids), None, |read, path, data| {
            ensure!(read && data.is_none(), "module checks cannot mutate tasks");
            self.board(true, path, None)
        })
    }
}
