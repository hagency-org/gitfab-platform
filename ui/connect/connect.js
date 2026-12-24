"use strict";
const $ = (id) => document.getElementById(id);
const keyName = "gitfab-workspace-session";
const fragment = location.hash.slice(1);
if (location.hash) history.replaceState(null, "", location.pathname);
if (/^[a-f0-9]{64}$/.test(fragment)) sessionStorage.setItem(keyName, fragment);
const auth = sessionStorage.getItem(keyName);
const roles = ["owner", "coordinator"];
let state = {},
  spaces = [],
  channels = [],
  samples = [],
  pending = false,
  reloadTimer;
const selected = () => spaces.find((p) => p.space === $("space").value);
const actors = () => ({
  implementer: $("implementer").value,
  reviewer: $("reviewer").value,
  ...($("reviewRoom").value ? { review_room: $("reviewRoom").value } : {}),
});
function routeStatus({ implementer, reviewer, review_room }) {
  if (!implementer || !reviewer) return [false, "请先选择两位 Agent，再核对房间分工。"];
  if (implementer === reviewer) return [false, "实现与审查需要不同的 Agent。"];
  const has = (channel, id) => channel.agents.includes(id);
  if (!review_room) {
    const together = channels.filter((r) => has(r, implementer) && has(r, reviewer));
    if (channels.length && !together.length)
      return [false, "两位 Agent 没有共同的可用房间。请另选审查房间或调整成员。"];
    return [true, "需求、实现和审查都在原房间。启用时会再次核对成员权限。"];
  }
  const dest = channels.find((r) => r.id === review_room);
  if (!dest || !has(dest, reviewer)) return [false, "所选审查房间没有这位审查 Agent。"];
  const sources = channels.filter((r) => r.id !== review_room && has(r, implementer));
  if (!sources.length) return [false, "实现 Agent 还需加入另一个可用的交付房间。"];
  const from = sources.length === 1 ? sources[0].name || sources[0].id : sources.length + " 个交付房间";
  return [true, "从「" + from + "」发起。审查房间只接收审查任务，返工和交付回到原房间。"];
}
const ready = () => roles.every((r) => state[r]?.mxid);
const display = (id, text) => {
  $(id).textContent = text || "";
  $(id).hidden = !text;
};
const options = (id, text, list = []) => {
  const el = $(id);
  el.replaceChildren(new Option(text, ""), ...list.map(([key, label]) => new Option(label, key)));
  el.disabled = list.length === 0;
};
function updateButtons() {
  const { implementer, reviewer } = actors();
  const [available, description] = routeStatus(actors());
  $("routeInfo").textContent = description;
  $("enable").disabled =
    pending ||
    !ready() ||
    state.active ||
    !selected() ||
    !implementer ||
    !reviewer ||
    !available;
  $("reload").disabled = pending || !state.owner?.mxid || !!state.active;
  for (const id of ["space", "implementer", "reviewer", "reviewRoom"]) {
    $(id).disabled = pending || $(id).options.length < 2 || !!state.active;
  }
  for (const b of document.querySelectorAll("article button, #refresh, #stop")) b.disabled = pending;
}
async function api(action, fields = {}) {
  if (!auth) throw Error("请使用“配置 Hagency Space”工具打开此私有页面。");
  const result = await fetch("/api/connect", {
    method: "POST",
    cache: "no-store",
    credentials: "omit",
    headers: {
      "Content-Type": "application/json",
      Authorization: "Bearer " + auth,
      "X-GitFab-Setup": "1",
    },
    body: JSON.stringify({ action, ...fields }),
  });
  if (result.status === 403) throw Error("请使用“配置 Hagency Space”工具重新进入配置页。");
  if (!result.ok) throw Error("配置服务正在处理请求，请稍后刷新。");
  const data = await result.json();
  if (!data.ok) throw Error(data.error || "操作未完成，请刷新状态。");
  return data;
}
async function perform(message, handler) {
  if (pending) return;
  pending = true;
  display("error", "");
  display("busy", message);
  updateButtons();
  try {
    await handler();
  } catch (error) {
    display("error", error.message);
  } finally {
    pending = false;
    display("busy", "");
    updateButtons();
  }
}
function example() {
  const choice = samples.find((p) => p.id === $("demo").value);
  if (!choice) return;
  $("mention").textContent = state.coordinator?.mxid || "@工坊账号（示例）";
  $("body").textContent = choice.id + " UI " + choice.goal;
  $("copy").textContent = "复制需求正文";
}
function newNode(tag, text) {
  const node = document.createElement(tag);
  node.textContent = text;
  return node;
}
function account(role) {
  const root = $(role);
  const r = state[role] || {};
  root.replaceChildren();
  function button(action, text) {
    const b = newNode("button", text);
    if (action !== "start") b.className = "text";
    b.onclick = () => {
      if (
        action === "forget" &&
        !confirm("从 mini 移除此身份的工坊授权？如需注销设备，请另到 Hagency 账号设置操作。")
      )
        return;
      perform("正在核对 Hagency 授权…", async () => {
        if (action === "start") {
          const result = await api("start", { role });
          render(result);
        } else {
          await api(action, { role });
          await refresh();
        }
      });
    };
    root.append(b);
  }
  if (r.mxid) {
    const mark = newNode("div", "已授权");
    mark.className = "ok";
    root.append(mark, newNode("code", r.mxid));
    if (!state.active) button("forget", "更换身份");
  } else if (r.pending) {
    const link = new URL(r.pending.href);
    if (
      link.origin !== state.origin ||
      link.protocol !== "https:" ||
      !link.pathname.startsWith("/auth/")
    )
      throw Error("请核对办公室授权地址。");
    const a = newNode("a", "打开 Hagency 官方授权页 ↗");
    a.target = "_blank";
    a.rel = "noreferrer noopener";
    a.href = link.href;
    root.append(newNode("small", "核对设备码，授权后自动刷新"), newNode("code", r.pending.code), a);
    const copy = newNode("button", "复制授权网址");
    copy.className = "text";
    copy.onclick = async () => {
      try {
        await navigator.clipboard.writeText(link.href);
        copy.textContent = "已复制，请在隐私窗口打开";
      } catch {
        display("error", "请右键点击官方授权页链接，选择复制链接地址。");
      }
    };
    root.append(copy);
    button("cancel", "取消本次授权");
  } else {
    button("start", role === "owner" ? "连接我的账号" : "连接工坊专用账号");
  }
}
function render(next) {
  state = next;
  const a = state.active;
  $("active").hidden = !a;
  $("setup").hidden = !!a;
  $("status").textContent = a
    ? a.ready
      ? "工作空间已连接"
      : "等待连接"
    : ready()
      ? "等待选择 Space"
      : "待授权";
  $("status").classList.toggle("ok", !!a?.ready);
  roles.forEach(account);
  $("serviceState").textContent =
    state.coordinator?.mxid || (state.coordinator?.pending ? "等待授权" : "待管理员连接");
  if (state.coordinator?.pending) $("admin").open = true;
  if (!a && state.owner?.mxid && !ready()) $("status").textContent = "个人账号已连接";
  example();
  if (a) {
    $("activeName").textContent = a.name;
    $("live").textContent = a.ready
      ? "监听中。请从此 Space 发起 UI 需求。"
      : "已保存所选 Space，尚未连接。请检查权限或刷新状态。";
    $("activeMeta").textContent = [
      a.space,
      a.project,
      a.folder || "目录由执行端解析",
      "实现 " + a.implementer,
      "审查 " + a.reviewer,
      a.review_room ? "独立审查房间 " + a.review_room : "原房间审查",
    ].join("　·　");
    $("liveLink").hidden = $("monitorLink").hidden = !a.ready;
  }
  clearTimeout(reloadTimer);
  const wait = roles.find((role) => state[role]?.pending);
  if (wait || (a && !a.ready)) {
    reloadTimer = setTimeout(() => {
      if (pending) {
        render(state);
        return;
      }
      perform("", async () => {
        let response;
        try {
          response = wait ? await api("poll", { role: wait }) : await api("state");
        } catch (error) {
          render(await api("state"));
          if (!state.active && state.owner?.mxid && !roles.some((r) => state[r]?.pending))
            await loadSpaces();
          throw error;
        }
        render(response);
        if (!response.active && state.owner?.mxid && !roles.some((r) => state[r]?.pending))
          await loadSpaces();
      });
    }, 5000);
  }
}
function clearTeam(label = "先选择 Space") {
  channels = [];
  options("reviewRoom", "在发起需求的房间审查");
  for (const id of ["implementer", "reviewer"]) options(id, label);
  $("teamInfo").textContent = "请选择两位不同的 Agent。";
  $("spaceInfo").textContent = "工作目录由 Hagency 在执行设备上解析。此处无需填写路径或房间 ID。";
}
async function loadSpaces() {
  clearTeam();
  spaces = [];
  options("space", "读取共同可用的 Space…");
  const list = await api("spaces");
  if (list.waiting) {
    options(
      "space",
      list.personal
        ? "我有 " + list.personal + " 个项目空间，等待管理员接入工坊"
        : "当前账号没有已启用的 Agent 空间",
    );
    $("spaceInfo").textContent = list.personal
      ? "个人授权已完成。管理员连接工坊账号后，即可选择双方共同可访问的 Space。"
      : "在 Desktop 点 ＋ → 创建空间或聊天室 → Agent 空间。已有普通 Space 可从“管理空间”登记为 Agent 项目，然后刷新。";
    return;
  }
  spaces = list.spaces;
  options(
    "space",
    spaces.length ? "请选择 Hagency Space" : "还没有共同可用的 Space",
    spaces.map((p) => [p.space, p.name + "  ·  " + p.space]),
  );
  if (!spaces.length)
    $("spaceInfo").textContent = "请在 Hagency 创建或启用项目 Space，邀请协调账号加入后刷新列表。";
}
async function refresh() {
  spaces = [];
  clearTeam();
  options("space", "连接个人账号后核对工作空间");
  render(await api("state"));
  if (state.owner?.mxid && !state.active && !roles.some((r) => state[r]?.pending)) await loadSpaces();
}
$("space").onchange = () =>
  perform("正在核对工作空间及 Agent 权限…", async () => {
    clearTeam();
    const p = selected();
    if (!p) return;
    const team = await api("team", { project: p.project, space: p.space });
    channels = team.channels || [];
    options(
      "reviewRoom",
      "在发起需求的房间审查",
      channels.map((r) => [r.id, (r.name || "未命名房间") + "  ·  " + r.id]),
    );
    $("spaceInfo").textContent =
      p.project + "　·　工作目录　" + (team.folder || "由 Hagency 执行端解析");
    const roleNames = { implementer: "实现", reviewer: "审查" };
    const list = team.people.map((m) => [
      m.id,
      m.name +
        "  ·  " +
        m.id +
        (roleNames[m.suggested_role] ? "  ·  建议" + roleNames[m.suggested_role] : ""),
    ]);
    let suggested = 0;
    for (const id of ["implementer", "reviewer"]) {
      options(id, "请选择 Agent", list);
      const same = team.people.filter((m) => m.suggested_role === id);
      if (same.length === 1) {
        $(id).value = same[0].id;
        suggested++;
      }
    }
    $("teamInfo").textContent =
      list.length < 2
        ? "当前可见 " +
          list.length +
          " 位可用 Agent。请在 Hagency 核对项目会话成员、Agent 状态和访问权限。"
        : suggested
          ? "已按名称预选 " + suggested + " 个角色。请核对身份，可手动调整。启用后按所选账号派工。"
          : "共 " + list.length + " 位可用 Agent。请选择分工，启用时会复核两位成员的权限。";
  });
$("reviewRoom").onchange = $("implementer").onchange = $("reviewer").onchange = () => {
  const { implementer, reviewer } = actors();
  display("error", implementer && implementer === reviewer ? "实现与审查需要不同的 Agent。" : "");
  updateButtons();
};
$("refresh").onclick = () => perform("正在刷新…", refresh);
$("reload").onclick = () => perform("正在读取 Space…", loadSpaces);
$("enable").onclick = () =>
  perform("正在复核权限并启用工作空间…", async () => {
    const p = selected();
    render(await api("enable", { project: p.project, space: p.space, ...actors() }));
  });
$("stop").onclick = () => {
  if (confirm("停用此 Space 的工坊监听？已保存的任务和授权会保留。"))
    perform("正在停用…", async () => {
      await api("stop", { space: state.active.space });
      await refresh();
    });
};
$("demo").onchange = example;
$("copy").onclick = async () => {
  try {
    await navigator.clipboard.writeText($("body").textContent);
    $("copy").textContent = "已复制正文，请在 Desktop 里 @ 协调账号";
  } catch {
    display("error", "浏览器未授权复制，请选中上方正文复制。");
  }
};
perform("正在连接 mini…", async () => {
  samples = await (await fetch("/orders.json")).json();
  $("demo").replaceChildren(...samples.map((b) => new Option(b.id + "  " + b.label, b.id)));
  example();
  await refresh();
});
