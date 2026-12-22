"use strict";

const $ = (id) => document.getElementById(id);
const query = new URL(location.href).searchParams;
const key = () => sessionStorage.getItem("gitfab-operator");
const escape = (value) =>
  String(value ?? "").replace(
    /[&<>"']/g,
    (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c],
  );
const clock = (value) => new Date(value).toLocaleTimeString("zh-CN", { hour12: false });
const title = ["健康与版本", "任务清单", "Markdown 检查", "发布说明", "Token 账本"];
const shapes = [
  "M2 12h5l3-8 4 16 3-8h5",
  "M4 6l1.5 1.5L8.5 4M12 6h9M4 13l1.5 1.5 3-3.5M12 13h9M4 19h3m5 0h9",
  "M3 5h18v14H3zM6 15V9l3 3 3-3v6m4-6v6m-2-2 2 2 2-2",
  "M4 4h8l9 9-8 8-9-9V4zm4 4h.01M12 12l4 4",
  "M4 4h16v16H4zM8 4v16m3-12h6m-6 4h4m-4 4h5",
];
const ico = (path) =>
  `<svg aria-hidden="true" width="20" height="20" viewBox="0 0 24 24"><path d="${path}"/></svg>`;
const badge = (message, tone = "") => `<span class="pill ${tone}">${escape(message)}</span>`;
let timer;
const say = (message) => {
  clearTimeout(timer);
  $("toast").textContent = message;
  $("toast").hidden = false;
  timer = setTimeout(() => ($("toast").hidden = true), 3400);
};
const notice = (message = "") => {
  $("notice").hidden = !message;
  $("notice").textContent = message;
};
function account() {
  $("account").textContent = key() ? "操作员 · 退出" : "操作员登录";
}
async function request(path, data, token = key(), keepalive = false) {
  const config = { cache: "no-store", redirect: "error", credentials: "omit", keepalive };
  if (data)
    Object.assign(config, {
      method: "POST",
      headers: { "Content-Type": "application/json", Authorization: "Bearer " + (token || "") },
      body: JSON.stringify(data),
    });
  const reply = await fetch(path, config).catch(() => {
    throw Error("无法连接工坊。请检查本机连接，恢复后重试。");
  });
  if (reply.status === 403) {
    if (token === key()) sessionStorage.removeItem("gitfab-operator");
    account();
    throw Error("操作凭据无效或已过期，请重新登录。");
  }
  if (!reply.ok) throw Error("操作失败。请核对回执、服务状态及输入，再重试。");
  return reply.json();
}
const dialog = $("login");
let pending;
async function authorize() {
  if (key()) return;
  if (dialog.open) throw Error("请先完成登录。");
  $("error").textContent = "";
  $("token").value = "";
  dialog.showModal();
  $("token").focus();
  return new Promise((resolve, reject) => {
    pending = { resolve, reject };
  });
}
dialog.addEventListener("close", () => {
  $("token").value = "";
  if (pending) pending.reject(Error("尚未登录，操作未执行。"));
  pending = null;
});
$("cancel").onclick = () => dialog.close();
dialog.querySelector("form").onsubmit = async (event) => {
  event.preventDefault();
  const t = $("token").value.trim();
  const btn = dialog.querySelector("[type=submit]");
  btn.disabled = true;
  try {
    await request("/api/login", {}, t);
    if (!dialog.open || !pending) return;
    sessionStorage.setItem("gitfab-operator", t);
    $("token").value = "";
    account();
    const proceed = pending.resolve;
    pending = null;
    dialog.close();
    say("已登录演示操作端");
    proceed();
  } catch (err) {
    $("error").textContent = err.message;
  } finally {
    btn.disabled = false;
  }
};
$("account").onclick = () => {
  if (key()) {
    window.dispatchEvent(new Event("end-demo-session"));
    sessionStorage.removeItem("gitfab-operator");
    account();
    say("已退出");
  } else authorize().catch(() => {});
};

function buildRuntime(state, selected) {
  const { id, project, version } = selected;
  const app = {
    run: id,
    project,
    version,
    escape,
    badge,
    clock,
    say,
    ico,
    authorize,
    hasOperator: () => !!key(),
    data: null,
  };
  const tell = (message) => {
    $("connect").innerHTML = message;
  };
  app.inspect = async () => {
    $("refresh").disabled = true;
    try {
      const info = await request("/api/runtime?run=" + encodeURIComponent(id));
      if (info.run !== id || info.revision !== version || info.project !== project)
        throw Error("任务版本已更新，请重新打开本次交付。");
      const live = info.active;
      app.data = info;
      tell(
        badge(
          !live ? "服务不可用" : live.matches ? "运行正常" : "版本不符",
          !live ? "bad" : live.matches ? "ok" : "warn",
        ),
      );
      $("receipt-status").textContent =
        (selected.stage === "rolled_back" ? "回退至 " : "交付版本 ") + info.expected.tag;
      notice(
        !live
          ? "服务暂时不可用。请检查执行机，恢复后点击刷新。"
          : !live.matches
            ? `当前服务 ${live.tag} 与所选回执 ${info.expected.tag} 不一致。请切换到匹配的任务。`
            : "",
      );
      return info;
    } catch (error) {
      app.data = null;
      tell(badge("无法核对", "bad"));
      notice(error.message);
      throw error;
    } finally {
      $("refresh").disabled = false;
    }
  };
  async function invoke(body, closing) {
    if (!closing) {
      if (state.mode !== "rehearsal") throw Error("样例操作仅开放给隔离演练。");
      const check = await app.inspect();
      if (!check.active?.matches) throw Error("服务不可用或版本与回执不一致，未执行操作。");
      await authorize();
    }
    const result = await request(
      "/api/samples",
      { run: id, revision: version, ...body },
      key(),
      closing,
    );
    if (result.run !== id || result.revision !== version) throw Error("回执发生变化，结果不可用。");
    return result.result;
  }
  app.invoke = async (body, closing = false) => {
    if (closing) return invoke(body, true);
    $("account").disabled = true;
    try {
      return await invoke(body, false);
    } finally {
      $("account").disabled = false;
    }
  };
  app.sample = (kind, text) => app.invoke({ sample: kind, text });
  app.task = (task, text) => app.invoke({ task, text }, task.op === "close");
  return app;
}

async function main() {
  account();
  const state = await request("/api/state");
  const lab = state.mode === "rehearsal";
  $("environment").innerHTML = badge(lab ? "隔离演练" : "真实接入");
  if (state.showcase)
    $("login-hint").textContent =
      "使用演示专用凭据。它只允许跑样例和操作临时清单，不会更改工坊任务。凭据仅在本标签页保存。";
  const complete = state.runs.filter((r) => ["complete", "rolled_back"].includes(r.stage) && !r.ui);
  const byLink = query.get("run");
  const target = byLink ? complete.find((r) => r.id === byLink) : null;
  const pid = target?.project || query.get("project") || state.projects[0]?.id;
  $("count").textContent = state.projects.length;
  $("projects").innerHTML = [...state.projects]
    .sort((a, b) => a.id.localeCompare(b.id))
    .map(({ id }) => {
      const n = Number(id.slice(-2)) - 1;
      return `<a href="/apps?project=${id}" data-project="${id}" ${pid === id ? 'aria-current="page"' : ""}><span class="app-icon">${ico(shapes[n])}</span><span><small>${id}</small><strong>${title[n]}</strong></span></a>`;
    })
    .join("");
  if (byLink && !target) throw Error("这条工单没有可用的服务回执。请从项目列表重新选择。");
  if (!state.projects.some((p) => p.id === pid)) throw Error("未配置这个项目。");
  const index = Number(pid.slice(-2)) - 1;
  $("title").textContent = title[index];
  $("serial").textContent = pid;
  document.title = title[index] + " · GitFab";
  $("brief").href = "/?view=agents&order=" + pid;
  const list = complete.filter((r) => r.project === pid);
  if (!list.length) throw Error("暂无已交付或回退的服务。UI 提案不会生成运行回执。");
  let selected = target || list[0];
  if (!target) {
    // A task link is always exact. A project link prefers the current runtime.
    for (const candidate of list) {
      const result = await request("/api/runtime?run=" + encodeURIComponent(candidate.id)).catch(
        () => null,
      );
      if (result?.active?.matches) {
        selected = candidate;
        break;
      }
    }
  }
  const select = $("deliveries");
  for (const r of list)
    select.add(
      new Option(`${r.stage === "rolled_back" ? "回退" : "交付"} · ${r.id.slice(-8)}`, r.id),
    );
  select.value = selected.id;
  select.disabled = false;
  select.onchange = () => location.assign("/apps?run=" + encodeURIComponent(select.value));
  for (const [id, q] of [
    ["evidence", "view=audit&"],
    ["back-task", ""],
  ]) {
    $(id).href = "/?" + q + "run=" + encodeURIComponent(selected.id);
    $(id).hidden = false;
  }
  const runtime = buildRuntime(state, selected);
  $("footnote").textContent = lab
    ? "演练操作不会更改任务记录或计入正式验收。"
    : "真实交付只提供状态核对。";
  $("refresh").innerHTML = ico("M20 10a8 8 0 1 0-.83 6M20 4v6h-6") + "刷新";
  await runtime.inspect().catch(() => null);
  const mod = await import("/apps-file?name=" + pid);
  const root = $("canvas");
  root.replaceChildren();
  await mod.mount(root, runtime);
  $("refresh").onclick = async () => {
    try {
      await runtime.inspect();
      runtime.onRefresh?.();
    } catch {
      runtime.onRefresh?.();
    }
  };
}
main().catch((err) => {
  $("canvas").innerHTML = "";
  $("refresh").disabled = false;
  $("refresh").onclick = () => location.reload();
  $("connect").innerHTML = badge("未连接", "warn");
  notice(err.message);
});
