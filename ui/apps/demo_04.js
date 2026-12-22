export async function mount(root, runtime) {
  const { escape: esc, badge, say } = runtime;
  root.innerHTML = `<section class="box">
    <div class="row between wrap">
      <div><h2>变更记录</h2><p>冻结输入 · v1.0.0 · 2026-11-12</p></div>
      <div class="row wrap"><button id="load-changes">载入 10 条变更</button>
      <button id="generate" class="primary" disabled>生成发布说明</button></div>
    </div>
    <details id="changes" hidden><summary></summary><ol id="entries"></ol></details>
    <div id="release-status" role="status"></div>
  </section>
  <section class="box">
    <div class="row between wrap"><h2>发布预览</h2>
      <div class="row"><button id="copy" disabled>复制正文</button><button id="download" disabled>下载 .md</button></div>
    </div>
    <div id="release-empty" class="empty">请先载入样例，再生成发布说明。</div>
    <div id="output" hidden>
      <div class="meta-strip"><span>SHA-256</span><code id="digest"></code></div>
      <article id="preview"></article>
      <details><summary>查看 Markdown 原文</summary><pre id="raw"></pre></details>
    </div>
  </section>`;
  const q = (id) => root.querySelector("#" + id);
  let input,
    body,
    seq = 0;
  function reset() {
    body = null;
    q("output").hidden = true;
    q("release-empty").hidden = false;
    q("copy").disabled = q("download").disabled = true;
    for (const name of ["digest", "preview", "raw"]) q(name).replaceChildren();
    q("release-status").replaceChildren();
  }
  function error(message) {
    reset();
    q("release-status").innerHTML = `<p class="error">${esc(message)}</p>`;
    q("release-empty").textContent = "当前没有可用结果。";
  }
  async function run(load) {
    const runId = ++seq;
    reset();
    if (load) {
      input = null;
      q("changes").hidden = true;
      q("entries").replaceChildren();
    }
    q("generate").disabled = q("load-changes").disabled = true;
    q("release-empty").textContent = load ? "正在读取冻结样例…" : "正在生成并比对发布说明…";
    try {
      if (load) {
        const data = await runtime.sample("inputs");
        if (runId !== seq) return;
        if (data.entries?.length !== 10 || !/^sha256:[0-9a-f]{64}$/.test(data.expected))
          throw Error("冻结样例不完整。");
        input = data;
        const details = q("changes");
        details.hidden = false;
        details.open = true;
        details.querySelector("summary").textContent = `原始变更 · ${input.entries.length} 条`;
        const seen = new Set();
        q("entries").innerHTML = input.entries
          .map((item) => {
            const repeated = seen.has(item.id);
            seen.add(item.id);
            return `<li><code>${esc(item.ref)}</code> <span>${esc(item.title)} ${repeated ? badge("重复 ID", "warn") : ""}</span> <small>@${esc(item.author)}</small></li>`;
          })
          .join("");
        q("release-empty").textContent = "已载入变更，点击「生成发布说明」。";
      } else {
        const data = await runtime.sample();
        if (runId !== seq) return;
        if (typeof data.body !== "string" || data.raw !== input.entries.length || data.unique !== 9)
          throw Error("生成记录和冻结样例不一致。");
        const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(data.body));
        const actual =
          "sha256:" +
          Array.from(new Uint8Array(digest), (v) => v.toString(16).padStart(2, "0")).join("");
        if (runId !== seq) return;
        if (actual !== data.digest || actual !== input.expected)
          throw Error("摘要不一致，已禁用复制和下载。");
        body = data.body;
        q("changes").open = false;
        q("release-status").innerHTML =
          `<div class="row wrap">${badge(`原始 ${data.raw} 条`)}${badge(`去重后 ${data.unique} 条`)}${badge("摘要一致", "ok")}</div>`;
        q("release-empty").hidden = true;
        q("output").hidden = false;
        q("copy").disabled = q("download").disabled = false;
        q("raw").textContent = body;
        q("digest").textContent = actual.slice(7);
        for (const line of body.split("\n")) {
          if (!line) continue;
          const row = document.createElement(
            line.startsWith("## ") ? "h4" : line.startsWith("# ") ? "h3" : "p",
          );
          row.textContent = line.replace(/^##? /, "").replace(/^- /, "• ");
          q("preview").append(row);
        }
      }
    } catch (err) {
      if (runId === seq) error(err.message);
    } finally {
      q("load-changes").disabled = false;
      q("generate").disabled = !input;
    }
  }
  q("load-changes").onclick = () => run(true);
  q("generate").onclick = () => run(false);
  q("download").onclick = () => {
    if (!body) return;
    const a = document.createElement("a");
    a.href = URL.createObjectURL(new Blob([body], { type: "text/markdown;charset=utf-8" }));
    a.download = "release-v1.0.0.md";
    a.click();
    setTimeout(() => URL.revokeObjectURL(a.href), 30000);
  };
  q("copy").onclick = async () => {
    if (!body) return;
    try {
      await navigator.clipboard.writeText(body);
      say("已复制 Markdown 正文");
    } catch {
      q("raw").closest("details").open = true;
      say("复制受限，请在原文中手动复制。");
    }
  };
  runtime.onRefresh = () => {
    if (!runtime.data?.active?.matches) {
      seq++;
      error("服务不可用或版本已变更。");
    }
  };
}
