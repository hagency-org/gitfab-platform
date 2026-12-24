"use strict";
const $ = (id) => document.getElementById(id);
const tab = crypto.randomUUID();
const statuses = {
  unknown: ["正在探测", ""],
  matched: ["版本一致", "good"],
  mismatch: ["版本不符", "bad"],
  clock: ["时间偏差过大", "warn"],
  offline: ["实例离线", "bad"],
  unreachable: ["无法连接执行机", "bad"],
  expired: ["探测已过期", "warn"],
};
const fmt = new Intl.DateTimeFormat("zh-CN", {
  month: "2-digit",
  day: "2-digit",
  hour: "2-digit",
  minute: "2-digit",
  second: "2-digit",
  hourCycle: "h23",
});
const time = (value) => (value ? fmt.format(new Date(value)) : "尚无记录");
const short = (v) => v.replace(/^sha256:/, "").slice(0, 8);
const current = (p) => p.newTask?.active ?? p.base;
const advanced = (p) => !!p.newTask && p.newTask.state !== "rolled_back";
const stages = { released: "正式版本", rolled_back: "已回退", restored: "已恢复" };
const provider = (p) => (p.backend === "gitcode" ? "GitCode" : "GitHub");
const elt = (name, cls, ...children) => {
  const node = document.createElement(name);
  if (cls) node.className = cls;
  node.append(...children);
  return node;
};
const button = (label, action, cls = "outline") => {
  const b = elt("button", cls, label);
  b.type = "button";
  b.addEventListener("click", action);
  return b;
};
const code = (value) => elt("code", "", String(value));
const note = (value) => elt("div", "note", value);
const group = (...elements) => elt("div", "actions", ...elements);
const tag = (text, cls) => elt("span", "tag " + cls, text);
// Archive membership and a runtime probe are independent of the coordinator journal.
function workshopProgress(board, data, elapsed, replay = false) {
  const rows = data?.live?.items;
  if (
    replay || !Number.isFinite(elapsed) || elapsed < 0 || elapsed > 60000 ||
    data?.ok !== true || !board?.signature || data.live?.board !== board.signature ||
    !Array.isArray(rows) || rows.length !== board.projects.length ||
    rows.some((r, i) =>
      !r || r.id !== board.projects[i].id || !Number.isSafeInteger(r.version) ||
      r.version < 0 || (r.stage === "empty") !== (r.version === 0) ||
      typeof r.status !== "string" || !r.status || typeof r.stage !== "string" ||
      !/^[a-z_]+$/.test(r.stage) || (r.stage === "complete") !== (r.status === "已交付")
    )
  ) return null;
  return { rows, done: rows.filter((r) => r.stage === "complete").length };
}
function showWorkshop(board, data, elapsed, replay = false) {
  const live = workshopProgress(board, data, elapsed, replay);
  const total = $("completed");
  total.parentElement.hidden = !!replay || data?.live === undefined;
  if (live) total.replaceChildren(String(live.done), elt("small", "", "/ " + live.rows.length));
  else total.textContent = "—";
  for (const [i, p] of board.projects.entries()) {
    const el = $("workshop-" + p.id);
    const row = live?.rows[i];
    el.hidden = !row;
    el.textContent = row ? row.status + (row.version ? " · v" + row.version : "") : "";
    el.classList.toggle("good", row?.stage === "complete");
    el.classList.toggle("warn", ["manual", "awaiting_spec", "needs_revision"].includes(row?.stage));
  }
  return live;
}
function theme(next) {
  const dark = next === "dark";
  document.documentElement.dataset.theme = next;
  $("theme").textContent = dark ? "浅色模式" : "深色模式";
  $("theme").setAttribute("aria-label", "切换到" + $("theme").textContent);
}
theme(
  localStorage.getItem("delivery-theme") ||
    (document.body.classList.contains("monitor") ||
    matchMedia("(prefers-color-scheme:dark)").matches
      ? "dark"
      : "light"),
);
$("theme").onclick = () => {
  const next = document.documentElement.dataset.theme === "dark" ? "light" : "dark";
  theme(next);
  localStorage.setItem("delivery-theme", next);
};
async function api(body, endpoint = "delivery", signal) {
  const response = await fetch("/api/" + endpoint, {
    method: "POST",
    cache: "no-store",
    credentials: "omit",
    redirect: "error",
    headers: { "Content-Type": "application/json", "X-GitFab-Tab": tab },
    body: JSON.stringify(body),
    signal: signal || AbortSignal.timeout(body.op === "status" ? 12000 : 70000),
  });
  if (!response.ok) throw new Error("工坊请求失败，请检查连接、访问地址和输入长度。");
  const reply = await response.json();
  if (!reply.ok) throw new Error(reply.error);
  return reply;
}

const skip = document.querySelector("a.skip");
skip.addEventListener("click", (e) => {
  const target = $(skip.hash.slice(1));
  if (target) {
    e.preventDefault();
    target.focus({ preventScroll: true });
    target.scrollIntoView({ block: "start" });
  }
});
function connectTabs(id) {
  $("deliveryLink").href = "/#" + id;
  $("monitorLink").href = "/monitor#" + id;
}
