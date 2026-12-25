"use strict";
const METRICS = {
  stars: "Stars",
  forks: "Forks",
  issues: "开放 Issue",
  prs: "开放 PR",
  contributors: "贡献者",
  commits: "非合并提交",
};
const HOSTS = { github: "GitHub", gitcode: "AtomGit", gitee: "Gitee" };

const REASONS = {
  access: "无读取权限",
  missing: "仓库不可用",
  rate: "达到采集限额",
  server: "平台暂时不可用",
  transport: "连接中断",
  unconfirmed: "数据未通过校验",
};
const ORIGINS = { github: "github.com", gitcode: "gitcode.com", gitee: "gitee.com" };
const number = new Intl.NumberFormat("zh-CN");
const clock = new Intl.DateTimeFormat("zh-CN", {
  timeZone: "Asia/Shanghai",
  month: "2-digit",
  day: "2-digit",
  hour: "2-digit",
  minute: "2-digit",
  second: "2-digit",
  hour12: false,
});
const toTime = (t) => (t ? clock.format(new Date(t * 1000)) : "无记录");
const stamp = (t) =>
  t ? new Date(t * 1000).toISOString().slice(0, 16).replace("T", " ") + " UTC" : "未记录";
const fmt = (n) => (n == null ? "—" : number.format(n));
const element = (tag, classname, ...parts) => {
  const node = document.createElement(tag);
  if (classname) node.className = classname;
  node.append(...parts);
  return node;
};
const svg = (tag, props, body) => {
  const node = document.createElementNS("http://www.w3.org/2000/svg", tag);
  for (const [k, v] of Object.entries(props)) node.setAttribute(k, String(v));
  if (body != null) node.textContent = body;
  return node;
};
function external(url, text) {
  const link = element("a", "project-link", text, " ↗");
  link.href = url;
  link.target = "_blank";
  link.rel = "noreferrer noopener";
  return link;
}
function info(label, value) {
  return element("div", "pair", element("span", "", label), element("span", "mono", String(value)));
}
function dataset(data, metric, days) {
  const rows = data.history.slice(-days);
  if (metric === "contributors") return rows.map((r) => ({ ...r, value: r.authors }));
  if (metric === "commits") return rows.map((r) => ({ ...r, value: r.commits }));
  const samples = new Map(data.snapshots.map((s) => [s.day, s[metric]]));
  return rows.map((r) => ({ ...r, value: samples.get(r.day) ?? null }));
}
function chart(host, metric, series) {
  const points = series.filter((r) => r.value != null);
  const last = points[points.length - 1],
    first = points[0];
  const value = element("span", "chart-current");
  const headline = element(
    "div",
    "trend-head",
    element(
      "b",
      "",
      metric === "contributors" ? "累计贡献者" : metric === "commits" ? "每日提交" : METRICS[metric],
    ),
    value,
  );
  const svgRoot = svg("svg", {
    viewBox: "0 0 450 99",
    preserveAspectRatio: "none",
    "aria-hidden": "true",
  });
  const plot = element("div", "trend-plot", svgRoot);
  const values = points.map((r) => r.value);
  const floor = metric === "commits" ? 0 : Math.min(...values);
  const ceiling = Math.max(...values);
  const range = Math.max(1, ceiling - floor);
  const x = (i) => 7 + (436 * i) / (series.length - 1);
  const y = (n) => (ceiling === floor ? 48 : 82 - (70 * (n - floor)) / range);
  for (const h of [12, 47, 82])
    svgRoot.append(svg("line", { x1: 7, x2: 443, y1: h, y2: h, class: "gridline" }));
  if (metric === "commits") {
    for (const [i, r] of series.entries()) {
      if (r.value === 0) continue;
      const h = ceiling === 0 ? 0 : (70 * r.value) / ceiling;
      svgRoot.append(
        svg("rect", {
          x: x(i) - Math.min(7, 148 / series.length),
          y: 82 - h,
          width: Math.min(14, 296 / series.length),
          height: h,
          rx: 1,
          class: "bar",
        }),
      );
    }
  } else {
    let segment = [];
    function finish() {
      if (!segment.length) return;
      if (segment.length === 1) {
        svgRoot.append(svg("circle", { cx: segment[0][0], cy: segment[0][1], r: 3.7, class: "bar" }));
      } else {
        const shape = segment.map(([x, y]) => x + "," + y).join(" ");
        svgRoot.append(
          svg("polygon", {
            points: segment[0][0] + ",84 " + shape + " " + segment.at(-1)[0] + ",84",
            class: "trend-area",
          }),
        );
        svgRoot.append(
          svg("polyline", {
            points: shape,
            class: "trend-line",
            "vector-effect": "non-scaling-stroke",
          }),
        );
      }
      segment = [];
    }
    for (const [i, r] of series.entries()) {
      if (r.value == null) finish();
      else segment.push([x(i), y(r.value)]);
    }
    finish();
  }
  const guide = svg("line", { x1: 443, x2: 443, y1: 5, y2: 85, class: "guide" });
  const mark = svg("circle", { cx: 443, cy: y(last.value), r: 4, class: "mark" });
  svgRoot.append(guide, mark);
  let current = -1;
  const show = (i) => {
    const next = Math.min(Math.max(0, i), series.length - 1);
    if (next === current) return;
    current = next;
    const r = series[current];
    guide.setAttribute("x1", x(current));
    guide.setAttribute("x2", x(current));
    mark.setAttribute("cx", x(current));
    mark.setAttribute("visibility", r.value == null ? "hidden" : "visible");
    if (r.value != null)
      mark.setAttribute("cy", metric === "commits" && ceiling === 0 ? 82 : y(r.value));
    value.textContent =
      r.day.slice(5) +
      " · " +
      (r.value == null ? "未采样" : fmt(r.value)) +
      (metric === "contributors" ? " 人 · 当日新增 " + fmt(r.new) : "");
    plot.setAttribute("aria-valuenow", current + 1);
    plot.setAttribute("aria-valuetext", value.textContent);
  };
  plot.tabIndex = 0;
  plot.setAttribute("role", "slider");
  plot.setAttribute("aria-label", METRICS[metric] + "，用左右键查看每日观测");
  plot.setAttribute("aria-valuemin", 1);
  plot.setAttribute("aria-valuemax", series.length);
  const select = (e) => {
    const box = plot.getBoundingClientRect();
    if (box.width > 0)
      show(Math.round(((e.clientX - box.left) / box.width) * (series.length - 1)));
  };
  plot.onpointermove = select;
  plot.onpointerdown = select;
  plot.onpointerleave = (e) => {
    if (e.pointerType !== "touch") show(series.length - 1);
  };
  plot.onkeydown = (e) => {
    const jump = {
      ArrowLeft: current - 1,
      ArrowDown: current - 1,
      ArrowRight: current + 1,
      ArrowUp: current + 1,
      Home: 0,
      End: series.length - 1,
    }[e.key];
    if (jump != null) {
      e.preventDefault();
      show(jump);
    }
  };
  show(series.length - 1);
  let delta = last.value - first.value;
  let status = delta === 0 ? "持平" : (delta > 0 ? "+" : "") + fmt(delta);
  if (metric === "contributors") status = "新增 " + fmt(series.reduce((n, r) => n + r.new, 0)) + " 人";
  else if (metric === "commits")
    status = "共 " + fmt(series.reduce((n, r) => n + r.commits, 0)) + " 次";
  else if (points.length === 1) status = "仅 1 次采样";
  else status = points.length + " 次采样 · " + status;
  const footer = element(
    "div",
    "trend-foot",
    series[0].day.slice(5),
    element("b", "", status),
    last.day.slice(5),
  );
  const nodes = [headline, plot, footer];
  if (points.length < series.length)
    nodes.push(element("div", "status-line", "自 " + first.day + " 起实测，留白表示没有采样。"));
  host.replaceChildren(...nodes);
}
function audit(row) {
  const m = row.metrics;
  const source = row.source;
  const more = element("details", "audit", element("summary", "", "数据来源与核对依据"));
  more.append(
    info("来源", HOSTS[source.host] + " · " + source.repo),
    info("请求时间", stamp(row.attempt)),
  );
  if (!m) return more;
  more.append(
    info("默认分支", m.branch),
    info("采集游标", m.sha || "空仓库"),
    info("最后提交", stamp(m.latest)),
    info("最近成功", stamp(m.success)),
    info("平台 open_issues_count", m.issue_field),
    info("开放 PR", m.prs),
    info("开放 Issue", m.issues),
    info("本次处理的非合并提交", m.increment),
    info(
      "统计方式",
      {
        rebuilt: "重新读取历史",
        incremental: "增量读取",
        unchanged: "复用已核对历史",
        empty: "空仓库",
      }[m.cursor],
    ),
  );
  if (source.host === "github")
    more.append(element("p", "", "GitHub 的 open_issues_count 包含 PR，开放 Issue 数已扣除开放 PR。"));
  return more;
}
function sourceCard(row, plan, choices) {
  const m = row.metrics,
    s = row.source,
    card = element("article", "source-panel " + row.state);
  card.dataset.source = s.id;
  const last = element(
    "span",
    "health",
    { active: "正常", stalled: "停滞预警", stale: "待更新", missing: "采集失败", empty: "空仓库" }[
      row.state
    ],
  );
  const label = element(
    "div",
    "source-host",
    element("span", "provider " + s.host, HOSTS[s.host]),
    last,
  );
  const heading = element(
    "div",
    "source-head",
    element(
      "div",
      "source-name",
      element("h3", "", s.name),
      external("https://" + ORIGINS[s.host] + "/" + s.repo, s.repo),
    ),
    label,
  );
  card.append(heading);
  if (row.state === "stalled")
    card.append(element("div", "alert", "已 " + row.idle + " 天无非合并提交 · 请核实是否迁移或归档"));
  else if (row.state === "stale" || row.state === "missing")
    card.append(
      element(
        "div",
        "caution",
        (REASONS[row.reason] || "采集时间已超过一小时") +
          (m ? " · 保留上次值，暂停告警" : " · 暂无可用数据"),
      ),
    );
  else if (row.state === "empty")
    card.append(element("div", "caution", "未发现提交，暂无停滞判定依据"));
  else
    card.append(
      element(
        "div",
        "status-line",
        row.idle === 0 ? "最近 24 小时有提交" : "距上次提交 " + row.idle + " 天",
        " · 默认分支 ",
        m.branch,
      ),
    );
  if (!m) {
    card.append(audit(row));
    return card;
  }
  const grid = element("div", "stat-grid"),
    target = element("div", "trend");
  const buttons = [];
  const fields = plan.fields;
  const selected = choices.get(s.id);
  function choose(key) {
    choices.set(s.id, key);
    for (const b of buttons) b.setAttribute("aria-pressed", b.dataset.key === key ? "true" : "false");
    chart(target, key, dataset(m, key, plan.window));
  }
  for (const key of fields) {
    const button = element(
      "button",
      "stat",
      element("span", "", METRICS[key]),
      element("strong", "mono", fmt(m[key])),
    );
    button.title = "查看 " + METRICS[key] + " 趋势";
    button.type = "button";
    button.dataset.key = key;
    button.onclick = () => choose(key);
    buttons.push(button);
    grid.append(button);
  }
  const contributorGrowth = m.history.slice(-plan.window).some((day) => day.new > 0);
  const initial =
    fields.includes("commits") && !contributorGrowth
      ? "commits"
      : fields.includes("contributors")
        ? "contributors"
        : fields[0];
  choose(fields.includes(selected) ? selected : initial);
  card.append(grid, target, audit(row));
  return card;
}
function renderReport(root, settings, choices = new Map()) {
  const { spec = settings.draft, data } = settings,
    plan = spec.plan,
    rows = data.items;
  const projects = new Set(rows.map((r) => r.source.name));
  root.classList.toggle("quad", rows.length === 3 || rows.length === 4);
  const stalled = rows.filter((r) => r.state === "stalled").length;
  const missing = rows.filter((r) => ["missing", "stale"].includes(r.state)).length;
  root.dataset.theme = plan.dark ? "dark" : "light";
  root.setAttribute("aria-busy", "false");
  const heading = element(
    "div",
    "report-heading",
    element(
      "div",
      "",
      element("div", "tagline", "OPEN SOURCE  /  " + plan.window + " DAYS"),
      element("h2", "", Array.from(projects).join(" · ") + " 运营概览"),
    ),
    element(
      "div",
      "rollup",
      element("span", "", rows.length + " 个仓库"),
      element("span", stalled ? "risk-text" : "ok-text", stalled + " 项预警"),
      ...(missing ? [element("span", "wait-text", missing + " 项待更新")] : []),
    ),
  );
  const status = element(
    "div",
    "report-meta",
    element("span", "", "连续 " + plan.threshold + " 天无提交标红 · 趋势按 UTC 统计"),
    element("span", "", "采集于 " + toTime(data.captured) + " UTC+8"),
  );
  const sources = element("section", "source-list", ...rows.map((r) => sourceCard(r, plan, choices)));
  const method = element("details", "method", element("summary", "", "统计口径与快照摘要"));
  method.append(
    element(
      "p",
      "",
      "每个仓库独立统计，镜像之间可能有重叠。默认分支按提交时间计算非合并提交，使用 Git 作者邮箱去重，曲线按首次贡献累计。平台账号和邮箱人数可能不同。",
    ),
    element(
      "p",
      "",
      "Stars、Forks、开放 Issue 与开放 PR 从采集开始记录每日最近一次观测。只有一个样本时只画一个点。采集异常或超过一小时未更新时暂停停滞判断。",
    ),
    info("Spec 摘要", spec.digest),
    info("指标快照", data.digest),
    info("采集间隔", data.interval / 60 + " 分钟"),
    info("采集时间", stamp(data.captured)),
  );
  root.replaceChildren(heading, status, sources, method);
}

function stale(settings, now = Math.floor(Date.now() / 1000)) {
  const next = structuredClone(settings);
  for (const row of next.data.items) {
    if (
      row.metrics &&
      (now - row.metrics.success > next.data.freshness || row.metrics.success - now > 300)
    ) {
      row.state = "stale";
      row.idle = null;
    }
  }
  return next;
}
function runPublished(template) {
  const packed = Uint8Array.from(atob(template.content.textContent.trim()), (c) => c.charCodeAt(0));
  const publication = JSON.parse(new TextDecoder().decode(packed));
  const root = document.getElementById("report");
  const local = location.protocol === "file:" || location.pathname !== "/published";
  const choices = new Map();
  const interval = element("span", "connection");
  const header = element(
    "header",
    "live-top",
    element("b", "", "GitFab"),
    element("span", "", "项目运营"),
    interval,
    element("span", "", "Spec " + publication.spec.digest.slice(7, 15)),
  );
  root.before(header);
  const endpoint = location.origin + "/api/insights";
  let settings = publication;
  renderReport(root, local ? settings : stale(settings), choices);
  if (local) {
    interval.textContent = "离线快照 · 发布于 " + stamp(publication.published);
    return;
  }
  const tab = crypto.randomUUID();
  let active = false;
  const reload = async () => {
    if (active || document.hidden) return;
    active = true;
    try {
      const res = await fetch(endpoint, {
        method: "POST",
        headers: { "Content-Type": "application/json", "X-GitFab-Tab": tab },
        body: JSON.stringify({ op: "read", version: publication.spec.digest }),
        signal: AbortSignal.timeout(12000),
      });
      const reply = await res.json();
      if (!res.ok || !reply.ok) throw new Error();
      interval.textContent =
        (reply.active ? "当前版本" : "历史版本") + " · " + toTime(reply.data.now) + " 已同步";
      if (
        settings.data.digest !== reply.data.digest ||
        settings.data.items.some(
          (r, i) => r.state !== reply.data.items[i].state || r.idle !== reply.data.items[i].idle,
        )
      ) {
        settings = { ...publication, data: reply.data };
        renderReport(root, settings, choices);
      }
    } catch {
      interval.textContent = "连接中断 · 保留上次快照";
      settings = stale(settings);
      renderReport(root, settings, choices);
    } finally {
      active = false;
    }
  };
  reload();
  setInterval(reload, 60000);
  document.addEventListener("visibilitychange", reload);
}
const codeTemplate = document.getElementById("gitfab-program");
if (codeTemplate) runPublished(codeTemplate);
