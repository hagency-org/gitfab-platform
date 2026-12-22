"use strict";
const $ = (id) => document.getElementById(id);
const nodes = new Map(),
  runtime = new Map(),
  state = new Map();
const tab = crypto.randomUUID();
let board,
  selected,
  pane = "app",
  refreshing = false,
  lastResponse = 0;
const statuses = {
  unknown: ["正在探测", ""],
  matched: ["版本一致", "good"],
  mismatch: ["版本不符", "bad"],
  clock: ["时间偏差过大", "warn"],
  offline: ["实例离线", "bad"],
  unreachable: ["无法连接执行机", "bad"],
  expired: ["探测已过期", "warn"],
};
const branches = { open: "待合入", merged: "已合入", closed: "已关闭" };
const native = {
  passed: "原生 CI 通过",
  missing: "原生 CI 未回报",
  failed: "原生 CI 失败",
  unbound: "CI 提交未匹配",
  unknown: "原生 CI 未确定",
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
const short = (v) => v.slice(0, 8);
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
function card(title, description) {
  const n = elt("article", "surface card", elt("h3", "", title));
  if (description) n.append(elt("p", "", description));
  return n;
}
function pairs(rows) {
  return elt(
    "dl",
    "",
    ...rows.map(([label, value]) => elt("div", "", elt("dt", "", label), elt("dd", "", value))),
  );
}
function detail(title, value) {
  return elt(
    "details",
    "",
    elt("summary", "", title),
    elt("pre", "", typeof value === "string" ? value : JSON.stringify(value, null, 2)),
  );
}
function prLink(p, label) {
  const a = elt("a", "pr", label || provider(p) + " #" + p.candidate.pr);
  a.href = p.candidate.url;
  a.target = "_blank";
  a.rel = "noopener noreferrer";
  return a;
}
function theme(next) {
  const dark = next === "dark";
  document.documentElement.dataset.theme = next;
  $("theme").textContent = dark ? "浅色模式" : "深色模式";
  $("theme").setAttribute("aria-label", "切换到" + $("theme").textContent);
}
theme(
  localStorage.getItem("delivery-theme") ||
    (matchMedia("(prefers-color-scheme:dark)").matches ? "dark" : "light"),
);
$("theme").onclick = () => {
  const next = document.documentElement.dataset.theme === "dark" ? "light" : "dark";
  theme(next);
  localStorage.setItem("delivery-theme", next);
};
async function api(body) {
  const response = await fetch("api/delivery", {
    method: "POST",
    cache: "no-store",
    credentials: "omit",
    redirect: "error",
    headers: { "Content-Type": "application/json", "X-GitFab-Tab": tab },
    body: JSON.stringify(body),
    signal: AbortSignal.timeout(body.op === "status" ? 12000 : 70000),
  });
  if (!response.ok) throw new Error("工坊请求失败，请检查连接、访问地址和输入长度。");
  const reply = await response.json();
  if (!reply.ok) throw new Error(reply.error);
  return reply;
}

function count(id, n, all) {
  $(id).replaceChildren(String(n), elt("small", "", "/ " + all));
}
function createTable() {
  const rows = board.projects;
  $("space").textContent = board.space;
  $("room").textContent = board.room;
  $("via").textContent = "协调账号 " + board.office + " · 私有空间";
  $("explain").textContent = "选择项目操作历史版本，核对代码和测试，再查看下一项需求。";
  count("merged", rows.filter((p) => p.candidate.state === "merged").length, rows.length);
  count("released", rows.filter((p) => p.newTask?.receipt).length, rows.length);
  $("forgeStamp").textContent =
    "代码平台快照 " + time(Math.min(...rows.map((p) => Date.parse(p.candidate.read))));
  for (const p of rows) {
    const b = p.base,
      c = p.candidate;
    const icon = elt("span", "index", p.id.slice(-2));
    const choose = button("", () => select(p, "app", true), "pick");
    choose.append(icon, p.title);
    choose.setAttribute("aria-controls", "panel");
    choose.setAttribute("aria-label", "打开 " + p.id + " " + p.title);
    const badge = elt("span", "signal", "正在探测");
    const phase = elt(
      "small",
      c.state === "open" ? "warn" : "",
      branches[c.state] + " · " + short(c.sha),
    );
    const row = elt(
      "div",
      "cols project",
      choose,
      elt("div", "", badge, elt("small", "", code(b.tag))),
      elt("div", "", prLink(p), phase),
      elt(
        "div",
        "",
        elt("span", "check", "Linux " + c.tests.length + "/" + c.tests.length),
        elt("small", c.native === "failed" ? "bad" : "", native[c.native]),
      ),
      elt("div", "", c.title, elt("small", "", c.before ? "待发起 · 新增 0/2" : "待发起")),
    );
    row.dataset.project = p.id;
    row.onclick = (e) => {
      if (!e.target.closest("a,button") && !getSelection().toString()) select(p, "app", true);
    };
    nodes.set(p.id, { row, choose, badge });
    state.set(p.id, {});
    $("rows").append(row);
  }
  $("matrix").hidden = $("panel").hidden = false;
}
function select(p, view, scroll = false) {
  selected = p;
  pane = view;
  if (location.hash !== "#" + p.id) history.replaceState(null, "", "#" + p.id);
  for (const [id, parts] of nodes) {
    parts.row.classList.toggle("active", id === p.id);
    parts.choose.setAttribute("aria-pressed", String(id === p.id));
  }
  for (const b of document.querySelectorAll("[data-pane]"))
    b.setAttribute("aria-pressed", String(b.dataset.pane === pane));
  $("index").textContent = p.id.slice(-2);
  $("heading").textContent = p.title;
  document.title = p.title + " · GitFab 项目交付";
  render();
  if (scroll && $("panel").getBoundingClientRect().top + 285 > innerHeight) {
    $("panel").scrollIntoView({ block: "start" });
    $("panel").focus({ preventScroll: true });
  }
}
document
  .querySelectorAll("[data-pane]")
  .forEach((b) => (b.onclick = () => select(selected, b.dataset.pane)));
window.addEventListener("hashchange", () => {
  const p = board?.projects.find((p) => "#" + p.id === location.hash);
  if (p) select(p, "app", true);
});
function statusOf(id) {
  return runtime.get(id) || { state: "unknown" };
}
function ready(p) {
  return statusOf(p.id).state === "matched" && Date.now() - lastResponse < 60000;
}
function paintStatus() {
  if (!board) return;
  let online = 0;
  for (const p of board.projects) {
    const row = statusOf(p.id);
    const [text, tone] = statuses[row.state] || statuses.unreachable;
    const badge = nodes.get(p.id).badge;
    badge.className = "signal " + tone;
    badge.textContent = text;
    if (row.state === "matched") online++;
  }
  count("up", online, board.projects.length);
  $("up").className = online === board.projects.length ? "good" : "warn";
  if (!selected) return;
  const block = $("live");
  if (block) block.replaceChildren(...liveContent(selected));
  const st = state.get(selected.id);
  document
    .querySelectorAll("[data-operation]")
    .forEach((b) => (b.disabled = st.busy || !ready(selected)));
}
async function refresh() {
  if (refreshing || !board) return;
  refreshing = true;
  $("refresh").disabled = true;
  $("refresh").textContent = "探测中…";
  try {
    const fresh = await api({ op: "status" });
    for (const r of fresh.items) runtime.set(r.id, r);
    lastResponse = Date.now();
    $("stamp").textContent = "运行探测 " + time(fresh.checked) + " · 每 30 秒更新";
  } catch {
    for (const p of board.projects)
      runtime.set(p.id, { state: "unreachable", lastSuccess: statusOf(p.id).lastSuccess });
    $("stamp").textContent = "探测服务不可达，请重新连接工坊。";
  } finally {
    refreshing = false;
    $("refresh").disabled = false;
    $("refresh").textContent = "重新探测";
    paintStatus();
  }
}
function liveContent(p) {
  const r = statusOf(p.id),
    [label, tone] = statuses[r.state] || statuses.unreachable;
  const informational =
    r.state === "matched"
      ? "已核对实例健康、完整提交和镜像摘要。"
      : "暂时关闭业务操作。请核对版本或重新探测。";
  const fields = [
    ["签名版本", code(p.base.tag)],
    ["当前版本", r.tag ? code(r.tag) : "未取得"],
    ["当前提交", r.sha ? code(r.sha) : "未取得"],
    ["上次一致", time(r.lastSuccess)],
  ];
  if (r.state === "mismatch")
    fields.push(
      ["预期提交", code(p.base.sha)],
      ["当前镜像", code(r.image || "未取得")],
      ["预期镜像", code(p.base.image)],
    );
  return [
    elt("div", "flex", elt("h3", "", "运行基线"), elt("span", "grow"), tag(label, tone)),
    note(informational),
    pairs(fields),
    group(
      button("查看核验依据", () => select(p, "proof"), "small"),
      button("下一项需求", () => select(p, "spec"), "small"),
    ),
  ];
}
function proofView(p) {
  const b = p.base,
    c = p.candidate;
  const left = card(
    "历史版本 · 已验签",
    "工坊先校验清单签名，再以独立的 Runner 公钥核对部署回执和软件物料清单。",
  );
  left.append(
    pairs([
      ["发布编号", code(b.release)],
      ["历史提交", code(b.sha)],
      ["部署时间", time(b.deployed)],
      ["执行记录", code(b.run)],
      ["黑盒通过", b.cases + " 项"],
      ["镜像摘要", code(b.image)],
      ["SBOM", code(b.sbom)],
      ["SBOM 签名载荷", code(b.attestation)],
      ["部署签名载荷", code(b.receipt)],
      ["看板清单载荷", code(board.signature)],
    ]),
  );
  if (b.exercise) {
    const steps = ["首次部署", "切换版本", "回退完成", "重新上线"];
    left.append(
      elt("h3", "", "独立演练 · 回退与恢复"),
      note("两版历史源码在隔离端口运行。4 份签名回执和 2 份 SBOM 已核对，不计入新需求的上线进度。"),
      pairs(
        b.exercise.map((r, i) => [
          steps[i],
          elt("span", "", code(r.tag), elt("small", "", time(r.time) + " · " + r.sha.slice(0, 10))),
        ]),
      ),
      detail("查看四次切换记录", b.exercise),
    );
  }
  const right = card(
    "基线提交 · " + branches[c.state],
    "基线 PR 准备业务源码和兼容性测试。新需求另行派工。",
  );
  right.append(
    pairs([
      ["仓库", prLink(p, p.repo + " #" + c.pr)],
      ["候选提交", code(c.sha)],
      ["平台快照", time(c.read)],
      ["平台 CI", native[c.native]],
      ["外部检查", c.external === "success" ? "gitfab/linux-project 通过" : c.external || "未回报"],
      ["环境", "Linux x86_64 · agent-spec " + c.agentSpec],
      ["源码摘要", code(c.source)],
      ["原始 PRD", code(c.prd)],
    ]),
  );
  if (c.before) {
    right.append(
      note("新增行为对照 · 已在相同基线复现 2 项未实现的行为。"),
      detail("查看开发前测试", c.before),
    );
  }
  if (c.negative) {
    right.append(
      elt("h3", "", "拒绝无改动提交"),
      note("隔离执行保留了原代码。原有检查通过，两项新需求检查均未通过，交付已被拦截。"),
      detail("查看空提交和验证摘要", c.negative),
    );
  }
  right.append(elt("ul", "", ...c.tests.map((t) => elt("li", "", t.text, elt("br"), code(t.test)))));
  return [left, right];
}
function specView(p) {
  const c = p.candidate,
    proposal = c.proposal;
  const left = card("需求草稿 · " + c.title, "agent-spec 2.0 · 尚未发起");
  left.append(elt("pre", "prose", proposal), pairs([["提案摘要", code(c.digest)]]));
  if (c.criteria)
    left.append(
      elt("h3", "", "新增行为和验收条件"),
      note(c.criteria),
      pairs([["对照程序", code(c.before.gate)]]),
    );
  const right = card(
    "从 Hagency 发起",
    "配置完成后，在下方工作空间的项目频道中发新消息，只提及协调账号。",
  );
  const intent =
    c.draft?.request || proposal.split("\n## 使用场景\n")[1]?.split("\n## ")[0].trim() || c.title;
  const message = board.office + " " + p.id + " " + intent;
  if (c.draft) {
    const download = button(
      "下载 Spec 草稿",
      () => {
        const header =
          "> 离线预览 · 基线候选 " +
          c.sha +
          "\n> 未提交，待绑定授权角色。请在 Hagency 原任务核对正式版本。\n\n";
        const url = URL.createObjectURL(
          new Blob([header, c.draft.body], { type: "text/markdown;charset=utf-8" }),
        );
        const link = document.createElement("a");
        link.href = url;
        link.download = p.id + "-" + short(c.sha) + "-preview.md";
        link.click();
        setTimeout(() => URL.revokeObjectURL(url), 1000);
      },
      "small",
    );
    left
      .querySelector("p")
      .after(
        group(download),
        detail("展开完整 Spec 预览", c.draft.body),
        note(
          "基于候选提交 " +
            short(c.sha) +
            "。正式版本会绑定合入后的提交、房间需求和授权角色，摘要随之更新。",
        ),
      );
    left.append(
      pairs([
        ["预览摘要", code(c.draft.draft_digest)],
        ["预估消息", (c.draft.estimated_bytes.event / 1024).toFixed(1) + " KiB · 含消息封装"],
      ]),
    );
  }
  const copy = button(
    "复制需求草稿",
    async () => {
      try {
        await navigator.clipboard.writeText(message);
        copy.textContent = "已复制，尚未发送";
      } catch {
        copy.textContent = "请选中上方文字复制";
      }
    },
    "primary",
  );
  right.append(
    pairs([
      ["工作空间", board.space],
      ["频道", board.room],
      ["协调账号", code(board.office)],
      ["基线状态", prLink(p, branches[c.state] + " · " + provider(p) + " #" + c.pr)],
    ]),
    elt("pre", "prose", message),
    group(copy),
    elt(
      "ol",
      "",
      elt("li", "", "合入基线后，核对 main 的提交和检查，配置已授权的实现者和独立审查者。"),
      elt("li", "", "在工坊启用后发送需求，由项目确认人核对完整 Spec、版本和摘要。"),
      elt("li", "", "审查及测试通过后合入变更，再核对部署、回退和恢复回执。"),
    ),
    note("复制只写入当前设备的剪贴板。此处不会发送消息或代表项目成员确认。"),
  );
  return [left, right];
}
function render() {
  const p = selected;
  if (pane === "app") {
    const right = elt("aside", "surface card");
    right.id = "live";
    $("detail").replaceChildren(application(p, state.get(p.id)), right);
    paintStatus();
  } else {
    $("detail").replaceChildren(...(pane === "proof" ? proofView(p) : specView(p)));
  }
}

const apps = {
  "DEMO-01": [
    "检查版本与错误响应",
    "读取部署实例的健康与版本接口，同时验证不存在的路径和不支持的请求方法。",
  ],
  "DEMO-02": ["任务清单", "使用同一镜像的独立临时副本。每个标签页单独存储，关闭副本或 15 分钟后清空。"],
  "DEMO-03": [
    "检查 Markdown",
    "读取基线 PR 的规格快照，核对命令行与 HTTP 结果。编辑后可再次检查，内容仅发送到私有执行机。",
  ],
  "DEMO-04": [
    "生成候选发布说明",
    "从两个实际 PR 的已核实快照生成 Markdown。命令行连续运行两次并核对摘要。",
  ],
  "DEMO-05": [
    "复算 Open Token",
    "校验前四个项目的历史签名事件，按事件 ID 去重。演练计量不代表实际模型账单。",
  ],
};
function download(name, text, format) {
  const href = URL.createObjectURL(new Blob([text], { type: format + ";charset=utf-8" }));
  const link = elt("a");
  link.href = href;
  link.download = name;
  link.click();
  setTimeout(() => URL.revokeObjectURL(href), 1500);
}
function application(p, s) {
  const box = card(...apps[p.id]),
    out = elt("section", "result");
  out.setAttribute("aria-live", "polite");
  const action = (label, payload, cls = "outline") => {
    const b = button(label, () => run(typeof payload === "function" ? payload() : payload), cls);
    b.dataset.operation = "1";
    return b;
  };
  async function run(args) {
    if (!args || s.busy || !ready(p)) return;
    s.busy = true;
    s.error = "";
    s.request = args;
    if (selected === p && pane === "app") {
      out.replaceChildren(note("正在调用 " + p.id + "…"));
      paintStatus();
    }
    try {
      const res = await api({ ...args, id: p.id, sha: p.base.sha });
      s.result = res.result;
      s.at = res.checked;
      if (args.op === "tasks") {
        if (args.task.op === "start") s.until = Date.now() + s.result.lifetime_secs * 1000;
        if (args.task.op === "close") s.until = null;
        if (args.task.op === "add") s.title = "";
      }
      if (args.op === "document") s.markdown = s.result.input;
    } catch (err) {
      s.error = err.message || "应用暂不可用，请重新探测。";
    } finally {
      s.busy = false;
      if (selected === p && pane === "app") render();
    }
  }
  const r = s.result;
  if (p.id === "DEMO-01") {
    box.append(group(action("运行 4 项检查", { op: "inspect" }, "primary")));
    if (r)
      out.append(
        pairs([
          ["GET /health", tag("200 · " + r.health.status, "good")],
          ["GET /version", code(r.version.version + " · " + r.version.git_sha)],
          ["未知路径", code("404 · " + r.missing.error)],
          ["POST /version", code("405 · " + r.wrong_method.error)],
        ]),
        detail("查看响应", r),
      );
  } else if (p.id === "DEMO-02") {
    const task = (label, op, id, cls) => action(label, { op: "tasks", task: { op, id } }, cls);
    if (!s.until || Date.now() >= s.until) {
      box.append(group(task("打开临时清单", "start", undefined, "primary")));
      if (r?.closed) out.append(note("副本已关闭。"));
      else if (s.until) out.append(note("上一个副本已到期。"));
    } else {
      const title = elt("input");
      title.placeholder = "输入新任务";
      title.value = s.title || "";
      title.maxLength = 200;
      title.setAttribute("aria-label", "新任务标题");
      title.oninput = () => {
        s.title = title.value;
      };
      const add = action(
        "添加",
        () => {
          if (!title.value.trim()) {
            title.focus();
            return null;
          }
          return { op: "tasks", task: { op: "add", text: title.value } };
        },
        "primary",
      );
      title.onkeydown = (e) => {
        if (e.key === "Enter" && !e.isComposing && e.keyCode !== 229) add.click();
      };
      box.append(
        group(title, add, task("刷新清单", "list"), task("关闭副本", "close")),
        note("副本到期 " + time(s.until)),
      );
      if (!r?.items?.length) out.append(note("清单为空，可添加任务。"));
      for (const item of r?.items || []) {
        const line = elt(
          "div",
          "listitem",
          elt("span", item.completed ? "done" : "", item.title),
          task("查看", "get", item.id, "small"),
          task(item.completed ? "再次完成" : "完成", "complete", item.id, "small"),
          task("删除", "delete", item.id, "danger"),
        );
        out.append(line);
      }
      if (r?.code)
        out.append(
          note(
            "HTTP " +
              r.code +
              (r.after_delete ? " · 删除后再次读取为 404" : "") +
              (r.item ? " · #" + r.item.id + " " + r.item.title : ""),
          ),
        );
    }
  } else if (p.id === "DEMO-03") {
    const input = elt("textarea");
    input.rows = 5;
    input.placeholder = "输入 Markdown，或读取 PR 中的 specs/next.md";
    input.value = s.markdown ?? "";
    input.setAttribute("aria-label", "Markdown 正文");
    const check = action(
      "检查当前内容",
      () => {
        if (!input.value) {
          input.focus();
          return null;
        }
        if (new TextEncoder().encode(input.value).length > 8192) {
          out.replaceChildren(elt("div", "notice", "内容不得超过 8192 字节。"));
          return null;
        }
        return { op: "check", text: input.value };
      },
      "primary",
    );
    input.oninput = () => {
      s.markdown = input.value;
      out.replaceChildren(note("内容已编辑，请重新检查。"));
    };
    box.append(group(action("读取并检查 PR #" + p.candidate.pr, { op: "document" }), check), input);
    if (r?.input === input.value) {
      const x = r.response;
      if (r.matches) out.append(note("CLI 与 HTTP 一致 · " + short(r.commit) + " / " + r.path));
      out.append(
        group(
          tag(x.summary.error + " 处错误", x.summary.error ? "bad" : "good"),
          tag(x.summary.warning + " 处警告", x.summary.warning ? "warn" : "good"),
        ),
      );
      for (const f of x.findings) {
        const jump = button(
          "第 " + f.line + " 行",
          () => {
            const index = input.value
              .split("\n")
              .slice(0, f.line - 1)
              .reduce((acc, v) => acc + v.length + 1, 0);
            input.focus();
            input.setSelectionRange(index, index + input.value.split("\n")[f.line - 1].length);
          },
          "small",
        );
        out.append(
          elt(
            "div",
            "listitem",
            elt("span", "", code(f.rule_id), " · ", f.message || f.severity),
            jump,
          ),
        );
      }
      out.append(detail("查看诊断原文", x));
    }
  } else if (p.id === "DEMO-04") {
    box.append(group(action("生成并比对", { op: "notes" }, "primary")));
    if (r) {
      out.append(
        elt(
          "div",
          "flex",
          tag(r.merged ? "已合入范围" : "候选 · 未合入", r.merged ? "good" : "warn"),
          r.count + " 条变更 · 两次结果一致",
        ),
        elt("pre", "", r.markdown),
        group(
          button(
            "下载 Markdown",
            () => download("candidate-release-notes.md", r.markdown, "text/markdown"),
            "small",
          ),
        ),
        pairs([
          ["来源", r.range.join(" · ")],
          ["输入摘要", code(r.source)],
          ["正文摘要", code(r.digest)],
        ]),
      );
    }
  } else {
    box.append(
      group(
        action("验签与复算", { op: "ledger", repeat: false }, "primary"),
        action("重复输入两次", { op: "ledger", repeat: true }),
      ),
    );
    box.append(
      group(
        ...[
          ["conflict", "同 ID 冲突"],
          ["tampered", "签名被篡改"],
          ["float", "非整数"],
        ].map(([sample, label]) => action("测试拒绝 · " + label, { op: "reject", sample }, "small")),
      ),
    );
    if (r?.checked) {
      out.append(
        elt("div", "flex", tag("签名与四维汇总一致", "good"), r.basis),
        pairs([
          ["输入记录", r.events + " 条 · " + r.duplicates + " 条重复"],
          ["去重后", String(r.events - r.duplicates) + " 条"],
          ["演练总量", String(r.total)],
          ...Object.entries(r.projects).map(([k, v]) => [k, String(v)]),
          [
            "维度核对",
            r.dimensions.module +
              " 个模块 · " +
              r.dimensions.spec +
              " 份规格 · " +
              r.dimensions.contributor +
              " 个贡献身份",
          ],
          ["来源摘要", code(r.source)],
        ]),
      );
    } else if (r) {
      const test = Object.values(r)[0];
      out.append(
        tag(
          test.ok === false ? "异常样本已被拒绝" : "异常样本未拦截",
          test.ok === false ? "good" : "bad",
        ),
        note("独立反例测试，不写入账本。"),
        elt("pre", "", JSON.stringify(test, null, 2)),
      );
    }
  }
  if (s.error) out.replaceChildren(elt("div", "notice", s.error));
  else if (s.busy) out.replaceChildren(note("正在调用 " + p.id + "…"));
  else if (s.at && out.childElementCount)
    out.append(note("上次调用 " + time(s.at) + " · " + short(p.base.sha)));
  if (s.busy) box.querySelectorAll("input,textarea").forEach((i) => (i.disabled = true));
  box.append(out);
  return box;
}
async function init() {
  $("error").hidden = true;
  try {
    board = (await api({ op: "board" })).board;
    createTable();
    select(board.projects.find((p) => "#" + p.id === location.hash) || board.projects[0], "app");
    await refresh();
  } catch {
    $("explain").textContent = "未取得可核验的交付记录。";
    $("error").hidden = false;
    $("error").textContent = "请检查本地转发和工坊服务，然后重新探测。";
  }
}
$("refresh").onclick = () => (board ? refresh() : init());
setInterval(() => {
  if (!document.hidden) refresh();
}, 30000);
function checkStale() {
  if (!board) return;
  if (lastResponse && Date.now() - lastResponse > 60000) {
    lastResponse = 0;
    for (const [id, row] of runtime)
      runtime.set(id, { state: "expired", lastSuccess: row.lastSuccess });
    $("stamp").textContent = "探测已过期，请刷新。";
    paintStatus();
  }
}
setInterval(checkStale, 5000);
document.addEventListener("visibilitychange", () => {
  if (!document.hidden) {
    checkStale();
    refresh();
  }
});
init();
