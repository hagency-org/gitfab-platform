"use strict";
const $ = (id) => document.getElementById(id);
const esc = (value) =>
  String(value ?? "").replace(
    /[&<>"']/g,
    (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c],
  );
const icons = {
  plus: "M12 4v16M4 12h16",
  copy: "M9 9h11v12H9zM15 6V3H4v12h2",
  arrow: "M5 19 19 5M6 5h13v13",
  check: "m5 12 4 4 10-10",
  branch:
    "M6 4v11M6 16q12 0 12-7M8.5 18a2.5 2.5 0 1 1-5 0 2.5 2.5 0 1 1 5 0M20.5 6a2.5 2.5 0 1 1-5 0 2.5 2.5 0 1 1 5 0",
  bolt: "m14 2-11 12h8l-1 8 11-13h-8z",
  list: "M8 5h13M8 12h13M8 19h13M3 5h.2M3 12h.2M3 19h.2",
  cube: "m12 2 9 5v10l-9 5-9-5V7zM3 7l9 5 9-5m-9 5v10",
  time: "M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0M12 6v6l4 2",
  seal: "M12 2 3 6v6c0 6 9 10 9 10s9-4 9-10V6zM8 12l3 3 5-6",
  down: "M12 3v13m-5-5 5 5 5-5M4 17v4h16v-4",
  chart: "M4 4v16h17M9 15v-4m5 4V5m5 10V8",
  screen: "M2 4h20v13H2zM9 21h6m-3-4v4",
  file: "M5 3h9l5 5v13H5zM14 3v6h5M9 13h6M9 17h4",
  full: "M3 9V3h6m6 0h6v6M3 15v6h6m6 0h6v-6",
};
const icon = (k) =>
  `<svg class="ico" viewBox="0 0 24 24" aria-hidden="true"><path d="${icons[k]}"/></svg>`;
const short = (v, n = 10) => (v ? esc(v.slice(0, n) + (v.length > n ? "…" : "")) : "—");
const time = (v) => new Date(v).toLocaleTimeString("zh-CN", { hour12: false });
const when = (v) =>
  new Date(v).toLocaleString("zh-CN", {
    hour12: false,
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
  });
const labels = {
  awaiting_spec: "等待确认",
  needs_revision: "等待修改",
  queued: "待执行",
  executing: "实现与测试",
  review_ready: "待审查",
  reviewing: "独立审查",
  release_ready: "待发布",
  releasing: "构建发布",
  deploy_ready: "待部署",
  deploying: "部署探活",
  reporting: "待回写",
  complete: "已交付",
  ui_reviewed: "UI 待人工验证",
  manual: "人工介入",
  failed: "已失败",
  rollback_ready: "待回退",
  rolling_back: "回退验证",
  rolled_back: "已回退",
  restore_ready: "待重新上线",
  restoring: "重新上线并探活",
};
const actions = {
  task_created: "任务创建",
  spec_approved: "Spec 确认与拆解",
  spec_denied: "退回 Spec",
  spec_revised: "修订 Spec",
  execute: "分派实现与测试",
  execution_result: "记录执行结果",
  review: "开始独立审查",
  reviewer_verdict: "提交审查结论",
  release: "生成工件",
  release_issued: "版本发布",
  deploy: "部署与探活",
  deployed: "部署成功",
  readback_verified: "结果核对完成",
  interrupted: "执行中断",
  manual_resume: "人工恢复",
  closed: "关闭任务",
  rollback_requested: "申请回退",
  rollback: "开始回退",
  rollback_verified: "回退验证完成",
  restore_requested: "申请重新上线",
  restore: "恢复原部署",
  restore_verified: "重新上线验证完成",
};
const stateClass = (stage) =>
  ({
    complete: "green",
    manual: "red",
    failed: "red",
    needs_revision: "orange",
    awaiting_spec: "orange",
    rolled_back: "violet",
  })[stage] || "blue";
const tag = (label, tone = "") => `<span class="badge ${tone}">${esc(label)}</span>`;
const stages = ["需求", "Spec", "执行与测试", "审查", "发布", "部署", "回写"];
const step = (stage) =>
  ({
    awaiting_spec: 1,
    needs_revision: 1,
    queued: 2,
    executing: 2,
    review_ready: 3,
    reviewing: 3,
    release_ready: 4,
    releasing: 4,
    deploy_ready: 5,
    deploying: 5,
    reporting: 6,
    complete: 7,
    ui_reviewed: 4,
    rollback_ready: 5,
    rolling_back: 5,
    restore_ready: 5,
    restoring: 5,
    rolled_back: 7,
  })[stage] ?? 1;
let model = null,
  evidence = null,
  tab = "summary",
  filter = "all",
  busy = false,
  revision = null,
  toastTimer,
  seq = 0,
  online = false;
const url = new URL(location.href);
let current = url.searchParams.get("run") || "";
let follow = !current,
  searchParams = {},
  findings = null;
let view = ["agents", "monitor", "audit", "acceptance"].includes(url.searchParams.get("view"))
  ? url.searchParams.get("view")
  : "studio";
let projectFilter = view === "studio" ? url.searchParams.get("project") || "" : "";
const key = () => sessionStorage.getItem("gitfab-operator");
function toast(s) {
  $("toast").textContent = s;
  $("toast").classList.add("on");
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => $("toast").classList.remove("on"), 3800);
}
function nav() {
  url.search = "";
  if (view === "studio" && projectFilter) url.searchParams.set("project", projectFilter);
  if (view === "agents" && briefId) url.searchParams.set("order", briefId);
  if (current && !follow && view !== "agents") url.searchParams.set("run", current);
  if (view !== "studio") url.searchParams.set("view", view);
  history.replaceState(null, "", url);
}
async function api(path, data, token = key()) {
  const reply = await fetch(path, {
    cache: "no-store",
    ...(data
      ? {
          method: "POST",
          headers: { "Content-Type": "application/json", Authorization: "Bearer " + (token || "") },
          body: JSON.stringify(data),
        }
      : {}),
  });
  if (reply.status === 403) {
    sessionStorage.removeItem("gitfab-operator");
    throw Error("操作凭据无效或已过期");
  }
  if (!reply.ok) throw Error("请求未生效，请核对输入或刷新任务状态");
  return reply.json();
}
const btn = (action, label, cls = "", ic) =>
  `<button type="button" class="btn ${cls}" data-action="${action}">${ic ? icon(ic) : ""}${esc(label)}</button>`;
const metric = (title, value, hint, ic, tone) =>
  `<div class="panel metric"><div class="glyph ${tone}">${icon(ic)}</div><div><small>${title}</small><b>${esc(value)}</b><span>${esc(hint)}</span></div></div>`;
const kv = (k, v) => `<div class="kv"><small>${esc(k)}</small><div>${v}</div></div>`;
function chip(stage) {
  return tag(labels[stage], stateClass(stage));
}
function freshLink(url, label) {
  try {
    const l = new URL(url);
    if (!["https:", "http:"].includes(l.protocol) || l.username || l.password) return "—";
    return `<a target="_blank" rel="noopener noreferrer" href="${esc(l.href)}">${esc(label)} ${icon("arrow")}</a>`;
  } catch {
    return "—";
  }
}
function stagesUI(r) {
  const now = step(
    r.retry
      ? {
          execute: "executing",
          review: "reviewing",
          release: "releasing",
          deploy: "deploying",
          rollback: "rolling_back",
          restore: "restoring",
        }[r.retry]
      : r.stage,
  );
  const steps = r.order?.ui ? ["需求","Spec","提交提案","审查","待人工验证"] : stages;
  return `<div class="stages${r.order?.ui ? " proposal-steps" : ""}">${steps.map((s, i) => `<div class="step ${i < now ? "done" : i === now ? "focus" : ""}"><div><span>${i < now ? icon("check") : i + 1}</span></div>${s}</div>`).join("")}</div>`;
}
function sampleAccess() {
  return model?.showcase && key() === "gitfab-tailnet-demo-session";
}
function roleLabel() {
  $("role").disabled = sampleAccess();
  if (sampleAccess()) {
    $("role").textContent = "演练 · 可试用";
    return;
  }
  $("role").textContent = key() ? "操作员 · 退出" : "只读 · 登录";
}
function status() {
  if (model.showcase)
    return '<div class="row chips"><span class="live">演练回执 · 只读</span><span class="live off">未连接派工</span></div>';
  const m = model.matrix;
  return `<div class="row chips"><span class="live ${online ? "" : "off"}">${online ? "实时更新" : "轮询中"}</span><span class="live ${m === "ready" ? "" : "off"}">${m === "ready" ? "Hagency 已连接" : m === "connecting" ? "Hagency 连接中" : m ? "Hagency 暂不可用" : "未接入房间"}</span><span class="live ${model.worker === "ready" ? "" : "off"}">Supervisor</span></div>`;
}
function headline() {
  document.body.classList.toggle("dark", view === "monitor");
  document
    .querySelectorAll("nav button")
    .forEach((b) => b.classList.toggle("active", b.dataset.view === view));
  roleLabel();
  const lab = model.mode === "rehearsal";
  const title = {
    studio: "任务工作台",
    agents: "Agent 与派工",
    monitor: "交付监控",
    audit: "证据与账本",
    acceptance: "验收清单",
  }[view];
  let controls =
    view === "agents" ? btn("back-studio","返回工作台")
    : view === "acceptance"
      ? btn("export-sheet", "导出工作表", "primary", "down")
      : view === "studio"
        ? model.showcase ? btn("applications", "演示应用", "primary", "screen")
          : btn("create", lab ? "发起演练" : model.ui_only ? "准备 UI 需求" : "发起需求", "primary", "plus")
        : view === "monitor"
          ? btn("follow", follow ? "跟随最新 · 开" : "跟随最新 · 关", follow ? "toggled" : "") +
            btn("full", "全屏", "", "full")
          : btn("verify", "重新核验", "primary", "seal");
  const sub =
    view === "agents"
      ? productionProject() ? "选择业务项目，核对基线和提案，再从 Hagency 工作空间发起需求。" : model.space ? "一个 Space 共用一支队伍。选择项目，在 Hagency 发起 UI 需求。" : "核对项目房间的执行队伍，按顺序准备五个项目的界面需求。"
    : model.showcase
      ? model.native_demo
        ? `五个应用在 mini 原生运行。回执为历史演练记录。${sampleAccess() ? "可直接试用样例。" : "登录后可试用样例。"}`
        : sampleAccess() ? "演练回执只读，可直接试用应用和临时清单。" : "只读查看演练记录。登录后可测试应用，操作临时清单。"
    : view === "acceptance"
      ? lab
        ? "隔离演练 · 示例验收清单自动关联运行证据，核验结论由操作员填写。"
        : "示例验收清单自动关联运行证据，正式核验结论由操作员填写。"
      : lab
        ? "使用本地 Git、参考实现和规则审查。真实平台与模型验收另计。"
        : model.ui_only
          ? model.space ? "接收所选 Space 内的 UI 需求。提案经独立审查后，仍需人工合入并验证。" : "仅接收房间里的 UI 需求。提案通过独立审查后，仍需人工合入并验证。"
          : "仅处理已授权会话与已配置的目标仓库。";
  $("headline").innerHTML =
    `<div class="title"><div><div class="kicker">GITFAB　/　${view.toUpperCase()}</div><h1>${title}</h1><p>${sub}</p></div><div class="tools">${status()}${controls}</div></div>`;
}
function summary() {
  const rows = model.runs;
  const done = rows.filter((r) => r.stage === "complete" && !r.pending);
  const wait = rows.filter(waitingForHuman).length;
  const projects = new Set(done.map((r) => r.project));
  return `<div class="metrics">${
    metric("任务总数", rows.length, model.projects.length + " 个已配置项目", "list", "blue") +
    metric("等待处理", wait, "确认、修改、验证或人工介入", "time", "orange") +
    metric("当前已交付", done.length, projects.size + " 个项目有完成记录", "cube", "green") +
    metric(
      "Open Token",
      rows.reduce((a, b) => a + b.tokens, 0),
      "累计演示计量单位",
      "bolt",
      "violet",
    )
  }</div>`;
}
function projectPicker() {
  const counts = new Map();
  for (const r of model.runs) counts.set(r.project, (counts.get(r.project) || 0) + 1);
  const option = (id, title, count) =>
    `<button type="button" data-project="${esc(id)}" aria-pressed="${id === projectFilter}">
      <span><code>${esc(id || "全部项目")}</code><small>${count} 条任务</small></span>
      <b>${esc(title)}</b></button>`;
  return `<div class="project-picker panel" role="group" aria-label="按项目查看任务">
    ${option("", model.projects.length + " 个项目", model.runs.length)}
    ${model.projects.map((p) => option(p.id, p.title, counts.get(p.id) || 0)).join("")}
  </div>`;
}
function studioRows(data) {
  return data.runs.filter((r) => {
    if (projectFilter && r.project !== projectFilter) return false;
    if (filter === "waiting") return waitingForHuman(r);
    return filter === "all" || filter === r.stage;
  });
}
function selectRun(id) {
  current = id || "";
  follow = !current;
  searchParams = {};
  findings = null;
  revision = null;
  tab = "summary";
  nav();
}
function runlist(list) {
  return `<aside class="panel queue"><div class="between"><h3>任务列表</h3><select id="filter" aria-label="筛选任务">${[
    ["all", "全部状态"],
    ["waiting", "等待处理"],
    ["complete", "已交付"],
    ["failed", "已失败"],
    ["rolled_back", "已回退"],
  ]
    .map(([s, t]) => `<option value="${s}" ${s === filter ? "selected" : ""}>${t}</option>`)
    .join("")}</select></div>
 <div id="items">${list.map((r) => `<button data-run="${r.id}" class="ticket ${r.id === current ? "active" : ""}"><div class="between"><code>${esc(r.project)}</code>${r.pending ? tag("待同步", "orange") : chip(r.stage)}</div><b>${esc(orderTitle(r))}</b><p>${esc(r.input)}</p><div class="between muted"><code>${r.id.slice(-8)}</code><time>${when(r.updated)}</time></div></button>`).join("") || '<p class="blank">暂无匹配任务</p>'}</div></aside>`;
}
function studio() {
  const rows = studioRows(model);
  const project = model.projects.find((p) => p.id === projectFilter);
  const empty =
    filter !== "all"
      ? "当前状态没有匹配任务，请切换到全部状态。"
      : project
        ? `${esc(project.title)} 暂无任务，可以发起第一条需求。`
        : "选择一个项目，发起第一条需求。";
  const body = rows.length ? detail(model.selected) : `<div class="panel blank">${empty}</div>`;
  return summary() + projectPicker() + `<div class="studio">${runlist(rows)}${body}</div>`;
}
function runHeader(s) {
  const r = s.run;
  return `<div class="between"><div class="row"><code class="small">${esc(r.project.id)}</code>${chip(r.stage)}${s.pending ? tag("待同步 " + s.pending, "orange") : ""}${revision ? tag("历史回放 · v" + revision, "blue") : ""}</div><div class="row">${revision ? btn("now", "回到最新") : btn("copy", "复制链接", "flat", "copy") + runtimeButton(r)}</div></div>
 <h2>${esc(orderTitle(r))}</h2><div class="meta">${icon("branch")}<code>${r.id}</code> · ${esc(r.input.matrix ? model.space ? "Hagency Space" : "Hagency 房间" : "本机演练")} · ${when(r.updated_ms)} · 返工 ${r.round}/2</div>
 ${stagesUI(r)}
 ${s.last_error ? `<div class="alert">回写待重试　${esc(s.last_error)}</div>` : ""}
 ${r.reason ? `<div class="alert">处理说明　${esc(r.reason)}</div>` : ""}`;
}
function controls(s) {
  if (revision) return "";
  const r = s.run;
  if (model.showcase) return ["complete","rolled_back"].includes(r.stage)
    ? `<div class="controls">${btn("audit","查看证据","","seal")}</div>` : "";
  const actions = [];
  if (["awaiting_spec", "needs_revision"].includes(r.stage)) {
    actions.push(btn("edit", "修改 Spec"));
    if (r.stage === "awaiting_spec" && !r.input.matrix) {
      actions.push(btn("deny", "退回修改"), btn("approve", "确认并执行", "primary", "check"));
    }
  }
  if (r.stage === "manual") {
    if (r.retry) actions.push(btn("recover", "人工恢复", "primary"));
    actions.push(btn("fail", "关闭任务"));
  }
  const matrixSwitch = r.input.matrix && r.project.production && !r.restored &&
    ((r.stage === "complete" && r.deployment?.previous) || r.stage === "rolled_back");
  if (!matrixSwitch && !r.restored && r.stage === "complete" && r.deployment?.previous)
    actions.push(btn("rollback", "回退上一版本"));
  if (!matrixSwitch && r.stage === "rolled_back") actions.push(btn("restore", "重新上线已审版本"));
  if (r.stage === "complete" || r.stage === "rolled_back")
    actions.push(btn("audit", "查看证据", "primary", "seal"));
  let tip = matrixSwitch
      ? `请等验签附件写入看板后，由原需求人在 Hagency 回复最后一张部署结果卡，输入「${r.stage === "rolled_back" ? "确认重新上线" : "确认回退"} ${esc(r.id)} v${r.version}」。`
      : r.stage === "awaiting_spec" && r.input.matrix
      ? "请指定确认人在 Hagency 原房间处理审批卡。"
      : r.stage === "needs_revision"
        ? "请修改 Spec，新版本需要重新确认。"
        : r.stage === "manual"
          ? "请先核对远端实际结果，避免重复发布。"
          : "";
  return actions.length
    ? `<div class="controls">${tip ? `<p>${tip}</p>` : ""}<div class="row">${actions.join("")}</div></div>`
    : "";
}
function overview(s) {
  const r = s.run,
    b = r.build,
    d = r.restored || r.rollback || r.deployment;
  const lab = r.mode === "rehearsal";
  return `<div class="summary"><h3>原始需求</h3><p class="request">${esc(r.input.request)}</p>
 ${kv("提交人", esc(r.input.sender))}${kv("看板任务", esc(s.board_id || (r.input.matrix ? "待同步" : "仅本机")))}
 ${kv("Spec 版本", `v${r.spec.revision}　${r.spec.approved_by ? "已确认 " + esc(r.spec.approved_by) : "待确认"}`)}
 ${teamSummary(r)}
 ${checksSummary(r)}
 ${kv("任务拆解", r.modules.length ? r.modules.map((x) => tag(lab && x === "独立审查" ? "规则审查" : x)).join(" ") : "确认 Spec 后生成")}
 ${r.order?.ui ? orderSummary(r) : kv("仓库", esc(r.project.repo) + "　" + tag(lab ? "本地 Git" : r.project.backend, "blue"))}
 ${b && !r.order?.ui ? kv("代码与测试", freshLink(b.commit_url, b.sha.slice(0, 10)) + "　" + freshLink(b.pr, lab ? "分支差异" : "PR") + "　" + freshLink(b.report, b.tests_passed ? "测试通过" : "测试失败")) : ""}
 ${b && !lab && !r.order?.ui ? kv("平台检查", esc({ none: "未配置", success: "通过", pending: "等待中", failure: "失败" }[b.checks] || b.checks) + " · 审查 " + esc(b.platform_review)) : ""}
 ${r.review?.agent && !r.order ? kv("审查模型", esc(r.review.agent.model)) : ""}
 ${r.review ? kv(lab ? "规则审查" : r.order && !r.review.agent ? "自动拦截" : "独立审查", tag(reviewStatus(r), r.review.verdict === "approve" ? "green" : "orange") + " " + esc(r.review.reason)) : ""}
 ${r.release ? kv(r.rollback && !r.restored ? "回退前版本" : "Release", freshLink(r.release.url, r.release.tag)) : ""}
 ${
   d
     ? kv(
         r.restored ? "重新上线版本" : r.rollback ? "回退到版本" : model.native_demo ? "历史容器回执" : "容器回执",
         tag(d.healthy ? "探活通过" : "失败", d.healthy ? "green" : "red") +
           " " +
           esc(d.tag) +
           " · " +
           short(d.sha),
       ) + kv("镜像摘要", `<code>${esc(d.image_ref)}</code>`)
     : ""
 }
 </div>`;
}
function timeline(s, limit = 0) {
  return `<div class="timeline">${s.events
    .slice(limit ? -limit : 0)
    .reverse()
    .map(
      (e) =>
        `<button data-revision="${e.revision}" title="回放该时刻"><time>${time(e.at)}</time><span class="dot ${e.status}"></span><b>${esc(actions[e.action] || e.action)}</b><small>${esc(e.actor)}</small><code>+${e.delta}</code></button>`,
    )
    .join("")}</div>`;
}
function detail(s) {
  if (!s) return `<div class="panel blank">选择一个演示项目，发起第一条需求。</div>`;
  const r = s.run;
  return `<article class="panel detail">${runHeader(s)}<div class="tabs">${[
    ["summary", "交付详情"],
    ["spec", "Spec v" + r.spec.revision],
    ["history", "历史与回放 · " + s.events.length],
  ]
    .map(([k, t]) => `<button class="${k === tab ? "active" : ""}" data-tab="${k}">${t}</button>`)
    .join("")}</div>
 ${tab === "history" ? timeline(s) : tab === "spec" ? `<pre>${esc(r.spec.body)}</pre>${kv("内容摘要", `<code>${esc(r.spec.digest)}</code>`)}${kv("确认事件", esc(r.spec.approval_event || "待确认"))}` : overview(s)}
 ${controls(s)}</article>`;
}
function selectTask() {
  return `<select id="switch" aria-label="选择任务">${model.runs.map((r) => `<option value="${r.id}" ${current === r.id ? "selected" : ""}>${esc(r.project)} · ${r.id.slice(-8)} · ${esc(r.status)}</option>`).join("")}</select>`;
}
function monitor(s) {
  if (!s) return detail(null);
  const r = s.run,
    d = r.restored || r.rollback || r.deployment;
  const agents = [
    ["Coordinator", model.coordinator || "房间接入", model.matrix === "ready" ? "已连接" : "未接入"],
    ["Supervisor", "任务编排", r.stage === "manual" ? "暂停" : ["ui_reviewed","complete","rolled_back"].includes(r.stage) ? "已结束" : "运行中"],
    [
      r.mode === "rehearsal" ? "Fixture" : "Implementer",
      r.order?.agents.implementer || "实现与测试",
      r.stage === "executing" ? "执行中" : r.build ? "已执行" : "等待",
    ],
    [
      r.mode === "rehearsal" ? "Rules" : "Reviewer",
      r.order?.agents.reviewer || (r.mode === "rehearsal" ? "规则审查" : "独立审查"),
      r.stage === "reviewing" ? "审查中" : reviewStatus(r),
    ],
    r.order?.ui ? ["agent-spec", "界面提案 · 2.0", milestoneStatus()] : model.native_demo ? ["macOS", "mini 原生应用", "可探活"] : ["Linux Runner", "容器部署", d ? "已记录回执" : r.stage === "deploying" ? "部署中" : "等待"],
  ];
  let sum = 0;
  const totals = s.events.map((e) => (sum += e.delta));
  const max = Math.max(...totals, 1);
  const points = totals.map((x, i) => [
    10 + (i * 400) / Math.max(1, totals.length - 1),
    96 - (x * 80) / max,
  ]);
  return `<div class="panel detail focusbox"><div class="between"><div class="row">${selectTask()}${chip(r.stage)}${revision ? btn("now", "回到最新") : ""}</div><small>${revision ? "回放 v" + revision : "更新于 " + time(model.now)}</small></div>
 <h2>${esc(orderTitle(r))}</h2>${stagesUI(r)}</div>
 <div class="monitor"><div class="panel slab"><h3>执行队伍</h3>${agents.map(([name, role, state]) => `<div class="agent"><span>${name[0]}</span><div><b>${esc(name)}</b><small>${esc(role)}</small></div>${tag(state, ["已连接","已结束","已执行","通过","自动检查通过","已记录回执"].includes(state) ? "green" : ["暂停","退回","检查未通过","证据待核对"].includes(state) ? "orange" : "")}</div>`).join("")}</div>
 <div class="panel slab"><div class="between"><h3>签名事件</h3>${tag(s.events.filter((e) => e.key_event).length + " 个关键事件", "blue")}</div>${timeline(s, 7)}</div>
 <div class="panel slab"><div class="between"><h3>Open Token</h3><strong>${r.tokens}</strong></div><svg class="chart" viewBox="0 0 420 110" role="img" aria-label="演示计量累计曲线"><path d="M10 16H410M10 56H410M10 96H410" stroke="#364356" stroke-dasharray="4 6"/><polyline points="${points.map((p) => p.join(",")).join(" ")}" stroke="#ff8658" stroke-width="3.5" fill="none"/>${points.map(([x, y]) => `<circle cx="${x}" cy="${y}" r="4" fill="#ff8658"/>`).join("")}</svg>
 <div class="between"><h3>${r.order?.ui ? "界面提案" : model.native_demo ? "历史部署回执" : "部署回执"}</h3>${runtimeButton(r)}</div>${d ? kv("版本", esc(d.tag)) + kv("提交", short(d.sha, 13)) + kv("部署时探活", d.healthy ? tag("已通过", "green") : tag("失败", "red")) : r.order?.ui ? orderSummary(r) : `<p class="blank">等待部署</p>`}</div></div>
 <div class="projects">${model.projects
   .map((p) => {
     const task = model.runs.find((t) => t.project === p.id);
     return `<button class="panel" ${task ? 'data-run="' + task.id + '"' : "disabled"}><small>${p.id}</small><b>${esc(p.title)}</b>${task ? chip(task.stage) : tag("未运行")}</button>`;
   })
   .join("")}</div>`;
}
function artifact(name, download = false) {
  return (
    "/api/artifact?" +
    new URLSearchParams({ run: current, name, ...(download ? { download: "1" } : {}) })
  );
}
function audit(s) {
  if (!s) return detail(null);
  const r = s.run;
  if (!evidence)
    return `<div class="panel slab">${selectTask()}<p class="blank">证据核验未通过，检查服务日志。</p></div>`;
  const l = evidence.ledger;
  const signed = s.events.filter((e) => e.key_event);
  const obs = evidence.observation;
  const env = evidence.provenance;
  const pinned = evidence.handoff?.index?.revision;
  const where = `/api/bundle?run=${encodeURIComponent(r.id)}${pinned ? "&amp;revision=" + pinned : ""}`;
  const sources = env
    ? `<h3 class="divide">构建与验证</h3>
 ${kv("执行引擎", esc(env.engine || "未记录"))}
 ${kv("测试镜像", esc(env.image_platform || "未记录"))}
 ${kv("Rust", esc(env.rustc || "未记录"))}
 ${kv("测试命令", `<code>${esc(env.command || "未记录")}</code>`)}
 ${env.cargo_packages ? kv("Rust 清单", `${env.cargo_packages} 个包 · ${env.dependencies} 条依赖关系`) : ""}
 ${env.unknown?.length ? kv("许可未声明", esc(env.unknown.join("、"))) : ""}
 ${r.mode === "rehearsal" ? "<p>使用本地 Git 与测试身份。Token 为演示计量单位。</p>" : ""}`
    : "";
  const refs = obs
    ? `<p>独立成员已核对 ${obs.events.length} 对消息与看板评论，审批绑定 Spec v${r.spec.revision}。</p>`
    : "";
  const selector = (field, label, options) =>
    `<label>${label}<select id="search-${field}"><option value="">全部</option>${Object.keys(options)
      .map(
        (x) =>
          `<option value="${esc(x)}" ${searchParams[field] === x ? "selected" : ""}>${esc(x)}</option>`,
      )
      .join("")}</select></label>`;
  const download = evidence.bundle?.ok
    ? `<div class="verified"><div class="between"><b>${icon("seal")} 交付文件核验通过</b>${tag(evidence.bundle.blackbox + " 项黑盒测试", "green")}</div>
 <p>已核对签名事件、测试镜像、SBOM、部署回执及账本。${r.mode === "rehearsal" ? "本次为隔离演练。" : ""}</p>
 ${r.input.matrix ? `<p>${evidence.handoff ? `Hagency 已读回签名附件 <code>${esc(evidence.handoff.attachment)}</code>` : "等待 Hagency 读回证据索引"}</p>` : ""}
 ${refs}
 <div class="row"><a class="btn primary" href="${where}" download>${icon("down")} 下载签名证据包</a>
 ${pinned ? `<a class="btn" href="${artifact("handoff.json", true)}" download>附件索引</a>` : ""}
 ${obs ? `<a class="btn" href="${artifact("matrix-anchors.json", true)}" download>房间记录</a>` : ""}</div></div>`
    : evidence.bundle?.ok === false
      ? '<div class="alert">交付文件核验失败。请检查测试镜像、部署回执及签名，当前记录不能导出为合格证据。</div>'
      : '<p class="request">任务完成并同步后可下载整套证据。</p>';
  const files = ["events.jsonl", "context.jsonl", "workshop.pub", "runner.pub", ...evidence.files];
  return `<div class="panel slab"><div class="between"><div class="row">${selectTask()}${tag("事件验签通过", "green")}${tag(evidence.git_synced ? "Git 记忆已同步" : "Git 待同步", evidence.git_synced ? "green" : "orange")}</div><small>${evidence.event_count} 条记录 · ${r.id}</small></div></div>
 <div class="audit"><div class="panel slab"><div class="between"><h3>关键签名</h3>${tag(signed.length + " 条", "green")}</div>
 ${signed.map((e) => `<details><summary>${icon("seal")} ${esc(actions[e.action])}<code>${short(e.digest, 20)}</code></summary><p>${esc(e.event_id)} · ${esc(e.actor)}</p><pre>${esc(e.digest)}\n${esc(e.signature)}</pre></details>`).join("")}
 <div class="between divide"><h3>Token 复算</h3><strong>${l.token_total}</strong></div>
 <p>按 event_id 去重后求和。相同 ID 内容冲突时拒绝计入。</p>
 ${Object.entries(l.by_module)
   .map(
     ([name, n]) =>
       `<div class="amount"><code>${esc(name)}</code><div><span style="width:${(100 * n) / Math.max(1, l.token_total)}%"></span></div><b>${n}</b></div>`,
   )
   .join("")}
 <details><summary>项目、Spec 与贡献者</summary><pre>${esc(JSON.stringify({ project: l.by_project, spec: l.by_spec, contributor: l.by_contributor }, null, 2))}</pre></details>
 ${sources}
 <h3 class="divide">离线核验</h3>
 <pre>gitfab-platform check ${esc(r.id)}.tar.gz --keys trusted-keys${pinned ? " --index handoff.json" : ""}${obs ? " --anchors matrix-anchors.json" : ""}</pre>
 <p>在 trusted-keys 目录放入事先核对过的工坊和 Runner 公钥。${obs ? "同时下载附件索引和房间记录。" : pinned ? "同时下载附件索引。" : ""}</p></div>
 <div class="panel slab">${download}<div class="between"><h3>交付文件</h3><small>${files.length} 个文件</small></div>
 ${files.map((f) => `<div class="file">${icon("file")}<a href="${artifact(f)}" rel="noopener" target="_blank">${esc(f)}</a><a class="dl" href="${artifact(f, true)}" aria-label="下载 ${esc(f)}" download>${icon("down")}</a></div>`).join("")}</div></div>
 <section class="panel slab lookup"><div class="between"><h3>Git 记忆检索</h3><small>${findings ? findings.length + " 条匹配记录" : "按本次运行筛选"}</small></div>
 <div class="lookup-form">${selector("module", "模块", l.by_module)}${selector("spec", "Spec", l.by_spec)}${selector("contributor", "贡献者", l.by_contributor)}${btn("search", "检索", "primary", "list")}</div>
 ${findings ? findings.map(({ event, context }) => `<details><summary>${esc(event.module)} · ${esc(actions[event.action] || event.action)} · ${esc(event.contributor)} <code>+${event.token_delta}</code></summary><pre>${esc(JSON.stringify({ event, operation: context.operation }, null, 2))}</pre></details>`).join("") || "<p>没有符合条件的记录。</p>" : ""}
 </section>`;
}
function render() {
  if (!model) return;
  const s = model.selected;
  headline();
  $("content").innerHTML =
    view === "agents" ? agentsView()
    : view === "acceptance"
      ? worksheet()
      : view === "monitor"
        ? monitor(s)
        : view === "audit"
          ? audit(s)
          : studio();
}
async function refresh() {
  const tick = ++seq;
  const q = new URLSearchParams();
  if (current && (!follow || revision)) q.set("run", current);
  if (revision) q.set("revision", revision);
  try {
    const updated = await api("/api/state?" + q);
    if (tick !== seq) return;
    // A room update can arrive for another project, or move the current run out of a filter.
    if (view === "studio") {
      if (projectFilter && !updated.projects.some((p) => p.id === projectFilter)) {
        projectFilter = "";
        nav();
      }
      const rows = studioRows(updated);
      if (rows.length && !rows.some((r) => r.id === updated.selected?.run.id)) {
        selectRun(rows[0].id);
        return refresh();
      }
      if (!rows.length) updated.selected = null;
    }
    model = updated;
    if (model.selected && (!current || follow) && model.selected.run.id !== current) {
      current = model.selected.run.id;
      tab = "summary";
      findings = null;
      searchParams = {};
    }
    if (view === "acceptance") {
      const got = await api("/api/acceptance");
      if (tick !== seq) return;
      sheet = got;
    }
    if (view === "audit" && current) {
      try {
        evidence = await api("/api/evidence?run=" + encodeURIComponent(current));
      } catch {
        evidence = null;
      }
    }
    if (tick === seq) {
      const { scrollLeft = 0, scrollTop = 0 } = $("items") || {};
      const focusedProject = document.activeElement?.dataset.project;
      const opened = [...document.querySelectorAll(".audit details")].map((e) => e.open);
      render();
      $("items")?.scrollTo(scrollLeft, scrollTop);
      if (focusedProject !== undefined) {
        for (const button of document.querySelectorAll(".project-picker button")) {
          if (button.dataset.project === focusedProject) button.focus({ preventScroll: true });
        }
      }
      if (current === updated.selected?.run.id)
        document.querySelectorAll(".audit details").forEach((e, i) => {
          e.open = !!opened[i];
        });
    }
  } catch (error) {
    if (!model && current) {
      current = "";
      revision = null;
      nav();
      return refresh();
    }
    toast("无法获取任务状态，正在重试。");
  }
}
function dialog(title, content, submit, task, after) {
  const d = $("modal");
  d.innerHTML = `<form><div class="between"><h2>${esc(title)}</h2><button type="button" id="dismiss" aria-label="关闭">×</button></div>${content}<div class="error" role="alert"></div><div class="right"><button type="button" class="btn" id="cancel">取消</button><button type="submit" class="btn primary">${esc(submit)}</button></div></form>`;
  $("dismiss").onclick = $("cancel").onclick = () => d.close();
  d.querySelector("form").onsubmit = async (e) => {
    e.preventDefault();
    if (busy) return;
    busy = true;
    const b = e.submitter || d.querySelector("[type=submit]");
    b.disabled = true;
    try {
      await task(new FormData(e.target));
      d.close();
      revision = null;
      nav();
      await refresh();
      if (!d.open) after?.();
    } catch (error) {
      d.querySelector(".error").textContent = error.message;
      roleLabel();
    } finally {
      busy = false;
      b.disabled = false;
    }
  };
  d.showModal();
}
function login(after) {
  dialog(
    "连接操作端",
    `<p>输入此实例的操作凭据。凭据只保存在当前标签页，退出即清除。</p><label>操作凭据<input autocomplete="off" name="token" type="password" required minlength="32" placeholder="读取实例目录中的 operator.token"></label>`,
    "登录",
    async (f) => {
      const token = f.get("token").trim();
      await api("/api/login", {}, token);
      sessionStorage.setItem("gitfab-operator", token);
      toast("已连接操作端");
    },
    after,
  );
}
function create() {
  const project = model.projects.find((p) => p.id === projectFilter) || model.projects[0];
  if (model.ui_only || project.production) {
    briefId = project.id;
    view = "agents";
    nav();
    render();
    return;
  }
  if (model.mode === "live") {
    dialog(
      "从 Hagency 发起",
      `<p>在${model.space ? "所选 Space 的项目会话" : "指定房间"}发送以下格式的消息，将需求替换为已确认的 PRD。</p><pre>${esc(model.coordinator)} ${esc(project.id)} 请按冻结 PRD 实现${esc(project.title)}。</pre>`,
      "知道了",
      async () => {},
    );
    return;
  }
  const id = crypto.randomUUID();
  dialog(
    "发起本地演练",
    `<p>仅运行已配置的项目样例。创建后停在 Spec 确认阶段，不会向外部仓库推送。</p>
 <label>示范项目<select name="project">${model.projects.map((p) => `<option value="${esc(p.id)}" ${p.id === project.id ? "selected" : ""}>${esc(p.id)}　${esc(p.title)}</option>`).join("")}</select></label>
 <label>需求说明<textarea name="request" required rows="5" maxlength="900">按冻结 PRD 实现项目功能，执行测试、发布并验证部署。</textarea></label>`,
    "生成 Spec",
    async (f) => {
      const data = await api("/api/tasks", { ...Object.fromEntries(f), key: id });
      projectFilter = f.get("project");
      selectRun(data.id);
      tab = "spec";
      filter = "all";
      toast("任务已创建，等待确认");
    },
  );
}
function change(op) {
  const r = model.selected.run;
  const id = crypto.randomUUID();
  const args = {
    edit: ["修改 Spec", "保存新版本", "revise"],
    approve: ["确认并执行", "确认派工", "decide"],
    deny: ["退回修改", "确认退回", "decide"],
    rollback: ["回退到 " + r.deployment?.previous, "确认回退", "rollback"],
    restore: ["重新上线 " + r.deployment?.tag, "确认重新上线", "restore"],
    recover: ["恢复中断的操作", "已复核，继续", "recover"],
    fail: ["关闭任务", "确认关闭", "fail"],
  }[op];
  const body =
    op === "edit"
      ? r.order
        ? `<label>修订目标 · Spec v${r.spec.revision + 1}<textarea rows="6" required name="body" maxlength="900">${esc(r.spec.body.split("## 目标\n")[1]?.split("\n")[0] || r.input.request)}</textarea></label><p>保留执行队伍与验收范围，保存后需在房间重新确认。</p>`
        : `<label>Spec v${r.spec.revision + 1}<textarea rows="13" required name="body" maxlength="2000">${esc(r.spec.body)}</textarea></label>`
      : ["recover", "fail"].includes(op)
        ? `<p>${esc(r.reason)}</p><label>核对结果与原因<textarea rows="4" required name="note" maxlength="190"></textarea></label>`
        : op === "restore"
          ? `<p>将恢复先前已批准的镜像。目标提交 <code>${esc(r.deployment.sha)}</code>。系统会核对版本、探活和签名回执。</p>`
        : op === "rollback"
          ? `<p>将替换当前项目容器。回退到前一健康版本后，系统会核对版本和提交并生成签名回执。</p>`
          : `<pre>${esc(r.spec.body)}</pre><p>仅对当前 v${r.spec.revision} 生效 · ${short(r.spec.digest, 22)}</p>`;
  dialog(args[0], body, args[1], async (f) => {
    let a = { op: args[2], ...Object.fromEntries(f) };
    if (a.op === "decide")
      Object.assign(a, {
        approve: op === "approve",
        spec_digest: r.spec.digest,
        revision: r.spec.revision,
      });
    await api("/api/decision", { run: r.id, version: r.version, key: id, action: a });
    tab = "summary";
    toast("操作已记录");
  });
}
document.addEventListener("click", async (e) => {
  const b = e.target.closest("button");
  if (!b) return;
  const d = b.dataset;
  if (d.action === "applications" || d.action === "open-app") {
    const query = new URLSearchParams();
    if (d.action === "open-app" && model.selected) query.set("run", model.selected.run.id);
    else if (view === "agents" && activeBrief()) query.set("project", activeBrief().id);
    else if (projectFilter) query.set("project", projectFilter);
    location.assign("/apps" + (query.size ? "?" + query : ""));
  } else if (d.appProject) {
    location.assign("/apps?project="+encodeURIComponent(d.appProject));
  } else if (d.brief) {
    briefId = d.brief;
    nav();
    render();
    document.querySelector(`[data-brief="${briefId}"]`)?.focus({preventScroll:true});
  } else if (d.action === "brief-copy") {
    try {
      await navigator.clipboard.writeText(orderText(activeBrief()));
      toast("已复制，未发送消息");
    } catch {
      window.getSelection()?.selectAllChildren($("brief-text"));
      toast("已选中正文，请手动复制");
    }
  } else if (d.action === "roster") {
    await checkRoom();
  } else if (d.action === "back-studio" || d.orderRun) {
    view = "studio";
    if (d.orderRun) {
      projectFilter = activeBrief().id;
      filter = "all";
      selectRun(d.orderRun);
    }
    nav();
    await refresh();
  } else if (b.id === "role") {
    if (key()) {
      sessionStorage.removeItem("gitfab-operator");
      roomObservation = null;
      toast("已退出操作端");
      render();
    } else login();
  } else if (d.section) {
    groupInfo = d.section === "info";
    if (!groupInfo) groupName = d.section;
    disposition = "";
    render();
  } else if (d.annotate) {
    editCheck(d.annotate);
  } else if (d.action === "runtime") {
    showRuntime(model.selected.run);
  } else if (d.action === "export-sheet") {
    try {
      await downloadSheet();
      toast("已导出验收清单 JSON");
    } catch {
      toast("导出失败，请刷新后重试");
    }
  } else if (d.view || d.action === "audit") {
    if (d.view === "agents" && projectFilter) briefId = projectFilter;
    view = d.view || "audit";
    revision = null;
    nav();
    await refresh();
  } else if (d.project !== undefined) {
    projectFilter = d.project;
    filter = "all";
    $("items").scrollTo(0, 0);
    selectRun(projectFilter ? studioRows(model)[0]?.id : "");
    await refresh();
  } else if (d.run) {
    if (view !== "studio") {
      projectFilter = "";
      filter = "all";
    }
    selectRun(d.run);
    await refresh();
  } else if (d.tab) {
    tab = d.tab;
    render();
  } else if (d.revision || d.action === "now") {
    follow = false;
    revision = d.revision ? Number(d.revision) : null;
    tab = "summary";
    await refresh();
  } else if (d.action === "copy") {
    try {
      const u = new URL(location.href);
      u.searchParams.set("run", current);
      await navigator.clipboard.writeText(u.href);
      toast("已复制任务链接");
    } catch {
      toast("复制失败，可从地址栏复制");
    }
  } else if (d.action === "follow") {
    projectFilter = "";
    filter = "all";
    follow = !follow;
    revision = null;
    nav();
    await refresh();
  } else if (d.action === "search") {
    const params = new URLSearchParams({ run: current });
    searchParams = {};
    for (const field of ["module", "spec", "contributor"]) {
      let selected = $("search-" + field).value;
      if (selected) {
        searchParams[field] = selected;
        params.set(field, selected);
      }
    }
    const id = current;
    try {
      let report = await api("/api/search?" + params);
      if (current === id) {
        findings = report.records;
        render();
      }
    } catch {
      toast("Git 记忆尚未同步或检索失败");
    }
  } else if (d.action === "full") {
    try {
      if (document.fullscreenElement) await document.exitFullscreen();
      else await document.documentElement.requestFullscreen();
    } catch {
      toast("当前环境不支持全屏");
    }
  } else if (d.action === "verify") {
    await refresh();
    toast(
      evidence?.bundle?.ok
        ? "签名、账本和交付文件核验通过"
        : evidence?.bundle?.ok === false
          ? "交付文件核验失败"
          : evidence
            ? "签名事件与账本复核通过"
            : "核验失败",
    );
  } else if (d.action) {
    if (!key() && !(model.mode === "live" && d.action === "create")) login();
    else if (d.action === "create") create();
    else change(d.action);
  }
});
document.addEventListener("change", (e) => {
  if (e.target.id === "disposition") {
    disposition = e.target.value;
    render();
  }
  if (e.target.id === "filter") {
    filter = e.target.value;
    $("items").scrollTo(0, 0);
    const rows = studioRows(model);
    if (!rows.some((r) => r.id === current)) selectRun(rows[0]?.id);
    refresh();
  }
  if (e.target.id.startsWith("search-")) {
    searchParams[e.target.id.slice(7)] = e.target.value;
    findings = null;
  }
  if (e.target.id === "switch") {
    projectFilter = "";
    filter = "all";
    selectRun(e.target.value);
    refresh();
  }
});
function connect() {
  const socket = new WebSocket(
    (location.protocol === "https:" ? "wss://" : "ws://") + location.host + "/changes",
  );
  socket.onopen = () => {
    online = true;
    refresh();
  };
  socket.onmessage = () => refresh();
  socket.onclose = () => {
    online = false;
    if (model) headline();
    setTimeout(connect, 3500);
  };
}
refresh();
connect();
setInterval(() => {
  if (!online) refresh();
}, 5000);
