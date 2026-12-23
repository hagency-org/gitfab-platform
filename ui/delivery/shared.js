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
