export async function mount(root, runtime) {
  const { escape: esc, badge } = runtime;
  root.innerHTML = `<div class="split md-grid">
    <section class="box">
      <div class="row between wrap"><h2>Markdown 原文</h2><div class="row">
        <button data-input="combined">问题样例</button><button data-input="clean">干净样例</button>
      </div></div>
      <label class="sr-only" for="markdown">Markdown 原文</label>
      <textarea id="markdown" rows="13" spellcheck="false" placeholder="在这里输入 Markdown，或载入样例…"></textarea>
      <div class="row between wrap"><small id="bytes"></small><button id="check-markdown" class="primary">检查文档</button></div>
    </section>
    <section class="box">
      <div class="row between wrap"><h2>检查结果</h2><div id="totals" class="row"></div></div>
      <div id="issues" role="status"></div>
    </section>
  </div>
  <p class="callout">输入上限为 8 KiB。按 UTF-8 字节计数。点击诊断可选中对应行，编辑内容只作为纯文本发送给检查服务。</p>`;
  const q = (id) => root.querySelector("#" + id);
  const doc = q("markdown"),
    issues = q("issues"),
    counts = q("totals");
  const bytes = () => new TextEncoder().encode(doc.value).byteLength;
  function clear(msg = "输入原文或载入样例，然后点击检查。", error = false) {
    counts.replaceChildren();
    issues.className = error ? "error" : "empty";
    issues.textContent = msg;
  }
  function dirty() {
    const size = bytes();
    q("bytes").textContent = `${size} B / 8 KiB`;
    q("bytes").className = size > 8192 ? "error" : "";
    q("check-markdown").disabled = size > 8192;
    if (size > 8192) clear("文档超过 8 KiB，请缩短内容后再检查。", true);
    else clear(doc.value ? "原文尚未检查。" : undefined);
  }
  const busy = (on) => {
    for (const button of root.querySelectorAll("button")) button.disabled = on;
    if (!on && bytes() > 8192) q("check-markdown").disabled = true;
  };
  doc.oninput = dirty;
  async function load(which) {
    const prior = doc.value;
    busy(true);
    clear("正在读取冻结样例…");
    try {
      const samples = await runtime.sample("inputs");
      if (prior === doc.value) {
        doc.value = samples[which];
        dirty();
        doc.focus();
      }
    } catch (e) {
      clear(e.message, true);
    } finally {
      busy(false);
    }
  }
  for (const button of root.querySelectorAll("[data-input]"))
    button.onclick = () => load(button.dataset.input);
  q("check-markdown").onclick = async () => {
    if (bytes() > 8192) {
      dirty();
      return;
    }
    const text = doc.value;
    clear("正在检查…");
    busy(true);
    try {
      const data = await runtime.sample(undefined, text);
      if (doc.value !== text || data.input !== text) {
        dirty();
        return;
      }
      const { summary, findings } = data.response;
      counts.innerHTML =
        badge(`${summary.error} 个错误`, summary.error ? "bad" : "ok") +
        badge(`${summary.warning} 个警告`, summary.warning ? "warn" : "ok");
      issues.className = "";
      issues.innerHTML = findings.length
        ? findings
            .map(
              (f) =>
                `<button class="diagnosis" data-line="${Number(f.line)}"><span class="row">${badge(f.severity === "error" ? "错误" : "警告", f.severity === "error" ? "bad" : "warn")}<code>${esc(f.rule_id)}</code><small>第 ${Number(f.line)} 行 ↗</small></span><span>${esc(f.message)}</span></button>`,
            )
            .join("")
        : '<div class="empty positive">检查通过，未发现问题。</div>';
    } catch (e) {
      clear(e.message, true);
    } finally {
      busy(false);
    }
  };
  issues.onclick = (e) => {
    const target = e.target.closest("[data-line]");
    if (!target) return;
    const lines = doc.value.split("\n"),
      n = Number(target.dataset.line) - 1;
    if (n < 0 || n >= lines.length) return;
    const start = lines.slice(0, n).reduce((sum, line) => sum + line.length + 1, 0);
    doc.focus();
    doc.setSelectionRange(start, start + lines[n].length);
    doc.scrollTop = Math.max(
      0,
      n * parseFloat(getComputedStyle(doc).lineHeight) - doc.clientHeight / 2,
    );
  };
  runtime.onRefresh = () => {
    if (!runtime.data?.active?.matches) clear("服务不可用或版本已变更，原文已保留。", true);
  };
  dirty();
}
