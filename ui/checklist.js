// Manual review outcomes and automated evidence are recorded separately.
let sheet = null,
  groupName = null,
  disposition = "",
  groupInfo = false;
const colors = { 已核验: "green", 未通过: "red", 受阻: "orange", 待核验: "" };
const currentEdit = (id) =>
  sheet.edits[id]?.[0] || { version: 0, note: "", result: id.startsWith("info-") ? "" : "待核验" };
const projectLinks = (project, matrix = true) =>
  sheet.links.filter((link) => link.project === project && link.matrix === matrix);
const matchRollback = (project) => {
  const items = projectLinks(project),
    primary = items.find((x) => x.kind === "delivery"),
    back = items.find((x) => x.kind === "rollback");
  return Boolean(
    primary?.verified_index &&
    back?.verified_index &&
    back.sha === primary.sha &&
    back.tag === primary.tag &&
    back.report.rollback?.image === primary.report.image,
  );
};
function worksheet() {
  if (!sheet) return '<div class="panel slab">暂时无法读取验收清单，请刷新重试。</div>';
  const items = sheet.items;
  const groups = [...new Set(items.map((item) => item.group))];
  if (!groups.includes(groupName)) groupName = groups[0];
  const projects = groups.filter((g) => g.startsWith("DEMO-"));
  const count = (rows, status) => rows.filter((x) => currentEdit(x.id).result === status).length;
  const countDone = (rows) => count(rows, "已核验");
  const active = items.filter((t) => t.group === groupName);
  const linked = sheet.links.filter((item) => item.matrix && item.kind === "delivery" && item.verified_index);
  const subset = active.filter((row) => !disposition || currentEdit(row.id).result === disposition);
  const lab = sheet.mode === "rehearsal";
  const nav = groups
    .map((g) => {
      const rows = items.filter((t) => t.group === g),
        done = countDone(rows);
      return `<button class="check-section ${!groupInfo && g === groupName ? "current" : ""}" data-section="${esc(g)}"><span>${esc(g)}</span><small>${done} / ${rows.length}</small></button>`;
    })
    .join("");
  const links = [...projectLinks(groupName), ...projectLinks(groupName, false)];
  const selected = model.projects.find((p) => p.id === groupName);
  const results = sheet.results
    .map(
      (s) =>
        `<option ${disposition === s ? "selected" : ""} value="${s}">${s} · ${count(active, s)}</option>`,
    )
    .join("");
  const panel = groupInfo
    ? `<h2>批次资料</h2><p>记录环境、版本与交接依据。请勿填写口令、访问令牌或私钥。</p>${sheet.fields.map((label, i) => checkRow("info-" + i, label, i + 1)).join("")}`
    : `<div class="between check-head"><div><h2>${esc(groupName)}${selected ? " · " + esc(selected.title) : ""}</h2>
 <p>本组 ${active.length} 项　·　人工已核验 ${countDone(active)} 项</p></div>
 <select id="disposition" aria-label="按核验结果筛选"><option value="">全部结果</option>${results}</select></div>
 ${
   links.length
     ? `<div class="check-links">${links
         .map(
           (link) => `<div data-source="${link.matrix ? "room" : "local"}"><b>${link.matrix ? "房间" : "本机"} · ${link.kind === "delivery" ? "项目交付" : "回退复验"}</b>
 <span>${!link.matrix ? tag("无房间回写，不计入统计") : link.verified_index ? tag("签名索引已读回", "green") : tag("待核对附件", "orange")}</span>
 <code>${esc(link.tag)} · ${short(link.sha, 9)}</code><a class="under" href="/?view=audit&amp;run=${encodeURIComponent(link.id)}">查看证据 ${icon("arrow")}</a></div>`,
         )
         .join("")}</div>`
     : ""
 }
 ${subset.map((t) => checkRow(t.id, t.name, active.indexOf(t) + 1, t)).join("") || '<p class="blank">此分组没有符合筛选条件的条目。</p>'}`;
  return `<div class="metrics">
 ${metric("已读回签名索引", linked.length + " / " + projects.length, lab ? "按房间演练交付批次" : "按房间交付批次", "seal", "blue")}
 ${metric(
   "黑盒检查",
   linked.reduce((sum, t) => sum + t.report.blackbox, 0),
   "只计房间交付批次",
   "list",
   "green",
 )}
 ${metric("回退已匹配", projects.filter(matchRollback).length + " / " + projects.length, "版本、提交与镜像一致", "time", "violet")}
 ${metric("人工已核验", countDone(items) + " / " + items.length, `受阻 ${count(items, "受阻")}　未通过 ${count(items, "未通过")}`, "check", "orange")}</div>
 <div class="check-grid"><aside class="panel check-nav"><h3>按验收环节查看</h3>${nav}<button class="check-section info-link ${groupInfo ? "current" : ""}" data-section="info">${icon("file")} 批次资料</button>
 <a class="check-section" href="https://hagency-org.github.io/gitfab-platform/?view=ael&amp;lang=zh" target="_blank" rel="noopener noreferrer">
 ${icon("seal")} 参考项目 AEL 保障 ${icon("arrow")}</a></aside>
 <section class="panel slab check-body">${panel}</section></div>`;
}
function checkRow(id, title, num, task) {
  const row = currentEdit(id);
  return `<div class="check-line"><code class="num">${String(num).padStart(2, "0")}</code>
 <div><div class="row"><b>${esc(title)}</b> ${task?.reference ? tag(task.reference) : ""}</div>
 ${task ? `<p>${esc(task.step)}</p><small class="proof">核验材料　${esc(task.proof)}</small>` : ""}
 ${row.note ? `<div class="check-note">${esc(row.note)}</div>` : task ? "" : "<p>待填写</p>"}
 </div><div>${task ? tag(row.result, colors[row.result]) : ""}${model.showcase ? "" : `<button class="btn flat" data-annotate="${esc(id)}">${row.version ? "记录 · " + row.version : "填写记录"}</button>`}</div></div>`;
}
function editCheck(id) {
  const task = sheet.items.find((t) => t.id === id);
  const row = currentEdit(id);
  const prev = sheet.edits[id] || [];
  const keyId = crypto.randomUUID();
  const title = task?.name || sheet.fields[Number(id.slice(5))];
  const edit = !!key();
  dialog(
    title,
    `${task ? `<p>${esc(task.step)}</p><label>本次核验结果<select name="result" ${edit ? "" : "disabled"}>${sheet.results.map((s) => `<option ${row.result === s ? "selected" : ""}>${esc(s)}</option>`).join("")}</select></label>` : ""}
 <label>${task ? "证据位置与记录" : "批次资料"}<textarea rows="5" name="note" maxlength="1100" ${edit ? "" : "readonly"}>${esc(row.note)}</textarea></label>
 <p>${edit ? "保存后保留历史版本。请勿填写密码或密钥。" : "当前为只读，操作员登录后可填写。"}</p>
 ${prev.length ? `<details><summary>查看 ${prev.length} 次记录</summary>${prev.map((e) => `<p>v${e.version} · ${new Date(e.recorded).toLocaleString("zh-CN")}　${esc(e.result)}<br>${esc(e.note)}</p>`).join("")}</details>` : ""}`,
    edit ? "保存记录" : "关闭",
    async (fields) => {
      if (!edit) return;
      await api("/api/acceptance", {
        item: id,
        version: row.version,
        key: keyId,
        result: fields.get("result") || "",
        note: fields.get("note").trim(),
      });
      toast("已保存本次记录");
    },
  );
}
function evidenceNote(t) {
  if (!t.group.startsWith("DEMO-")) return "";
  const links = projectLinks(t.group);
  if (!links.length) return projectLinks(t.group, false).length ? "仅有本机演练，暂无房间交付记录。" : "";
  const main = links.find((l) => l.kind === "delivery");
  const back = links.find((l) => l.kind === "rollback");
  const run = main || back;
  const lab = sheet.mode === "rehearsal";
  const limitations = lab ? "隔离演练。未使用真实 PR 或独立模型。" : "正式结论须人工记录。";
  return `${limitations} 任务 ${run.id}。${run.verified_index ? `看板 ${run.report.board_id}，黑盒 ${run.report.blackbox} 项。` : "待核对索引。"}${back ? " 回退 " + back.id + "。" : ""}`;
}
async function downloadSheet() {
  sheet = await api("/api/acceptance");
  const lab = sheet.mode === "rehearsal";
  const fallback = [
    lab ? "本机隔离演练 · 未签收" : "验收准备 · 待确认",
    "",
    model.space || model.room ? (model.space || model.room) + " · " + model.owner : "",
    "",
    ...["01", "02", "03", "04", "05"].map((n) => {
      const m = projectLinks("DEMO-" + n).find((x) => x.kind === "delivery");
      return m ? `${lab ? "本地 Git" : m.backend} · ${m.repo} · ${m.id}` : "";
    }),
    "",
  ];
  const snapshot = {
    format: sheet.format,
    updated: new Date().toISOString(),
    mode: sheet.mode,
    info: sheet.fields.map((label, i) => ({
      label,
      value: currentEdit("info-" + i).note || fallback[i] || "",
    })),
    items: sheet.items.map((t) => ({
      ...t,
      result: currentEdit(t.id).result,
      note: [currentEdit(t.id).note, evidenceNote(t)].filter(Boolean).join("\n"),
    })),
    history: sheet.edits,
    links: sheet.links,
  };
  const blob = new Blob([JSON.stringify(snapshot, null, 2) + "\n"], { type: "application/json" });
  const anchor = document.createElement("a");
  anchor.href = URL.createObjectURL(blob);
  anchor.download = "GitFab-" + sheet.mode + "-" + snapshot.updated.slice(0, 10) + ".json";
  document.body.appendChild(anchor);
  anchor.click();
  anchor.remove();
  setTimeout(() => URL.revokeObjectURL(anchor.href), 1000);
}
