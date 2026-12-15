"use strict";
const el = (id) => document.getElementById(id);
const data = JSON.parse(el("data").textContent);
const escapeHTML = (s) =>
  String(s).replace(
    /[&<>"']/g,
    (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c],
  );
const text = (id, s) => (el(id).textContent = s);
const list = data.projects;
const num = (v) => String(v).padStart(2, "0");
const sums = (k) => list.reduce((a, r) => a + r[k], 0);
const icons = (n) => `<span class="icon num">${num(n)}</span>`;
const child = (tag, s, parent) => {
  const item = document.createElement(tag);
  item.innerHTML = s;
  parent.appendChild(item);
  return item;
};
text("date", data.date + " · 现场准备");
text("revision", "SOURCE  " + data.revision.slice(0, 12));
el("workshop").href = data.workshop + "/?view=acceptance";
el("print").addEventListener("click", () => window.print());
text(
  "recap",
  "本批共核对 " +
    list.length * 2 +
    " 个任务、" +
    sums("thread_pairs") +
    " 对线程消息与看板评论。版本按回执时间排列，标签中的数字不表示先后。",
);
if (data.batches?.length) {
  const [display, repeat] = data.batches;
  const note = el("batch-note");
  note.hidden = false;
  const old = display.commands - display.matches;
  const versionNote = old ? "其中 " + old + " 份回退记录保留当时的程序版本。" : "全部使用随附程序。";
  const extra = repeat
    ? "<div><b>独立重演</b><p>另一个本机房间重新执行五个项目，完成五次回退。" +
      repeat.matches +
      " 份成功报告的入口、验收脚本和程序摘要一致，另核对了 " +
      repeat.pairs +
      ' 对回写。两批分别计数。</p><a class="anchor" href="repeat/evidence/index.json">查看重演任务 ↗</a></div>'
    : "";
  note.innerHTML =
    "<div><b>展示批次</b><p>五个主版本按任务号复核，共有 " +
    display.commands +
    " 份不同的命令记录。" +
    versionNote +
    '</p><a class="anchor" href="materials.md">查看版本对照 ↗</a></div>' +
    extra;
  if (repeat) el("recap").textContent += " 独立重演另完成五项交付和五次回退。";
  if (data.interventions?.length) {
    const item = data.interventions[0];
    const issue = item.missing_ledger_sample
      ? "旧版测试镜像缺少账本样例，三次编译未通过。修复构建脚本后，新任务独立完成验收演练。"
      : "三次审查未通过。原任务保留，新请求另行验证。";
    note.innerHTML +=
      '<div class="intervention"><b>' +
      escapeHTML(item.project) +
      " · 返工上限实测</b><p>" +
      issue +
      " 原任务两次自动返工后转人工，没有发布。" +
      item.events +
      " 条事件中 " +
      item.signed +
      ' 条带签名，异常任务单独保留。</p><a class="anchor" href="repeat/observations/rejected.json">查看异常记录 ↗</a>　<a class="anchor" href="repeat/observations/rejected/' +
      encodeURIComponent(item.run) +
      '/events.jsonl">下载原始事件 ↗</a></div>';
    el("recap").textContent +=
      " " + item.project + " 另有一次失败记录，两次返工后转人工，修复后用新任务通过。";
  }
}
const counters = [
  ["交付项目", list.length + " / 5", "签名与原卡已核对"],
  ["单元测试", sums("tests"), "主版本通过数"],
  ["黑盒检查", sums("blackbox"), "五个项目合计"],
  ["回退验证", list.filter((r) => r.restored === r.version).length + " / 5", "版本、提交和镜像一致"],
  ["人工核验", data.confirmed + " / " + data.items, "待双方逐项确认"],
];
el("metrics").innerHTML = counters
  .map(([k, v, h]) => `<div class="metric"><h3>${k}</h3><b class="num">${v}</b><p>${h}</p></div>`)
  .join("");
function openProject(index, save = true) {
  const row = list[index],
    dir = "evidence/" + encodeURIComponent(row.acceptance_run_id) + "/";
  const ref = (file, label, download = false) =>
    `<a href="${dir}${file}" ${download ? "download" : 'target="_blank" rel="noopener noreferrer"'}>${label} ${download ? "↓" : "↗"}</a>`;
  Array.from(el("project-list").children).forEach((b, i) =>
    b.setAttribute("aria-current", String(i === index)),
  );
  const links = [
    ["summary.md", "项目摘要"],
    ["git-evidence.json", "提交与差异"],
    ["test-report.json", "测试报告"],
    ["reviewer-verdict.json", "审查结论"],
    ["matrix-anchors.json", "房间读回"],
    ["release-receipt.json", "部署回执"],
    ["sbom.spdx.json", "SBOM"],
    ["rollback-report.json", "回退报告"],
  ];
  const pairs = [
    ["交付版本", row.version],
    ["新版本", row.second],
    ["回退结果", row.restored],
  ];
  const details = [
    ["提交 SHA", row.sha],
    ["看板卡片", row.board_id],
    ["OCI 摘要", row.image_ref.split("@").at(-1)],
  ];
  el("case").innerHTML =
    `<div class="case-top"><div><h3>${escapeHTML(row.title)}</h3><p>${row.project}&nbsp; · &nbsp;${row.backend} 路线&nbsp; · &nbsp;本地 Git</p></div><span class="pill">已复验回退</span></div>
 <div class="steps">${pairs.map(([name, value]) => `<div class="step"><i>✓</i><div><label>${name}</label><code>${escapeHTML(value)}</code></div></div>`).join("")}</div>
 <div class="tally">${[
   ["单元", row.tests],
   ["黑盒", row.blackbox],
   ["线程与评论", row.thread_pairs + " 对"],
   ["Token", row.tokens],
 ]
   .map(([k, v]) => `<span>${k}<b>${v}</b></span>`)
   .join("")}</div>
 <div class="line"></div>
 ${details.map(([k, v]) => `<div class="hash"><label>${k}</label><span>${escapeHTML(v)}</span></div>`).join("")}
 <div class="evidence-grid">${links.map((a) => ref(...a)).join("")}</div>
 <div class="linkrow">${ref("delivery.tar.gz", "主版本签名包", true)}${ref("rollback/delivery.tar.gz", "回退签名包", true)}<a href="${data.workshop}/?view=audit&amp;run=${row.run}" target="_blank" rel="noopener noreferrer">本机审计 ↗</a></div>`;
  if (save)
    try {
      history.replaceState(null, "", "#" + row.project);
    } catch {}
}
const pick = el("project-list");
list.forEach((r, i) => {
  const btn = child(
    "button",
    `${icons(i + 1)}<div><b>${escapeHTML(r.title)}</b><p>${r.project} · ${r.blackbox} 项黑盒检查</p></div>`,
    pick,
  );
  btn.className = "project";
  btn.addEventListener("click", () => openProject(i));
  const p = child(
    "div",
    `<b>${r.project}　${escapeHTML(r.title)}</b>　${r.tests} 项单测 · ${r.blackbox} 项黑盒 · ${r.thread_pairs} 对回写<code>${r.version} → ${r.second} → ${r.restored}　/　${r.sha}</code><code>${r.acceptance_run_id}　/　${r.board_id}</code>`,
    el("print-table"),
  );
  p.className = "case-print";
});
openProject(
  Math.max(
    0,
    list.findIndex((r) => "#" + r.project === location.hash),
  ),
  false,
);
const screens = [
  ["monitor", "监控大屏", "执行队伍、用量和部署"],
  ["studio", "软件工坊", "任务阶段、Spec 与审核"],
  ["audit", "证据与账本", "签名记录、检索与下载"],
  ["acceptance", "验收清单", "自动关联与人工核验"],
];
function showScreen(index) {
  Array.from(el("screen-pick").children).forEach((b, i) =>
    b.setAttribute("aria-current", String(i === index)),
  );
  const [name, title] = screens[index];
  el("hero-img").src = "observations/" + name + ".png";
  el("hero-img").alt = title + "截图";
}
screens.forEach(([, name, copy], i) =>
  child("button", `<b>${name}</b><p>${copy}</p>`, el("screen-pick")).addEventListener("click", () =>
    showScreen(i),
  ),
);
showScreen(0);
el("enlarge").addEventListener("click", () => {
  el("zoom-image").src = el("hero-img").src;
  el("zoom-image").alt = el("hero-img").alt;
  el("zoom").showModal();
  el("zoom").scrollTop = 0;
});
el("close").addEventListener("click", () => el("zoom").close());
el("zoom").addEventListener("click", (e) => {
  if (e.target === el("zoom")) el("zoom").close();
});
el("heads").innerHTML = data.heads
  .map(
    (h) =>
      `<div class="headrow"><b>${h.id} · ${h.backend}</b><code>${h.baseline.slice(0, 12)}</code></div>`,
  )
  .join("");
el("fingerprints").innerHTML = Object.entries(data.public_keys)
  .map(([file, hash]) => `<b>${escapeHTML(file)} · SHA-256</b><code>${escapeHTML(hash.slice(7))}</code>`)
  .join("");
const links = Array.from(document.querySelectorAll("nav a"));
function updateNav() {
  const y = window.scrollY + 150;
  let n = 0;
  links.forEach((a, i) => {
    if (el(a.hash.slice(1)).offsetTop <= y) n = i;
  });
  if (window.innerHeight + window.scrollY + 2 >= document.body.scrollHeight) n = links.length - 1;
  links.forEach((a, i) => a.classList.toggle("active", i === n));
}
window.addEventListener("scroll", updateNav, { passive: true });
updateNav();
