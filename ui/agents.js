"use strict";

let briefId = new URL(location.href).searchParams.get("order") || "";
let roomObservation = null;
let checkingAgents = false;

function waitingForHuman(run) {
  return ["manual", "awaiting_spec", "needs_revision", "ui_reviewed"].includes(run.stage);
}

function productionProject() {
  return model.mode === "live" && model.projects.some((p) => p.production);
}

function projectBriefs() {
  if (!productionProject()) {
    return model.orders.filter((b) => model.projects.some((p) => p.id === b.id));
  }
  return model.projects.filter((p) => p.production).map((p) => {
    const proposal = p.production.proposal;
    const section = (heading) =>
      proposal.split("\n## " + heading + "\n")[1]?.split("\n## ")[0].trim();
    const title = proposal.split("\n")[0].split(" · ").slice(1).join(" · ");
    return {
      id: p.id,
      label: title || p.title,
      goal: section("使用场景") || title || p.title,
      api: section("兼容边界") || "保留受保护的基线文件与既有行为。",
      tests: ["验收操作", "回退和恢复", "交付证据"].map(section).filter(Boolean),
      production: p.production,
      baseline: p.baseline,
      repo: p.repo,
      branch: p.branch,
    };
  });
}

function activeBrief() {
  const available = projectBriefs();
  return available.find((brief) => brief.id === briefId) || available[0];
}

function orderText(brief) {
  const body = brief.production
    ? `${brief.id} 请按项目提案实现以下需求。${brief.goal}`
    : `${brief.id} UI ${brief.goal}`;
  return model.agents ? `${model.coordinator} ${body}` : body;
}

function orderTitle(r) {
  const ui = r.ui || r.order?.ui;
  const id = r.project?.id || r.project;
  return ui
    ? `UI · ${model.orders.find((b) => b.id === id)?.label || id}`
    : r.project?.title || r.title;
}

function orderSummary(r) {
  const b = model.delivery_checks?.unavailable ? null : r.build;
  return `${kv("工单范围", "独立 GitFab 界面提案 · 不自动合入或部署")}
    ${r.build && !b ? kv("提案文件", tag("证据待核对", "red")) : ""}
    ${b ? kv("提案文件", freshLink(b.commit_url, "下载差异") + "　" + freshLink(b.pr, "源文件 JSON")) : ""}
    ${b ? kv("自动检查", freshLink(b.report, b.tests_passed ? "范围与语法通过" : "检查未通过")) : ""}
    ${kv("浏览器验收", tag("待人工验证", "orange"))}`;
}

function teamSummary(r) {
  if (!r.order) return "";
  const role = (label, name, call) => {
    const receipt = call?.room;
    return kv(
      label,
      `<code>${esc(name)}</code>${
        receipt
          ? `<details><summary>查看回复记录</summary><small>派工事件</small><code>${esc(receipt.request_event)}</code><small>回复事件</small><code>${esc(receipt.reply_event)}</code></details>`
          : ""
      }`,
    );
  };
  return `${kv("执行来源", tag(model.space ? "Hagency Space" : "Hagency 房间", "blue") + "　agent-spec 2.0")}
    ${role("实现者", r.order.agents.implementer, r.build?.agent)}
    ${role("审查者", r.order.agents.reviewer, r.review?.agent)}`;
}

function teamPanel() {
  if (model.showcase)
    return `<section class="panel roster">
      <div class="between"><h2>Hagency 分工顺序</h2>${tag("演示 · 不派工", "orange")}</div>
      <p>先完成 DEMO-01 的公共导航和版本核对，再按 02 到 05 的顺序逐项验证。这里展示独立实现和既有服务回执，不会在 Hagency 创建任务。</p>
      <div class="order-roles">
        <div><small>1 · 协调者与 Human</small><strong>建单，等待本人确认 Spec</strong></div>
        <div><small>2 · Implementer</small><strong>按同一份 Spec 交界面与测试</strong></div>
        <div><small>3 · Reviewer 与 Human</small><strong>独立审查，再实机验收</strong></div>
      </div>
    </section>`;
  const lab = model.mode === "rehearsal";
  const selection = model.agents;
  const obs = roomObservation;
  const title = model.space ? "Hagency 工作空间" : selection ? "Hagency 房间 Agent" : lab ? "本地演练队伍" : "独立模型适配器";
  const summary = productionProject()
    ? "只在指定 Space 的项目会话中提及协调者。确认人审核本次 Spec 后，两位已授权的 Agent 依次实现与审查。合入 PR 并核对源码后才可发布。"
    : model.space
    ? "工作目录沿用 Hagency 的 Space 设置。在该空间内有权限且两位 Agent 都在的项目会话里，只 @ 协调者。审批和结果会回到原会话。"
    : selection
    ? "只在指定房间点名协调者。确认 Spec 后，工坊依次派给实现者和审查者。"
    : lab
      ? "本实例使用参考实现和规则审查。你可以预览五份需求，演练不会派给真实 Agent。"
      : "本实例的实现与审查由工坊适配器执行。使用房间 Agent 时，请启动已配置两位成员的新实例。";
  const roles = [
    ["协调者", model.coordinator || "未接入 Hagency", "coordinator"],
    ["实现者", selection?.implementer || (lab ? "参考实现" : "工坊模型"), "implementer"],
    ["审查者", selection?.reviewer || (lab ? "规则审查" : "工坊模型"), "reviewer"],
  ];
  const state = !selection
    ? tag("未接入 Hagency 队伍", "orange")
    : !obs
      ? tag("已配置 · 待核对", "blue")
      : obs.ok
        ? tag("绑定已核对", "green")
        : tag("绑定不可用", "red");
  return `<section class="panel roster">
    <div class="between"><div class="row"><h2>${title}</h2>${state}</div>
      ${model.space || model.room ? btn("roster", checkingAgents ? "核对中…" : model.space ? "核对工作空间" : "核对房间绑定") : ""}</div>
    <p>${summary}</p>
    <div class="order-roles">${roles
      .map(([label, id, key]) => {
        const member = obs?.agents?.[key];
        return `<div><small>${label}</small><strong>${esc(member?.displayName || id)}</strong>${member ? `<code>${esc(id)}</code>` : ""}</div>`;
      })
      .join("")}</div>
    ${model.space ? `<div class="metadata"><span>Space　<code>${esc(model.space)}</code></span><span>项目　<code>${esc(model.hagency_project)}</code></span><span>确认人　<code>${esc(model.owner)}</code></span><span>工作目录　<code>${esc(obs?.agents?.projectFolder || "由 Hagency 执行端解析")}</code></span></div>` : model.room ? `<div class="metadata"><span>项目房间　<code>${esc(model.room)}</code></span><span>确认人　<code>${esc(model.owner)}</code></span></div>` : ""}
    ${
      obs
        ? `<div class="room-result" role="status">${time(obs.checked_ms)}　${
            obs.ok
              ? selection
                ? model.space
                  ? `已核对空间内的两位 Agent。当前有 ${Number(obs.agents.readyRooms)} 个会话可派工。设备能否接单以实际回复为准。`
                  : "已确认两位成员均在房间且绑定有效。执行设备能否接单，以实际回复为准。"
                : `协调账号在项目房间可见 ${obs.agents.available?.length ?? 0} 位 Agent。此操作不更改绑定。`
              : esc(
                  obs.reason === "Hagency HTTP 401 domain_object_not_authorized"
                    ? "项目未登记或身份无权访问，请在 Hagency 核对。"
                    : obs.reason,
                )
          }</div>`
        : ""
    }
  </section>`;
}

function agentsView() {
  const brief = activeBrief();
  if (!brief)
    return teamPanel() + '<section class="panel empty">当前项目没有匹配的界面需求模板。</section>';
  const rows = projectBriefs();
  const live = !!brief.production;
  const task = model.runs.find((r) => (live ? !r.ui : r.ui) && r.project === brief.id);
  const evidence = live
    ? `<h3>受保护的业务基线</h3>
       <p>${esc(brief.repo)} · ${esc(brief.branch)}</p><code>${esc(brief.baseline)}</code>
       <details><summary>展开完整需求和提案摘要</summary>
       <pre>${esc(brief.production.proposal)}</pre><code>${esc(brief.production.proposal_digest)}</code></details>`
    : "";
  return `${teamPanel()}
    <div class="order-grid">
      <section class="panel order-list"><div class="between"><h3>${live ? "项目需求" : "UI 需求"}</h3>${tag(`${rows.length} 个项目`)}</div>
        ${rows
          .map(
            (
              b,
            ) => `<button type="button" data-brief="${esc(b.id)}" aria-pressed="${b.id === brief.id}">
          <code>${esc(b.id)}</code><b>${esc(b.label)}</b></button>`,
          )
          .join("")}
      </section>
      <article class="panel order-brief">
        <div class="between"><span class="row"><code>${esc(brief.id)}</code>${tag("agent-spec 2.0", "blue")}</span>
          ${task ? `<button type="button" class="btn" data-order-run="${task.id}">查看工单</button>` : tag(live ? "项目提案" : "需求模板")}</div>
        <div class="between"><h2>${esc(brief.label)}</h2>
          ${!live && model.runs.some((r) => r.project === brief.id && !r.ui && ["complete", "rolled_back"].includes(r.stage)) ? `<button type="button" class="btn" data-app-project="${esc(brief.id)}">打开应用</button>` : ""}
        </div>
        <p>${esc(brief.goal)}</p>
        <h3>接口与操作范围</h3><p>${esc(brief.api)}</p>
        ${evidence}
        <h3>${live ? "验收、回退和交付" : "待演示的操作"}</h3><ol>${brief.tests.map((s) => `<li>${esc(s)}</li>`).join("")}</ol>
        <div class="dispatch-body">
          <div class="between"><b>${model.agents ? "在 Hagency 发起" : "需求正文预览"}</b>
            ${btn("brief-copy", model.agents ? "复制派工消息" : "复制需求正文", "primary", "copy")}</div>
          <p id="brief-text">${esc(orderText(brief))}</p>
          <small>${model.space ? "请在该 Space 的项目会话中从 @ 列表选中协调者，发送后等待 Spec 审批卡。" : model.agents ? "在项目房间发送这一条消息，等审批卡出现后再确认。无需再点名其他 Agent。" : "当前只可准备需求。配置 Hagency 队伍后，消息将自动带上协调账号。"} 复制不会发送。</small>
        </div>
      </article>
    </div>`;
}

async function checkRoom() {
  if (!key()) return login(checkRoom);
  if (checkingAgents) return;
  checkingAgents = true;
  render();
  try {
    roomObservation = await api("/api/agents/check", {});
  } catch (error) {
    roomObservation = null;
    toast(error.message);
  } finally {
    checkingAgents = false;
    render();
  }
}

function reviewStatus(r) {
  return { approve: "通过", reject: "退回", blocked: "暂停" }[r.review?.verdict] || "等待";
}

function milestoneStatus() {
  const checks = model.delivery_checks;
  if (!checks) return "待核对";
  if (checks.unavailable) return "证据待核对";
  return checks.automatic_passed ? "自动检查通过" : "检查未通过";
}

function checksSummary(r) {
  if (!r.order || !r.build) return "";
  const checks = model.delivery_checks;
  if (!checks || checks.unavailable) {
    return kv(
      "agent-spec",
      tag("证据待核对", "red") + "　文件缺失或与本轮记录不一致，请检查原始报告。",
    );
  }
  const titles = {
    binding: "身份与版本",
    scope: "文件范围",
    syntax: "语法检查",
    locked_tests: "冻结测试",
    blackbox: "黑盒用例",
  };
  const labels = {
    pass: ["通过", "green"],
    fail: ["未通过", "red"],
    pending: ["待演示", "orange"],
  };
  const passed = checks.items.filter((i) => i.verdict === "pass").length;
  const counted = checks.items.length - checks.manual_pending;
  const pending = checks.manual_pending ? `　${checks.manual_pending} 项待演示` : "";
  const when = checks.round === r.round ? "" : "上轮 · ";
  return kv(
    "agent-spec",
    `<details class="milestone-checks">
    <summary>${when}${esc(checks.version)}　自动通过 ${passed}/${counted}${pending}</summary>
    <ul>${checks.items.map((item) => `<li>${tag(...(labels[item.verdict] || ["待核对", "orange"]))}<span>${item.key ? `<b>${esc(titles[item.key] || item.key)}</b>　` : ""}${esc(item.text)}</span></li>`).join("")}</ul>
  </details>`,
  );
}
