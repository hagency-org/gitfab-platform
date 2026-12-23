"use strict";
const el = (id) => document.getElementById(id);

const tabKey = "gitfab-studio";
if (!sessionStorage.getItem(tabKey)) sessionStorage.setItem(tabKey, crypto.randomUUID());
const session = sessionStorage.getItem(tabKey);
const actions = ["history", "refresh", "generate", "confirm"];
// Presets reflect the signed catalogue. A removed project should never be suggested.
function presets(catalogue) {
  const names = [...new Set(catalogue.map((s) => s.name))];
  const first = names[0], last = names.at(-1);
  const all = new Set(catalogue.map((s) => s.host)).size === 3;
  const examples = [
    [all ? "三平台概览" : "项目概览", "生成项目运营大屏，近 30 天展示全部指标，连续 7 天无提交标红。"],
    ["贡献增长", "生成 " + first + " 贡献者曲线，近 90 天，连续 14 天无提交标红。"],
    ["停滞预警", "生成 " + last + " 运营大屏，近 14 天展示全部指标，连续 30 天无提交标红。浅色。"],
  ];
  el("presets").replaceChildren(...examples.map(([label, phrase]) =>
    button(label, () => example(phrase), "mini")));
}
let model = null,
  busy = false,
  dirty = false,
  selection = null,
  selected = new Map();
function button(label, fn, kind = "") {
  const b = element("button", kind, label);
  b.type = "button";
  b.onclick = fn;
  return b;
}
function note(message, error = false) {
  el("note").textContent = message;
  el("note").classList.toggle("error", error);
}
function setState() {
  for (const id of actions) el(id).disabled = busy || (!model && id !== "refresh");
  el("goal").disabled = busy;
  for (const item of document.querySelectorAll("#presets button, #options input, #options select"))
    item.disabled = busy || !model;
  if (selection && !selection.valid) el("generate").disabled = true;
  el("confirm").disabled = busy || dirty || !model?.saved;
  el("state").textContent = busy
    ? "处理中"
    : dirty
      ? "待重新生成"
      : model?.saved
        ? "待确认"
        : model
          ? model.draft.digest === model.history.active
            ? "已发布"
            : "示例预览"
          : "未加载";
  el("generate").textContent = busy
    ? "正在处理…"
    : model?.saved || dirty
      ? "重新生成预览 →"
      : "生成预览 →";
}
function edit() {
  selection = null;
  dirty = true;
  setState();
  note("预览仍是上一版。请重新生成后再确认。");
}
function example(phrase) {
  el("goal").value = phrase;
  edit();
  el("goal").focus();
}
el("goal").oninput = edit;

async function send(body) {
  const res = await fetch("/api/insights", {
    method: "POST",
    headers: { "Content-Type": "application/json", "X-GitFab-Tab": session },
    body: JSON.stringify(body),
    signal: AbortSignal.timeout(12000),
  });
  if (!res.ok) throw Error("请求未完成，请重试。");
  const response = await res.json();
  if (!response.ok) throw Error(response.error || "请核对快照状态");
  return response;
}
async function work(fn) {
  if (busy) return;
  busy = true;
  setState();
  try {
    await fn();
  } catch (e) {
    note(e.message || "无法读取工坊", true);
  } finally {
    busy = false;
    setState();
  }
}
function pick(key, label, checked) {
  const input = element("input");
  input.type = "checkbox";
  input.value = key;
  input.checked = checked;
  input.onchange = customized;
  return element("label", "choice", input, label);
}
function sourceLabel(source) {
  return element(
    "span", "source-choice",
    element("b", "", source.name + " / " + HOSTS[source.host]),
    element("small", "", source.repo),
  );
}
function selectionCount(count, fields) {
  el("selection-count").textContent = count + " 个仓库 · " + fields + " 项";
}
function options(model) {
  selection = null;
  const plan = model.draft.plan;
  presets(model.catalogue);
  el("range").value = String(plan.window);
  el("threshold").value = String(plan.threshold);
  el("theme").value = plan.dark ? "dark" : "light";
  el("sources").replaceChildren(
    ...model.catalogue.map((s) =>
      pick(s.id, sourceLabel(s), plan.sources.some((t) => t.id === s.id)),
    ),
  );
  el("fields").replaceChildren(
    ...Object.entries(METRICS).map(([k, label]) => pick(k, label, plan.fields.includes(k))),
  );
  selectionCount(plan.sources.length, plan.fields.length);
}
// Only group by name when that expression selects exactly these mirrors.
function sourceExpression(sources) {
  const names = new Set(sources.map((s) => s.name));
  const hosts = new Set(sources.map((s) => s.host));
  const named = model.catalogue.filter((s) => names.has(s.name));
  if (named.length === sources.length) return [...names].join("、");
  if (named.filter((s) => hosts.has(s.host)).length === sources.length)
    return [...names].join("、") + " 在 " + [...hosts].map((h) => HOSTS[h]).join("、");
  return sources.map((s) => s.id).join("、");
}
function customized() {
  if (busy || !model) return;
  dirty = true;
  const checked = (key) => [...el(key).querySelectorAll("input:checked")].map((n) => n.value);
  const ids = checked("sources");
  const sources = model.catalogue.filter((s) => ids.includes(s.id));
  const fields = checked("fields");
  selectionCount(sources.length, fields.length);
  const threshold = el("threshold").valueAsNumber;
  const days = Number(el("range").value);
  const dark = el("theme").value === "dark";
  if (!sources.length || !fields.length || !el("threshold").validity.valid) {
    selection = { valid: false };
    setState();
    note("至少选一个仓库和一项指标，停滞天数须为 1 至 365 的整数。", true);
    return;
  }
  const labels = { ...METRICS, commits: "提交量", issues: "Issue", prs: "PR" };
  const measures = fields.map((k) => labels[k]).join("、");
  const text = `生成 ` + sourceExpression(sources) +
    ` 的运营大屏，近 ` + days + ` 天展示 ` + measures +
    `，连续 ` + threshold + ` 天无提交标红。` + (dark ? "深色。" : "浅色。");
  el("goal").value = text;
  selection = { valid: true, request: { sources, fields, window: days, threshold, dark } };
  setState();
  note("已更新需求。生成预览后核对仓库、指标和告警。");
}
for (const id of ["range", "threshold", "theme"]) el(id).oninput = customized;

function specs(spec) {
  const plan = spec.plan;
  const detail = element(
    "details",
    "spec-hash",
    element("summary", "", "查看 Spec 和生成器摘要"),
    info("Spec", spec.digest),
    info("生成器", spec.engine),
  );
  if (spec.previous) detail.append(info("前一版本", spec.previous));
  const range = element("div", "spec-details");
  for (const s of plan.sources)
    range.append(element("div", "scope-row", s.name, element("span", "", HOSTS[s.host])));
  return [
    element(
      "div",
      "spec-heading",
      element("strong", "", "需求规格"),
      element("span", "revision", "Spec v" + spec.revision),
    ),
    range,
    info("趋势周期", plan.window + " 天"),
    info("停滞告警", plan.threshold + " 天无非合并提交"),
    info("主题", plan.dark ? "深色" : "浅色"),
    element("p", "fields", plan.fields.map((k) => METRICS[k]).join(" · ")),
    detail,
  ];
}
function show(response, keepText = false) {
  const old = el("goal").value;
  const different = keepText && dirty;
  model = response;
  el("latest").hidden = !model.history.active;
  el("caption").textContent = model.saved ? "草稿预览 · 尚未发布" : "示例预览 · 真实数据";
  if (!different) {
    dirty = false;
    el("goal").value = model.draft.plan.text;
    options(model);
  } else {
    el("goal").value = old;
  }
  el("draft").replaceChildren(...specs(model.draft));
  renderReport(el("report"), model, selected);
  note(
    different
      ? "已刷新数据。文字改动仍需重新生成。"
      : model.saved
        ? "已根据需求生成页面。请核对范围和阈值。"
        : "输入文字或选择仓库与指标，生成后可继续修改。",
  );
}
function openView(keepText = false) {
  return work(async () => show(await send({ op: "open" }), keepText));
}
async function refreshPublished() {
  const key = model.draft.digest;
  const response = await send({ op: "read", version: key });
  if (model.draft.digest !== key) return;
  const status = response.active ? "已发布" : "历史版本";
  el("caption").textContent = status + " · " + key.slice(7, 17);
  if (
    response.data.digest !== model.data.digest ||
    response.data.items.some(
      (item, i) => item.state !== model.data.items[i].state || item.idle !== model.data.items[i].idle,
    )
  ) {
    model.data = response.data;
    renderReport(el("report"), model, selected);
  }
}
el("refresh").onclick = () => (model?.published ? work(refreshPublished) : openView(true));
el("generate").onclick = () =>
  work(async () => {
    if (selection && !selection.valid) return;
    const text = el("goal").value;
    const response = await send({
      op: "draft",
      selection: selection?.request,
      text,
      previous: model.saved ? model.draft.digest : null,
    });
    selected = new Map();
    show(response);
    el("options").open = false;
  });
function expand() {
  const large = document.body.classList.toggle("expanded");
  el("expand").setAttribute("aria-expanded", String(large));
  el("expand").textContent = large ? "返回编辑" : "放大预览";
}
el("expand").onclick = expand;
function modal(title, ...parts) {
  el("dialog-title").textContent = title;
  el("dialog-body").replaceChildren(...parts);
  if (!el("modal").open) el("modal").showModal();
}
el("close").onclick = () => el("modal").close();
function versionLinks(key) {
  const href = "/published?v=" + encodeURIComponent(key);
  const url = external(href, "打开此版本");
  const download = element("a", "small", "下载网页");
  download.href = href;
  download.download = "gitfab-" + key.slice(7, 17) + ".html";
  const copy = button(
    "复制地址",
    async () => {
      try {
        await navigator.clipboard.writeText(url.href);
        copy.textContent = "已复制";
      } catch {
        copy.textContent = url.href;
      }
    },
    "small",
  );
  return element("div", "version-links", url, download, copy);
}
function complete(payload) {
  model.saved = false;
  model.published = true;
  model.history = payload.history;
  el("latest").hidden = false;
  model.draft = payload.spec;
  model.data = payload.data;
  selected = new Map();
  dirty = false;
  el("goal").value = model.draft.plan.text;
  el("draft").replaceChildren(...specs(model.draft));
  options(model);
  renderReport(el("report"), model, selected);
  el("caption").textContent = "已发布 · " + payload.version.slice(7, 17);
  note("当前版本已更新，在发布记录中可以恢复旧版本。");
  modal(
    "大屏已发布",
    element(
      "p",
      "",
      "此版本保留当前 Spec 和生成的页面代码。在线地址每分钟检查采集结果，下载的网页保留发布时快照。",
    ),
    versionLinks(payload.version),
    info("版本", payload.version),
    external("/published", "打开当前生效版本"),
  );
}
async function publish(request) {
  el("modal").close();
  return work(async () => complete(await send(request)));
}
el("confirm").onclick = () => {
  if (!model?.saved || dirty || busy) return;
  const spec = model.draft;
  modal(
    "确认本次发布",
    element("p", "", spec.plan.text),
    ...specs(spec),
    element(
      "p",
      "",
      "只有已获当前工坊访问权限的成员能打开这个地址。发布不会合并仓库或代签 Hagency 任务。",
    ),
    button("确认发布此版本", () => publish({ op: "publish", digest: spec.digest }), "primary"),
  );
};
function versions() {
  const history = model.history;
  const out = element("div", "history");
  if (!history.versions.length)
    out.append(element("p", "", "这里还没有已发布版本。生成预览并确认后，可在这里切换和下载。"));
  for (const v of history.versions) {
    const row = element(
      "section",
      "version",
      element("strong", "", v.active ? "当前版本" : "已存档", " · " + v.digest.slice(7, 17)),
      element("p", "", v.text),
      element("small", "", stamp(v.published)),
      versionLinks(v.digest),
    );
    if (!v.active)
      row.append(
        button(
          "恢复此版本",
          () =>
            modal(
              "恢复大屏版本",
              element("p", "", v.text),
              info("版本", v.digest),
              element("p", "", "当前生效地址将指向此版，其他版本的独立链接不变。"),
              button(
                "确认恢复",
                () => publish({ op: "activate", digest: v.digest, head: history.head }),
                "primary",
              ),
            ),
          "small",
        ),
      );
    out.append(row);
  }
  modal("发布记录", out);
}
el("history").onclick = () =>
  work(async () => {
    model.history = (await send({ op: "open" })).history;
    versions();
  });
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && document.body.classList.contains("expanded") && !el("modal").open) expand();
});
setInterval(async () => {
  if (!model || busy || document.hidden || el("modal").open) return;
  const key = model.draft.digest;
  try {
    if (model.published) {
      await refreshPublished();
      return;
    }
    const response = await send({ op: "open" });
    if (busy || model.draft.digest !== key || response.saved !== model.saved) return;
    const same = JSON.stringify(response.draft.plan) === JSON.stringify(model.draft.plan);
    if (!same || (response.saved && response.draft.digest !== key)) return;
    if (
      model.data.digest !== response.data.digest ||
      model.data.items.some((row, i) => row.state !== response.data.items[i].state)
    ) {
      model.data = response.data;
      renderReport(el("report"), model, selected);
    }
    model.history = response.history;
  } catch {
    model = stale(model);
    renderReport(el("report"), model, selected);
    note("未能获取最新快照，当前展示上次核验结果。", true);
  }
}, 60000);
openView();
