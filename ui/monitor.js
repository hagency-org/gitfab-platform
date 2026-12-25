"use strict";

function routeStatus(nodes, offline = false) {
  if (offline) return '<section class="panel probe-strip">监控连接中断，已暂停显示在线状态。</section>';
  if (revision || nodes?.state === "unconfigured") return "";
  const info = probeInfo(nodes);
  const field = (title, value, meta) =>
    `<div><small>${esc(title)}</small><b>${esc(value)}</b><small>${esc(meta)}</small></div>`;
  const fresh = nodes?.state === "recent";
  return `<section class="panel probe-strip" aria-label="节点联通性">
    ${field(info.label, nodes?.at ? when(nodes.at) : "未取得时间", fresh ? "每 15 秒测量，45 秒后过期" : "等待可信回报")}
    ${field("代码工作站", info.worker, info.workerInfo)}
    ${field("Linux 执行机", info.runner, info.runnerInfo)}
    ${field("全程往返", fresh ? readableMs(nodes.roundtrip) : "—", fresh && nodes.linux ? "Linux " + readableMs(nodes.linux.elapsed) : "")}
  </section>`;
}
function dispatchHistory(activity) {
  if (!activity?.verified) return "";
  const rows = activity.records;
  if (!rows.length) return '<p class="quiet">尚无独立读回的 Agent 派工事件。</p>';
  return `<div class="signal-list" aria-label="派工记录">${rows
    .slice(-6)
    .reverse()
    .map((x) => {
      const [label, tone] = signalLabels[x.state] ?? ["未知", ""];
      const extra = x.state === "waiting" ? deviceLabels[x.device] : "";
      return `<button data-revision="${Number(x.revision)}" title="${esc(x.event)} · ${esc(x.digest)}">
      <time>${time(x.at)}</time><span>${x.role === "reviewer" ? "审查" : "实现"} · v${Number(x.revision)}</span>${tag(extra || label, tone)}</button>`;
    })
    .join("")}</div>`;
}
function agentRows(r, activity, now) {
  const rows = [
    [
      "协调",
      model.coordinator || "未接入房间",
      revision ? ["回放", ""] : model.matrix === "ready" ? ["已连接", "green"] : ["未确认", ""],
    ],
    [
      "实现",
      r.order?.agents.implementer || "Implementer",
      roleSignal(r, activity, "implementer", now, revision),
    ],
    [
      "审查",
      r.order?.agents.reviewer || "Reviewer",
      roleSignal(r, activity, "reviewer", now, revision),
    ],
  ];
  return rows
    .map(
      ([name, id, [value, tone]]) => `<div class="agent">
    <span>${esc(name[0])}</span><div><b>${esc(name)}</b><small>${esc(id)}</small></div>${tag(value, tone)}</div>`,
    )
    .join("");
}
function fleetPanel(fleet) {
  if (!fleet || (revision && (!fleet.historical || fleet.revision !== Number(revision)))) return "";
  if (!fleet.verified) return '<section class="panel slab">算力记录未通过验签，已隐藏余额和在线状态。</section>';
  const t = fleet.totals;
  const item = (label, value, detail) =>
    `<div><small>${esc(label)}</small><b>${esc(String(value))}</b><small>${esc(detail)}</small></div>`;
  const hold = fleet.held
    ? `<div class="panel slab">${tag("派工暂停", "amber")} ${esc(fleet.held)}</div>` : "";
  return `<section class="panel probe-strip" aria-label="项目算力与结算">
    ${fleet.historical ? item("归档计量", "v" + fleet.revision, fleet.project) : item("在线 Agent", fleet.online, fleet.project + " · 已签名心跳")}
    ${item("可用额度", t.available, "贡献获额 " + t.earned + " · 预留 " + t.reserved)}
    ${item("已结算额度", t.charged, "返还 " + t.released + " · 待结算 " + t.pending_receipts)}
    ${item("模型 token", t.model_tokens, "仅含已结算用量 · 记录 " + fleet.seq)}
  </section>${hold}`;
}

function monitor(s) {
  const probes = routeStatus(model.nodes, model.monitorOffline);
  if (model.monitorOffline) return probes;
  if (!s) return probes + detail(null);
  const a = model.activity,
    r = s.run,
    d = r.restored || r.rollback || r.deployment;
  const head = `<div class="panel detail focusbox">
    <div class="between"><div class="row">${selectTask()}${chip(r.stage)}${revision ? btn("now", "回到最新") : ""}</div>
    <small>${revision ? "回放 v" + revision : "更新于 " + time(model.now)}</small></div>
    <h2>${esc(orderTitle(r))}</h2>${stagesUI(r)}${r.module_plan ? moduleDetails(r, model.module_view, true) : ""}</div>`;
  if (!a?.verified || a.tokens !== r.tokens)
    return (
      `<div class="panel detail focusbox"><div class="row">${selectTask()}${revision ? btn("now", "回到最新") : ""}</div></div>` +
      probes +
      '<section class="panel blank">记录未通过校验，已隐藏派工状态、计量和发布结论。请核对原任务与公钥。</section>'
    );
  let sum = 0;
  const totals = s.events.map((e) => (sum += e.delta));
  const max = Math.max(...totals, 1);
  const coords = totals.map((x, i) => [
    10 + (i * 400) / Math.max(1, totals.length - 1),
    96 - (x * 80) / max,
  ]);
  const timelineLabel = revision ? "截至选中版本" : "选择事件回放";
  const history = revision
    ? ""
    : `<div class="projects">${model.projects
        .map((p) => {
          const task = model.runs.find((t) => t.project === p.id);
          return `<button class="panel" ${task ? 'data-run="' + esc(task.id) + '"' : "disabled"}><small>${esc(p.id)}</small><b>${esc(p.title)}</b>${task ? chip(task.stage) : tag("未运行")}</button>`;
        })
        .join("")}</div>`;
  const timing =
    a.timing?.clock === "ok"
      ? kv("创建至本阶段", readableMs(a.timing.elapsedMs)) +
        kv("签发至部署", readableMs(a.timing.releaseMs))
      : '<p class="quiet">记录时间不连续，暂不计算时延。</p>';
  const checks = a.records.length ? tag(a.records.length + " 项读回", "green") : "";
  return (
    head +
    probes +
    fleetPanel(model.fleet) +
    `<div class="monitor">
    <section class="panel slab">
      <div class="between"><h3>派工与回复</h3>${checks}</div>
      ${agentRows(r, a, model.now)}${dispatchHistory(a)}
    </section>
    <section class="panel slab"><div class="between"><h3>签名事件</h3>
      ${tag(s.events.filter((e) => e.key_event).length + " 个关键事件", "blue")}</div>
      <small>${timelineLabel} · ${s.events.length} 条已验签</small>
      ${timeline(s)}
    </section>
    <section class="panel slab">
      <div class="between"><h3>Open Token</h3><strong>${esc(r.tokens)}</strong></div>
      <small>工坊计量 · 按事件复算</small>
      <svg class="chart" viewBox="0 0 420 110" role="img" aria-label="每次变更后的计量累计曲线">
        <path d="M10 16H410M10 56H410M10 96H410" stroke="#364356" stroke-dasharray="4 6"/>
        <polyline points="${coords.map((pt) => pt.join(",")).join(" ")}" stroke="#ff8658" stroke-width="3.5" fill="none"/>
        ${coords.map(([x, y]) => `<circle cx="${x}" cy="${y}" r="4" fill="#ff8658"/>`).join("")}
      </svg>
      ${timing}
      <div class="between"><h3>${r.order?.ui ? "界面提案" : model.native_demo ? "历史部署回执" : "部署回执"}</h3>${revision ? "" : runtimeButton(r)}</div>
      ${
        d
          ? kv("版本", esc(d.tag)) +
            kv("提交", short(d.sha, 13)) +
            kv("部署时探活", d.healthy ? tag("已通过", "green") : tag("失败", "red"))
          : r.order?.ui
            ? orderSummary(r)
            : '<p class="blank">等待部署</p>'
      }
    </section>
  </div>${history}`
  );
}
