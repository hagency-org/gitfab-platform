export async function mount(root, runtime) {
  const { escape: esc, clock, ico, badge } = runtime;
  function render() {
    const info = runtime.data,
      live = info?.active,
      receipt = info?.expected;
    const normal = live?.matches;
    const state = !live ? "服务不可用" : normal ? "服务运行正常" : "正在运行其他版本";
    const pulse = ico("M1 12h6l2-7 4 14 3-10 2 3h5");
    const rows = [
      ["版本号", "tag"],
      ["完整提交", "sha"],
    ]
      .map(
        ([name, key]) =>
          `<div class="version-line"><b>${name}</b><code data-source="receipt" data-field="${key}">${esc(receipt?.[key] || "未读到")}</code><code data-source="current" data-field="${key}" class="${live && receipt[key] !== live[key] ? "mismatch" : ""}">${esc(live?.[key] || "不可用")}</code></div>`,
      )
      .join("");
    root.innerHTML = `<div class="status-hero box ${normal ? "healthy" : live ? "warning" : "offline"}">
      <div class="signal">${pulse}</div><div class="grow"><h2>${state}</h2><p>${live ? "已读取 /health 与 /version" : "恢复服务后点击右上角刷新"}</p></div>
      <div class="checked"><small>最近检查</small><b>${info ? clock(info.checked) : "未完成"}</b></div>
    </div>
    <section class="box">
      <div class="row between"><h2>版本核对</h2>${badge(!live ? "待核对" : normal ? "完全一致" : "请检查差异", normal ? "ok" : "warn")}</div>
      <div class="version-table"><div class="version-line head"><b>字段</b><b>任务回执</b><b>当前运行</b></div>${rows}</div>
      <div class="meta-strip"><span>任务</span><code>${esc(runtime.run)}</code></div>
    </section>
    <section class="box">
      <div class="row between wrap"><div><h2>接口检查</h2><p>检查正常访问、未知路径和错误方法。</p></div>
        <button class="primary" id="test-api" ${normal ? "" : "disabled"}>运行 4 项检查</button></div>
      <div id="api-results" role="status"></div>
    </section>`;
    const button = root.querySelector("#test-api"),
      results = root.querySelector("#api-results");
    button.onclick = async () => {
      results.textContent = "";
      button.disabled = true;
      try {
        const data = await runtime.sample();
        if (
          data.health?.status !== "ok" ||
          data.version?.git_sha !== receipt.sha ||
          data.version?.version !== receipt.tag ||
          data.missing?.error !== "not_found" ||
          data.wrong_method?.error !== "method_not_allowed"
        )
          throw Error("响应与回执或接口要求不符。");
        results.innerHTML = `<div class="api-grid">${[
          ["GET /health", 200],
          ["GET /version", 200],
          ["GET /not-defined", 404],
          ["POST /version", 405],
        ]
          .map(([route, code]) => `<div><code>${route}</code>${badge(String(code), "ok")}</div>`)
          .join("")}</div>`;
      } catch (error) {
        if (!runtime.data?.active?.matches) {
          render();
          return;
        }
        results.textContent = error.message;
      } finally {
        button.disabled = false;
      }
    };
  }
  runtime.onRefresh = render;
  render();
}
