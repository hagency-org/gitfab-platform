"use strict";
const nodes = new Map(),
  runtime = new Map(),
  state = new Map();
let board,
  accessUpdate,
  selected,
  pane = "app",
  refreshing = false,
  lastResponse = 0;
const branches = { open: "待合入", merged: "已合入", closed: "已关闭" };
const native = {
  passed: "原生 CI 通过",
  missing: "原生 CI 未回报",
  failed: "原生 CI 失败",
  unbound: "CI 证据未匹配",
  unknown: "原生 CI 未确定",
};
const externalCheck = {
  success: "GitHub 已匹配本次 Linux 回执",
  failure: "GitHub 外部检查失败",
  pending: "GitHub 外部检查进行中",
  unbound: "外部检查尚未匹配这份回执",
};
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
// Never use a membership snapshot to authorize a command.
function accessState(access, now) {
  if (!access) return ["未取得接入记录", "请在工作空间重新核对独立身份和项目权限。", false];
  if (!Number.isSafeInteger(access.at) || now < access.at - 300000 || now - access.at > 3600000)
    return ["需重新核对", "接入快照已超过一小时或设备时间不一致，不能据此判定当前权限。", false];
  const r = access.rooms;
  if (!r.common)
    return ["待加入频道", "两个账号需在同一工作空间加入至少一个共同的项目频道。", true];
  if (!r.eligible)
    return ["待核对频道", "核对频道服务、邀请策略、双方的成员资格、历史可见性和加密配置。", true];
  if (access.reviewRoute) {
    if (!access.reviewRoute.ready || r.eligible < 2)
      return ["待核对审查频道", "请核对两个私密频道是否属于同一 Space，确认人和协调账号都已加入，且各自的 Agent 绑定有效。", true];
    return access.production
      ? ["已核对双频道分工", "在交付频道提需求并确认。独立审查通过后，仍需核对 PR 合入及发布回执。", true]
      : ["待核对生产配置", "交付和独立审查频道分工已核对，尚未绑定五个正式业务项目。", true];
  }
  if (!r.pairRooms)
    return [
      "待补齐 Agent",
      "在同一可用频道加入两个已获授权的不同 Agent，分别承担实现和独立审查。可以使用自己的 Agent 或已授权的资源池。",
      true,
    ];
  if (!r.assigned)
    return [
      "待核对分工",
      "在工作空间配置中指定实现者和审查者，核对两个身份同时在场且绑定有效。",
      true,
    ];
  if (!access.production)
    return [
      "待核对生产配置",
      "已找到同频道的两个指定角色。当前核对使用的配置未绑定五个正式业务项目。",
      true,
    ];
  return ["已核对分工", "发送需求前仍须核对主分支、运行中的工坊和实际频道内的角色权限。", true];
}
// An independent receipt never changes the signed archive or grants access.
function latestAccess(archive, update) {
  if (update === undefined) return archive.access;
  if (update?.state !== "verified" || update.board !== archive.signature) return null;
  return update.access;
}
function showAccess() {
  const a = latestAccess(board, accessUpdate);
  const [label, step, valid] = accessState(a, Date.now());
  const active = valid && a.production && (a.reviewRoute ? a.reviewRoute.ready && a.rooms.eligible >= 2 : a.rooms.assigned > 0);
  const cache = [label, a?.at, active, accessUpdate?.digest].join("/");
  if ($("access").dataset.state === cache) return;
  $("access").dataset.state = cache;
  $("access").hidden = false;
  $("identity").textContent = valid ? "独立协调账号已核对" : "权限未确认";
  $("roles").textContent = valid
    ? a.reviewRoute
      ? `可用频道 ${a.rooms.eligible} · 交付与审查分开`
      : `可用频道 ${a.rooms.eligible} · 单频道候选最多 ${a.rooms.candidates} 位`
    : "需查看最新签名记录";
  $("nextStep").replaceChildren(tag(label, active ? "good" : "warn"));
  $("members").replaceChildren(
    elt("b", "", "身份分工"),
    elt("div", "", "项目确认人 ", code(board.owner)),
    elt("div", "", "协调账号 ", code(board.office)),
  );
  $("steps").replaceChildren(elt("b", "", "下一步"), document.createTextNode(step));
  $("accessTime").replaceChildren(
    elt("b", "", a ? "接入核对 " + time(a.at) : "尚无接入记录"),
    document.createTextNode(
      accessUpdate === undefined
        ? "接入记录随签名清单更新。运行探测仅检查应用版本，派工、审批与合入另行核对。"
        : a
          ? "工作空间单独签名复核。重新探测可读取最新回执。复核不会授权、派工或合入。"
          : "没有可验证的复核回执。请重新核对工作空间，若已切换看板请刷新页面。",
    ),
  );
}
function count(id, n, all) {
  $(id).replaceChildren(String(n), elt("small", "", "/ " + all));
}
function showTiming(report) {
  if (report?.schema !== "gitfab.timing.v1") return;
  const text = (ms) => Number.isSafeInteger(ms) && ms >= 0 ?
    (ms < 1000 ? String(ms) + " 毫秒" : (ms / 1000).toFixed(3) + " 秒") : "—";
  const states = new Map([
    ["bounded", "新标签"], ["missing", "缺少标签记录"], ["reused", "沿用旧标签"],
    ["order", "顺序异常"], ["incomplete", "缺少记录"], ["mismatch", "记录不匹配"],
    ["clock", "时钟异常"]
  ]);
  $("timing-count").textContent = "正式任务 " + report.accepted + "/5 · 有效样本 " + report.bounded + "/5";
  $("timing-result").textContent = Number.isSafeInteger(report.p95UpperMs) ?
    "P95 上界 " + text(report.p95UpperMs) : "样本未齐，暂不计算 P95";
  const rows = elt("div", "timing-grid");
  for (const row of report.projects) {
    const mx = row.matrix;
    const d = row.delivery;
    rows.append(elt("article", "",
      elt("b", "", row.project),
      elt("small", "", row.status === "pending" ? "没有正式交付" : states.get(d?.status) || "无法核对"),
      pairs([
        ["首版 Spec", text(mx?.draftMs)], ["确认至分工", text(mx?.modulesMs)],
        ["签发至探活", text(d?.issuedToReceiptMs)], ["部署上界", text(d?.upperMs)]
      ]), mx?.status === "unavailable" ? note("Matrix 记录不足") : ""));
  }
  const download = button("导出计时记录", () => {
    const blob = new Blob([JSON.stringify(report, null, 2) + "\n"], {type:"application/json"});
    const url = URL.createObjectURL(blob);
    const link = document.createElement("a");
    link.href = url;
    link.download = "gitfab-timing.json";
    link.click();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  }, "small");
  $("timing-body").replaceChildren(
    rows,
    note("首版 Spec 从需求发出算起。分工从本人确认算起。两段均截止到原讨论串的回写，使用 Matrix 时间。"),
    note("部署上界从首次启动发布算到工坊收到探活回执，包含签发前的工作。仅统计发布前查无标签且发布后提交一致的任务。"),
    note("每个项目仅取首次交付。五项齐备后按最近秩计算 P95，这一批的上界等于最大值。演练、回退和恢复不增加样本。"),
    group(download)
  );
  $("timings").hidden = false;
}
function createTable() {
  const rows = board.projects;
  showAccess();
  showTiming(board.timing);
  $("space").textContent = board.space;
  $("room").textContent = board.room;
  $("via").textContent = "协调账号 " + board.office + " · 私有空间";
  $("explain").textContent = "任务进度见工坊监控。新回执按项目顺序归档，归档前应用入口仍指向历史版本。";
  count("merged", rows.filter((p) => p.candidate.state === "merged").length, rows.length);
  count("released", rows.filter((p) => p.newTask?.receipt).length, rows.length);
  $("forgeStamp").textContent =
    "代码平台快照 " + time(Math.min(...rows.map((p) => Date.parse(p.candidate.read))));
  for (const p of rows) {
    const b = current(p),
      c = p.candidate;
    const icon = elt("span", "index", p.id.slice(-2));
    const choose = button("", () => select(p, "app", true), "pick");
    choose.append(icon, p.title);
    choose.setAttribute("aria-controls", "panel");
    choose.setAttribute("aria-label", "打开 " + p.id + " " + p.title);
    const badge = elt("span", "signal", "正在探测");
    const progress = elt("a", "workshop-state");
    progress.id = "workshop-" + p.id;
    progress.href = "/monitor#" + p.id;
    progress.hidden = true;
    const links = elt("div", "quick");
    for (const [name, view] of [["需求", "spec"], ["应用", "app"], ["证据", "proof"]]) {
      const a = elt("a", "", name);
      a.href = "#" + p.id + (view === "app" ? "" : "/" + view);
      a.setAttribute("aria-label", p.id + " " + name);
      a.onclick = (e) => {
        if (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
        e.preventDefault();
        select(p, view, true);
      };
      links.append(a);
    }
    const row = elt(
      "div",
      "cols project",
      choose,
      elt("div", "project-version", badge, elt("small", "", code(b.tag))),
      elt(
        "div",
        "project-work",
        c.title,
        progress,
        elt(
          "small",
          p.newTask ? (advanced(p) ? "good" : "warn") : "",
          p.newTask
            ? stages[p.newTask.state] + " · " + short(b.sha)
            : "未归档 · 基线" + branches[c.state] + (c.gitcodeLinux ? " · 独立 Linux 验证" : ""),
        ),
      ),
      links,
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
  connectTabs(p.id);
  const hash = "#" + p.id + (view === "app" ? "" : "/" + view);
  if (location.hash !== hash) history.replaceState(null, "", hash);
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
function selectLocation(initial) {
  if (!board) return;
  const match = /^#(DEMO-0[1-5])(?:\/(spec|proof))?$/.exec(location.hash);
  const project = match && board.projects.find((p) => p.id === match[1]);
  if (project) select(project, match[2] || "app", !initial || !!match[2]);
  else if (initial) select(board.projects[0], "app");
}
window.addEventListener("hashchange", () => selectLocation(false));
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
  if (board.projects.every((p) => ["expired", "unreachable", "unknown"].includes(statusOf(p.id).state)))
    $("up").textContent = "—";
  else count("up", online, board.projects.length);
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
    showWorkshop(board, fresh, 0);
    if (fresh.accessUpdate !== undefined || accessUpdate !== undefined)
      accessUpdate = fresh.accessUpdate ?? null;
    for (const r of fresh.items) runtime.set(r.id, r);
    lastResponse = Date.now();
    $("stamp").textContent = "运行探测 " + time(fresh.checked) + " · 每 30 秒更新";
  } catch {
    showWorkshop(board, null, 0);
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
    ["签名版本", code(current(p).tag)],
    ["当前版本", r.tag ? code(r.tag) : "未取得"],
    ["当前提交", r.sha ? code(r.sha) : "未取得"],
    ["上次一致", time(r.lastSuccess)],
  ];
  if (r.state === "mismatch")
    fields.push(
      ["预期提交", code(current(p).sha)],
      ["当前镜像", code(r.image || "未取得")],
      ["预期镜像", code(current(p).image)],
    );
  return [
    elt(
      "div",
      "flex",
      elt("h3", "", p.newTask ? stages[p.newTask.state] : "演练 · 历史版本"),
      elt("span", "grow"),
      tag(label, tone),
    ),
    note(informational),
    pairs(fields),
    group(
      button("查看核验依据", () => select(p, "proof"), "small"),
      button(p.newTask ? "查看已确认需求" : "下一项需求", () => select(p, "spec"), "small"),
    ),
  ];
}
function forgeLink(p, value) {
  const home = p.backend === "github" ? "https://github.com/" : "https://gitcode.com/";
  if (typeof value !== "string" || !value.startsWith(home + p.repo + "/")) return code(value);
  const link = elt("a", "pr", value.split("/").slice(-2).join("/"));
  link.href = value;
  link.target = "_blank";
  link.rel = "noopener noreferrer";
  return link;
}
function deliveredView(p) {
  const n = p.newTask;
  const history = board.changes.filter((x) => x.project === p.id);
  const results = card(
    stages[n.state] + " · 已验签",
    "原始任务、Matrix 读回、实现与独立审查记录已与交付归档交叉核对。",
  );
  results.append(
    pairs([
      ["需求版本", "Spec v" + n.specRevision],
      ["任务", code(n.run)],
      ["变更 PR", forgeLink(p, n.pr)],
      ["发布", forgeLink(p, n.release)],
      ["通过检查", n.tests + " 项黑盒测试"],
      ["发布提交", code(n.commit)],
      ["合入提交", code(n.merged)],
      ["报告指纹", code(n.report)],
      ["部署时间", time(n.deployed)],
      ["当前回执", code(n.active.receipt_id)],
      ["当前镜像", code(n.active.image)],
      ["当前 SBOM", code(n.active.sbom_digest)],
      ["归档摘要", code(n.digest)],
    ]),
    elt("h3", "", "交付记录"),
    pairs(
      history.map((x) => [
        stages[x.state],
        elt("span", "", code(short(x.active)), elt("small", "", x.receipt)),
      ]),
    ),
    detail("核对版本和签名归档", history),
  );
  return results;
}
function baselineChecks(p) {
  const c = p.candidate;
  if (p.backend === "gitcode" && c.gitcodeLinux) {
    const linux = c.gitcodeLinux;
    const review = {
      none: "暂无审查记录",
      approved: "已批准",
      pending: "待审查",
      changes_requested: "要求修改",
    };
    const matched =
      linux.verified === true &&
      /^sha256:[0-9a-f]{64}$/.test(c.checkReceipt) &&
      c.native === "missing" &&
      !c.workflow &&
      !c.external &&
      c.tests.length > 0 &&
      c.tests.every((test) => test.verdict === "pass") &&
      ["open", "merged"].includes(c.state) &&
      ["none", "approved"].includes(linux.review);
    return [
      ["外部检查", "独立 Linux 节点"],
      ["交付测试", matched ? c.tests.length + " 项通过 · 已匹配当前提交" : "回执未匹配当前提交"],
      ...(matched ? [["Linux 回执", code(c.checkReceipt)]] : []),
      ["平台 CI", "无平台运行记录"],
      ["GitCode 审查", review[linux.review] || "待核对"],
      ["GitCode 合入", branches[c.state]],
    ];
  }
  return [
    ["平台 CI", native[c.native]],
    ...(c.workflow
      ? [
          ["交付流水线", code("delivery.yml · #" + c.workflow.run_number)],
          ["运行 ID", code(c.workflow.workflow_run_id)],
        ]
      : []),
    ...(p.backend === "github" ? [["外部检查", externalCheck[c.external] || "未回报"]] : []),
    ...(c.checkReceipt ? [["回执摘要", code(c.checkReceipt)]] : []),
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
      ...baselineChecks(p),
      ["环境", "Linux x86_64 · agent-spec " + c.agentSpec],
      ["源码摘要", code(c.source)],
      ["原始 PRD", code(c.prd)],
    ]),
  );
  if (p.backend === "gitcode" && !c.workflow && !c.gitcodeLinux) {
    right.append(
      note("请在 GitCode 的 PR 中核对当前提交的 delivery.yml 运行记录。只有这次检查和 PR 流水线都通过，才能进入正式审查。"),
    );
  }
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
  right.append(
    elt("ul", "", ...c.tests.map((t) => elt("li", "", t.text ?? t.key, elt("br"), code(t.test)))),
  );
  if (p.newTask) {
    right.querySelector("p").textContent = "已合入的业务基线，保留开发前的对照记录。";
    const prior = elt("details", "", elt("summary", "", "历史版本和独立演练"), left);
    right.append(prior);
    return [deliveredView(p), right];
  }
  return [left, right];
}
function proposalContent(text) {
  const container = elt("div", "proposal");
  for (const part of text.split("\n## ").slice(1)) {
    const [caption, ...body] = part.split("\n");
    if (caption.trim() === "来源") continue;
    container.append(elt("h4", "", caption.trim()), elt("p", "", body.join("\n").trim()));
  }
  container.append(detail("展开原始提案和来源", text));
  return container;
}
function modulePanel(items, actual) {
  const titles = new Map(
    items.map((row, i) => [row.key, String(i + 1).padStart(2, "0")]),
  );
  const box = elt(
    "section",
    "module-preview",
    elt("header", "", elt("h3", "", actual ? "模块交付记录" : "模块拆解预览"),
      actual ? tag("已回读", "good") : tag("尚未派工", "warn")),
    note(actual ? "按签名记录核对原看板子卡、执行方和测试依据。" :
      "确认后生成五张子卡。前两项由同一位实现者在一个 PR 中完成，共用测试和审查。"),
  );
  for (const [index, item] of items.entries()) {
    const label = titles.get(item.key);
    const dependencies = item.requires.length
      ? "依赖 " + item.requires.map((key) => titles.get(key)).join("、")
      : actual ? "Spec 已确认" : "等待确认 Spec";
    const row = elt(
      "details",
      "",
      elt(
        "summary",
        "",
        elt("span", "module-no", label),
        elt("strong", "", item.title),
        elt("small", "", item.capability),
      ),
      note(item.scope),
      pairs([
        ["前置条件", dependencies],
        [actual ? "执行方" : "计划执行方", item.route],
        ...(actual ? [["项目子卡", code(actual.ids[index])],["状态", actual.cards[index].status]] : []),
        ["验收依据", code(item.test)],
      ]),
    );
    box.append(row);
  }
  return box;
}
function specView(p) {
  const c = p.candidate,
    proposal = c.proposal;
  const n = p.newTask;
  const left = card(
    (n ? "业务需求 · " : "需求草稿 · ") + c.title,
    n
      ? "agent-spec 2.0 · 原始提案。已确认的完整 Spec 请按右侧任务和摘要在 Hagency 原线程核对。"
      : "agent-spec 2.0 · 尚未发起",
  );
  if (n?.modules) left.append(modulePanel(n.modules.items, n.modules));
  else if (!n && c.draft && c.modulePreview?.length) left.append(modulePanel(c.modulePreview));
  left.append(proposalContent(proposal), pairs([["提案摘要", code(c.digest)]]));
  if (c.criteria)
    left.append(
      elt("h3", "", "新增行为和验收条件"),
      note(c.criteria),
      pairs([["对照程序", code(c.before.gate)]]),
    );
  if (n) {
    const proof = card(
      "Human 已确认 · Spec v" + n.specRevision,
      "在 Hagency 的工作空间查看原线程和项目卡片，核对已绑定的分工。",
    );
    proof.append(
      pairs([
        ["工作空间", board.space],
        ["房间 ID", code(n.room)],
        ["需求事件", code(n.root)],
        ["任务", code(n.run)],
        ["卡片", code(n.board)],
        ["确认人", n.confirmedBy],
        ["确认时间", time(n.approvedAt)],
        ["确认事件", code(n.approval)],
        ["正式 Spec 摘要", code(n.spec)],
        ["协调账号", board.office],
        ["实现者", n.implementer],
        ["独立审查者", n.reviewer],
        ["已读回事件", String(n.evidence)],
      ]),
      group(button("查看交付记录", () => select(p, "proof"), "primary")),
    );
    return [left, proof];
  }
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
  const size = new TextEncoder().encode(intent.trim()).length;
  const limit = board.requestBytes;
  const lengthLabel = Number.isSafeInteger(limit)
    ? `正文 ${size} / ${limit} 个 UTF-8 字节，不计账号和项目编号。`
    : `正文 ${size} 个 UTF-8 字节。`;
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
      ...(c.gitcodeLinux ? [["验证方式", "独立 Linux 节点测试，GitCode 审查与合入"]] : []),
    ]),
    elt("pre", "prose", message),
    note(lengthLabel),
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
  "DEMO-02": [
    "任务清单",
    "使用同一镜像的独立临时副本。每个标签页单独存储，关闭副本或 15 分钟后清空。",
  ],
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
  const modern = advanced(p),
    n = p.newTask;
  const labels = {
    "DEMO-01": ["运行版本对照", "用当前回执和上一版回执中的提交分别对照正在运行的服务。"],
    "DEMO-02": [
      "筛选任务清单",
      "每个标签页单独使用临时副本。切换筛选会重新核对三类计数，15 分钟后副本自动关闭。",
    ],
    "DEMO-03": [
      "定位 PR 文档问题",
      "从批准的发布提交读取文档，比较 /review、/check 和 CLI 的完整诊断。手动编辑只在私有执行机复核，不会提交变更。",
    ],
    "DEMO-04": [
      "生成版本说明",
      "从同一仓库两个已发布标签之间的提交生成 Markdown，连续运行两次并独立核对摘要。",
    ],
    "DEMO-05": [
      "复算签名账本",
      "对照前四个正式任务的计量记录与四维汇总。此处显示合同计量单位，与模型账单分开。",
    ],
  };
  const [name, desc] = modern
    ? labels[p.id]
    : n && ["DEMO-04", "DEMO-05"].includes(p.id)
      ? labels[p.id]
      : apps[p.id];
  const box = card(name, desc),
    out = elt("section", "result");
  if (n && !modern) box.append(note("当前已回退，仅启用上一版本支持的操作。"));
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
      const res = await api({ ...args, id: p.id, sha: current(p).sha, revision: n?.revision });
      if (
        res.id !== p.id ||
        res.sha !== current(p).sha ||
        (res.revision ?? null) !== (n?.revision ?? null)
      )
        throw new Error("版本已变化，请重新载入交付页面。");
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
    if (modern)
      box.append(
        group(
          action("核对本次发布", { op: "compare", previous: false }, "primary"),
          action("对照上个版本", { op: "compare", previous: true }),
        ),
      );
    box.append(group(action("运行 4 项检查", { op: "inspect" }, modern ? "outline" : "primary")));
    if (r && Object.hasOwn(r, "matches")) {
      out.append(
        tag(r.matches ? "本次发布与实例一致" : "上个版本与实例不同", r.matches ? "good" : "warn"),
        pairs([
          ["预期提交", code(r.expected)],
          ["实例提交", code(r.git_sha)],
          ["运行版本", code(r.version)],
        ]),
        detail("查看版本对照响应", r),
      );
    } else if (r)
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
      if (modern) {
        const all = r?.items ?? [],
          done = all.filter((x) => x.completed).length;
        const counts = r?.counts ?? { all: all.length, open: all.length - done, done };
        const filters = group(
          ...[
            ["all", "全部"],
            ["open", "未完成"],
            ["done", "已完成"],
          ].map(([filter, label]) => {
            const b = action(
              label + " " + counts[filter],
              { op: "tasks", task: { op: "view", filter } },
              "small",
            );
            b.setAttribute("aria-pressed", String(filter === (r?.filter ?? "all")));
            return b;
          }),
        );
        filters.classList.add("filters");
        filters.setAttribute("role", "group");
        filters.setAttribute("aria-label", "按完成状态筛选任务");
        box.append(filters);
        if (r?.counts) out.append(note("已核对三类计数、顺序和原清单。"));
      }
      if (!r?.items?.length)
        out.append(note(r?.counts?.all ? "没有符合筛选条件的任务。" : "清单为空，可添加任务。"));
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
    box.append(
      group(
        action(n ? "读取并检查交付 PR" : "读取并检查 PR #" + p.candidate.pr, { op: "document" }),
        check,
      ),
      input,
    );
    if (r?.input === input.value) {
      const x = r.response;
      if (r.matches) {
        out.append(note("CLI 与 HTTP 一致 · " + short(r.commit) + " / " + r.path));
        if (r.review)
          out.append(
            tag(r.edited ? "本地修订 · 未提交" : "已核对 PR 文档", r.edited ? "warn" : "good"),
            pairs([
              ["来源提交", code(r.commit)],
              ["来源摘要", code(r.original)],
              ["检查内容", code(r.source)],
            ]),
          );
      }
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
            () =>
              download(
                r.merged ? "release-notes-" + r.range.at(-1) + ".md" : "candidate-release-notes.md",
                r.markdown,
                "text/markdown",
              ),
            "small",
          ),
        ),
        pairs([
          ...(r.repository ? [["来源仓库", r.repository]] : []),
          ["来源", r.range.join(r.merged ? ".." : " · ")],
          ...(r.rangeVerified ? [["范围行", "已逐字核对"]] : []),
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
        ].map(([sample, label]) =>
          action("测试拒绝 · " + label, { op: "reject", sample }, "small"),
        ),
      ),
    );
    if (r?.checked) {
      out.append(
        elt("div", "flex", tag("签名与四维汇总一致", "good"), r.basis),
        pairs([
          ["输入记录", r.events + " 条 · " + r.duplicates + " 条重复"],
          ["去重后", String(r.events - r.duplicates) + " 条"],
          [n ? "去重计量" : "演练总量", String(r.total)],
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
      if (r.audit)
        out.append(
          tag("四维审计报告与原账本一致", "good"),
          pairs(
            Object.entries({
              project: "项目",
              module: "模块",
              spec: "规格",
              contributor: "贡献身份",
            }).map(([k, v]) => [
              v,
              r.audit.dimensions[k].groups + " 组 · 合计 " + r.audit.dimensions[k].total,
            ]),
          ),
          group(
            button(
              "下载汇总报告",
              () =>
                download(
                  "ledger-audit.json",
                  JSON.stringify(r.audit, null, 2) + "\n",
                  "application/json",
                ),
              "small",
            ),
          ),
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
    out.append(note("上次调用 " + time(s.at) + " · " + short(current(p).sha)));
  if (s.busy) box.querySelectorAll("input,textarea").forEach((i) => (i.disabled = true));
  box.append(out);
  return box;
}
async function init() {
  $("error").hidden = true;
  try {
    const initial = await api({ op: "board" });
    board = initial.board;
    accessUpdate = initial.accessUpdate;
    createTable();
    selectLocation(true);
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
  showAccess();
  if (lastResponse && Date.now() - lastResponse > 60000) {
    showWorkshop(board, null, 0);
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
