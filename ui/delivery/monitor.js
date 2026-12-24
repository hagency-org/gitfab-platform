"use strict";

// Only a response for this exact project and revision may drive the display.
function validCompute(fleet, id, replay) {
  if (!fleet) return true;
  if (fleet.verified !== true || fleet.project !== id || Boolean(fleet.historical) !== Boolean(replay)) return false;
  if (replay && (fleet.revision !== replay.revision || fleet.online !== undefined || fleet.held)) return false;
  const b = fleet.totals;
  if (!b || !["opening", "earned", "available", "reserved", "authorized", "charged", "released", "model_tokens", "pending_receipts"]
    .every(k => Number.isSafeInteger(b[k]) && b[k] >= 0)) return false;
  return b.opening + b.earned === b.available + b.reserved + b.charged &&
    b.authorized === b.reserved + b.charged + b.released && b.difference === 0;
}

function taskState(data, id, replay, elapsed) {
  const invalid = { state: "unavailable" };
  if (!data || data.ok !== true || data.project !== id) return invalid;
  const t = data.task;
  if (replay) {
    if (data.state !== "replay" || t?.run !== replay.run || t.version !== replay.revision)
      return invalid;
  } else {
    if (!Number.isFinite(elapsed) || elapsed < 0 || elapsed > 45000) return { state: "expired" };
    if (data.state === "unconfigured") return { state: "unconfigured" };
    if (!["empty", "current"].includes(data.state) || !Number.isFinite(data.now)) return invalid;
  }
  const now = replay ? null : data.now + elapsed;
  let probes = replay ? { state: "replay" } : data.nodes;
  if (
    probes?.state === "recent" &&
    (!Number.isFinite(probes.at) || now < probes.at || now - probes.at > 45000)
  )
    probes = { state: "stale" };
  if (data.state === "empty") return { state: "empty", probes };
  if (
    !t ||
    !t.run ||
    !Number.isSafeInteger(t.version) ||
    t.version < 1 ||
    !Array.isArray(t.events) ||
    t.events.length !== t.version ||
    t.events.some((e, i) => e.revision !== i + 1 || !e.digest || !Number.isSafeInteger(e.delta)) ||
    !Number.isSafeInteger(t.tokens) ||
    t.events.reduce((sum, e) => sum + e.delta, 0) !== t.tokens ||
    !t.ledger ||
    !validCompute(t.fleet, id, replay) ||
    !Array.isArray(t.records) ||
    t.records.some((r) => r.revision > t.version)
  )
    return invalid;
  return { state: data.state, task: t, probes, now };
}

function projectStatus(data, item, age) {
  if (!Number.isFinite(age) || age < 0 || age > 60000) return { state: "expired" };
  const row = data?.items?.find((r) => r.id === item.id);
  if (!row) return { state: "unreachable" };
  const expected = current(item);
  if (
    row.state === "matched" &&
    (row.sha !== expected.sha || row.tag !== expected.tag || row.image !== expected.image)
  )
    return { ...row, state: "mismatch" };
  return row;
}

const moduleNames = {
  behavior: "需求实现",
  limits: "边界条件",
  checks: "测试",
  review: "独立审查",
  delivery: "发布交付",
};
const actionNames = {
  task_created: "需求入站",
  spec_approved: "已确认 Spec",
  spec_denied: "退回 Spec",
  spec_revised: "修订 Spec",
  execute: "开始实现",
  execution_result: "实现与测试",
  review: "开始审查",
  reviewer_verdict: "审查结论",
  release: "开始发布",
  release_issued: "发布版本",
  deploy: "开始部署",
  deployed: "部署回执",
  readback_verified: "回写已核对",
  rollback_requested: "请求回退",
  rollback: "开始回退",
  rollback_verified: "回退已核对",
  restore_requested: "请求恢复",
  restore: "开始恢复",
  restore_verified: "恢复已核对",
  interrupted: "执行中断",
  manual_resume: "人工恢复",
  closed: "人工终止",
};
const phases = {
  intake: "需求",
  spec: "规格",
  plan: "规划",
  execute: "实现",
  review: "审查",
  release: "发布",
  deploy: "部署",
};
const verdicts = {
  succeeded: "成功",
  queued: "已排队",
  running: "进行中",
  blocked: "受阻",
  failed: "失败",
};
const notices = {
  loading: ["正在读取任务记录", "核对项目、角色和签名后显示。"],
  unconfigured: [
    "尚未接入正式任务",
    "此工作空间还没有连接正式协调服务的任务库。当前仅展示应用探测与签名清单。",
  ],
  empty: ["暂无正式任务", "已接入协调服务。请在 Hagency 的授权频道发起本项目需求。"],
  unavailable: ["无法核验任务", "请重新读取，或核对本项目的协调服务、授权和签名记录。"],
  expired: ["任务数据已过期", "暂时隐藏任务和节点状态，重新读取后恢复。"],
};
const ink = { green: "good", red: "bad", amber: "warn" };
const heading = (text) => elt("h3", "", text);
const panel = (...items) => elt("article", "surface", ...items);
function link(label, url) {
  const a = elt("a", "", label);
  a.href = url;
  return a;
}
function fact(title, value, hint, tone) {
  return panel(tag(title, tone), elt("strong", "", value), note(hint));
}
function pair(label, value, desc, tone = "") {
  const row = elt("div", "inline-info", elt("b", "", label), elt("span", tone, value));
  if (desc) row.append(elt("small", "", desc));
  return row;
}
function runtimeCards(p, row) {
  const [label, tone] = statuses[row.state] || statuses.unreachable;
  const active = current(p);
  const baseline = { open: "待合入", merged: "已合入", closed: "已关闭" };
  const observed = row.tag && row.sha ? row.tag + " · " + short(row.sha) : "尚无可核验的运行版本";
  const c = p.candidate;
  const proof = p.newTask;
  return elt(
    "div",
    "facts",
    fact(
      "应用探测 · " + label,
      observed,
      "签名目标 " + active.tag + " · " + short(active.sha),
      tone,
    ),
    fact(
      "基线 · " + baseline[c.state],
      provider(p) + " #" + c.pr + " · " + short(c.sha),
      "代码平台快照 " + time(c.read),
      c.state === "merged" ? "good" : "warn",
    ),
    fact(
      "新需求 · " + (proof ? stages[proof.state] : "未归档"),
      c.title,
      proof ? "签名回执 " + proof.receipt : "当前清单保留历史版本，尚无本次发布回执。",
      proof ? "good" : "",
    ),
  );
}
function nodeCard(probes) {
  const info = probeInfo(probes);
  return panel(
    heading("执行节点 · " + info.label),
    pair("协调端", info.worker, info.workerInfo),
    pair("Linux Runner", info.runner, info.runnerInfo),
    note(
      probes?.state === "recent"
        ? time(probes.at) + " · 往返 " + readableMs(probes.roundtrip)
        : "节点连通性与任务结果分别记录。",
    ),
  );
}
function agentCard(t, now, historical) {
  const card = panel(heading(historical ? "Agent · 历史回报" : "Agent · 最近回报"));
  for (const [role, name] of [
    ["implementer", "实现"],
    ["reviewer", "审查"],
  ]) {
    const last = t.records.filter((r) => r.role === role).at(-1);
    const [label, tone] = roleSignal(
      { mode: "live", order: { agents: true }, version: t.version, stage: t.stage },
      { verified: true, records: t.records },
      role,
      now,
      historical,
    );
    const hint = last
      ? [time(last.at), deviceLabels[last.device], short(last.digest)].filter(Boolean).join(" · ")
      : "";
    card.append(pair(name, label, hint, ink[tone]));
  }
  return card;
}
function modulesCard(t) {
  const title = "Spec v" + t.specRevision + " · " + (t.confirmed ? "已确认" : "待确认");
  const card = panel(heading(title));
  if (!t.modules?.length) {
    card.append(note("确认当前版本的 Spec 后，才会生成执行模块。"));
    return card;
  }
  const done = t.modules.filter((m) => m.state === "done").length;
  card.firstChild.textContent += " · 模块通过 " + done + " / " + t.modules.length;
  const rail = elt("div", "module-rail");
  for (const m of t.modules)
    rail.append(
      elt(
        "div",
        "step " + m.state,
        elt("b", "", moduleNames[m.key] || m.key),
        elt("span", "", m.status),
      ),
    );
  card.append(rail);
  if (t.held) card.append(elt("p", "warn", "子任务核对未通过，已暂停执行。"));
  return card;
}
function tokenCard(t) {
  const card = panel(
    heading("Open Token · 动作计量"),
    elt("strong", "reading", t.tokens.toLocaleString("zh-CN")),
  );
  const amounts = new Map();
  for (const e of t.events) amounts.set(e.phase, (amounts.get(e.phase) || 0) + e.delta);
  const graph = elt("div", "amounts");
  for (const [key, value] of amounts) {
    const name = phases[key] || key;
    const meter = elt("meter");
    meter.max = Math.max(t.tokens, 1);
    meter.value = value;
    meter.setAttribute("aria-label", name);
    graph.append(
      elt("div", "", elt("div", "meter-label", name, elt("small", "", String(value))), meter),
    );
  }
  const detail = elt("details", "", elt("summary", "", "核对账本摘要"), code(t.ledger));
  card.append(graph, note("按签名动作复算，不代表模型费用。"), detail);
  if (t.fleet) {
    const f = t.fleet, b = f.totals;
    card.append(heading(f.historical ? "项目额度 · 归档" : "项目额度 · 当前"),
      note("可用 " + b.available + " · 预留 " + b.reserved + " · 已扣 " + b.charged),
      note("贡献获额 " + b.earned + " · 已返还 " + b.released + " · 待结算 " + b.pending_receipts),
      note("已结算的模型 token " + b.model_tokens));
    if (!f.historical) card.append(note("有效心跳 " + f.online + " 个"));
    if (f.held) card.append(elt("p", "warn", "派工暂停 · " + f.held));
  }
  return card;
}
function feed(t) {
  const box = elt("div", "event-feed");
  const details = elt("details", "", elt("summary", "", "查看完整签名载荷摘要"));
  for (const e of [...t.events].reverse()) {
    const btn = button("", () => goBack(t.run, e.revision), "event-row");
    btn.dataset.revision = e.revision;
    const title = actionNames[e.action] || e.action;
    btn.setAttribute("aria-label", "回放至第 " + e.revision + " 条 · " + title);
    btn.append(
      code("v" + e.revision),
      elt("span", "", title + " · " + (verdicts[e.status] || e.status)),
      elt("b", "", (e.delta > 0 ? "+" : "") + e.delta),
      elt("small", "", time(e.at) + " · " + short(e.digest)),
      "回放",
    );
    box.append(btn);
    details.append(code("v" + e.revision + " · " + e.digest));
  }
  return panel(
    elt("div", "event-heading", heading("签名事件"), tag(t.version + " 条已验签", "good")),
    box,
    details,
  );
}
function receiptCard(receipt) {
  if (!receipt) return panel(heading("任务部署回执"), note("截至此事件尚未取得部署回执。"));
  return panel(
    heading("任务部署回执"),
    pair(
      receipt.tag,
      receipt.healthy ? "探活通过" : "探活未通过",
      receipt.id,
      receipt.healthy ? "good" : "warn",
    ),
    elt(
      "details",
      "",
      elt("summary", "", "核对提交和 SBOM 摘要"),
      code(receipt.sha),
      code(receipt.sbom),
    ),
  );
}

let board,
  project,
  replay = null,
  controller,
  stamp,
  lastView;
let observation, runtime;
const age = (item) => (item ? Math.max(Date.now() - item.at, performance.now() - item.ticks) : 0);
const measured = (data) => ({ data, at: Date.now(), ticks: performance.now() });

function chooseProject() {
  const chosen = board.projects.find((p) => "#" + p.id === location.hash);
  project = chosen || board.projects[0];
  if (!chosen) history.replaceState(null, "", "#" + project.id);
  $("selected").textContent = project.id + " · " + project.title;
  document.title = project.title + " · 工坊监控";
  connectTabs(project.id);
  for (const a of $("projects").children) {
    if (a.hash === location.hash) a.setAttribute("aria-current", "page");
    else a.removeAttribute("aria-current");
  }
}
function buildNavigation() {
  const nav = $("projects");
  nav.replaceChildren();
  for (const p of board.projects) {
    const a = link("", "#" + p.id);
    const progress = elt("span", "workshop-state");
    progress.id = "workshop-" + p.id;
    progress.hidden = true;
    a.append(code(p.id), elt("b", "", p.title), progress, elt("span", "signal", "正在探测"));
    a.addEventListener("click", (e) => {
      if (e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
      if (a.hash === location.hash && replay) {
        e.preventDefault();
        load(null);
      }
    });
    nav.append(a);
  }
  $("space").textContent = board.space;
  $("room").textContent = board.room;
  $("focus").hidden = false;
}
function drawApplications() {
  $("summary").hidden = !!replay;
  const live = showWorkshop(board, runtime?.data, age(runtime), replay);
  $("versions").replaceChildren();
  $("jump").replaceChildren();
  $("projects")
    .querySelectorAll(".signal")
    .forEach((v) => {
      v.hidden = !!replay;
      v.textContent = "";
      v.className = "signal";
    });
  if (replay) {
    $("source").textContent = "历史回放 · 仅显示所选事件及之前的记录，已暂停实时刷新。";
    $("jump").append(button("返回实时", () => load(null), "outline"));
    return;
  }
  const hash = "/#" + project.id;
  $("jump").append(
    link("查看需求", hash + "/spec"),
    link("操作应用", hash),
    link("核验证据", hash + "/proof"),
  );
  const items = board.projects;
  const elapsed = age(runtime);
  const observed = items.map((p) =>
    !runtime ? { state: "unknown" } : projectStatus(runtime.data, p, elapsed),
  );
  const badges = $("projects").querySelectorAll(".signal");
  observed.forEach((row, i) => {
    const [text, tone] = statuses[row.state] || statuses.unreachable;
    badges[i].className = "signal " + tone;
    badges[i].textContent = text;
  });
  const total = items.length;
  const counted = (id, n) => $(id).replaceChildren(String(n), elt("small", "", "/ " + total));
  if (!runtime?.data || elapsed > 60000 || observed.every((r) => r.state === "unreachable")) {
    $("running").textContent = "—";
    $("source").textContent = !runtime ? "正在探测运行版本…" : "未取得有效探测数据，请重新探测。";
  } else {
    counted("running", observed.filter((s) => s.state === "matched").length);
    $("source").textContent =
      "应用探测 " + time(runtime.data.checked) + " · 每 30 秒更新，任务每 10 秒更新";
  }
  counted("integrated", items.filter((p) => p.candidate.state === "merged").length);
  counted("archived", items.filter((p) => p.newTask?.receipt).length);
  if (live && live.done > items.filter((p) => p.newTask?.receipt).length)
    $("source").append("。按项目顺序归档，未归档项目的应用入口仍指向历史版本。");
  else if (!live && runtime?.data?.live !== undefined)
    $("source").append("。工坊进度暂时无法核对。");
  $("versions").append(runtimeCards(project, observed[items.indexOf(project)]));
}
function drawTask() {
  const view = observation
    ? taskState(observation.data, project.id, replay, age(observation))
    : { state: "loading" };
  const t = view.task;
  const key = [
    project.id,
    view.state,
    view.probes?.state,
    view.probes?.at,
    t?.run,
    t?.version,
    t?.held,
    t?.records.at(-1)?.digest,
    t?.records.filter((r) => !replay && view.now - r.at <= 45000).length,
  ].join("/");
  if (lastView === key) return;
  lastView = key;
  $("work").dataset.state = view.state;
  document.body.classList.toggle("has-task", !!t);
  const state = $("state"),
    report = $("report");
  report.replaceChildren();
  if (!t) {
    const [title, text] = notices[view.state];
    const block = panel(elt("strong", "", title), note(text));
    if (!replay && ["unconfigured", "empty"].includes(view.state)) {
      block.append(link("查看本项目需求与发起方式 →", "/#" + project.id + "/spec"));
    }
    block.classList.add("advisory");
    if (view.state === "unavailable" || view.state === "expired") block.classList.add("bad");
    state.replaceChildren(block);
    if (view.state === "empty") report.append(nodeCard(view.probes));
    return;
  }
  const title = replay ? "回放至 v" + t.version : "最近任务 · v" + t.version;
  state.replaceChildren(
    elt(
      "div",
      "surface status-row",
      elt("strong", "", title + " · " + t.status),
      code(t.run),
      note(time(t.events.at(-1).at)),
    ),
  );
  report.append(modulesCard(t));
  const agents = agentCard(t, view.now, !!replay);
  const receipt = receiptCard(t.receipt);
  receipt.classList.add("receipt");
  report.append(
    elt("div", "telemetry", agents, replay ? receipt : nodeCard(view.probes)),
    elt("div", "stream", feed(t), tokenCard(t)),
  );
  if (!replay) report.append(receipt);
}
function goBack(run, revision) {
  load({ run, revision });
  $("focus").scrollIntoView({ block: "start" });
  $("jump").querySelector("button")?.focus({ preventScroll: true });
}
async function load(next, withProbe = true) {
  if (controller) controller.abort();
  const active = new AbortController();
  const timer = setTimeout(() => active.abort(), 13000);
  controller = active;
  const changed = next || replay || !project || location.hash !== "#" + project.id;
  replay = next;
  if (changed) {
    observation = undefined;
    lastView = null;
  }
  $("refresh").disabled = true;
  $("refresh").textContent = replay ? "重新读取" : "重新探测";
  $("error").hidden = true;
  try {
    if (!board) {
      const reply = await api({ op: "board" }, "delivery", active.signal);
      if (controller !== active) return;
      board = reply.board;
      buildNavigation();
    }
    chooseProject();
    if (changed) {
      runtime = undefined;
      drawApplications();
      drawTask();
    }
    const body = { project: project.id };
    if (replay) body.replay = replay;
    const query = (op, endpoint) => api(op, endpoint, active.signal).catch(() => null);
    const jobs = [
      query(body, "monitor").then((value) => {
        if (controller !== active) return;
        observation = measured(value);
        drawTask();
      }),
    ];
    if (!replay && withProbe)
      jobs.push(
        query({ op: "status" }, "delivery").then((value) => {
          if (controller !== active) return;
          runtime = measured(value);
          drawApplications();
        }),
      );
    await Promise.all(jobs);
  } catch {
    if (controller !== active) return;
    $("focus").hidden = $("summary").hidden = true;
    document.body.classList.remove("has-task");
    $("projects").replaceChildren();
    $("source").textContent = "监控数据不可用";
    $("error").hidden = false;
    $("error").textContent = "未能核对本工作空间的项目清单，请检查连接后重新读取。";
    board = project = runtime = observation = undefined;
    replay = null;
  } finally {
    clearTimeout(timer);
    if (controller === active) {
      controller = null;
      stamp = measured(null);
      $("refresh").disabled = false;
    }
  }
}
function tick() {
  if (document.hidden || replay) return;
  if (board && project) {
    if (runtime && age(runtime) > 60000 && ($("running").textContent !== "—" || $("completed").textContent !== "—")) drawApplications();
    drawTask();
  }
  if (!controller && (!stamp || age(stamp) >= 10000)) load(null, !runtime || age(runtime) >= 30000);
}
function startMonitor() {
  $("refresh").onclick = () => load(replay);
  window.addEventListener("hashchange", () => load(null));
  document.addEventListener("visibilitychange", tick);
  setInterval(tick, 1000);
  load(null);
}
startMonitor();
