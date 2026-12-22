export async function mount(root, runtime) {
  const { escape: esc, badge } = runtime;
  const cases = [
    ["valid", "正常"],
    ["duplicate", "重复事件"],
    ["conflict", "同 ID 冲突"],
    ["tampered", "签名错误"],
    ["float", "非整数"],
  ];
  const dimensions = [
    ["by_project", "项目"],
    ["by_spec", "规格"],
    ["by_module", "模块"],
    ["by_contributor", "贡献者"],
  ];
  root.innerHTML = `<section class="box">
    <div class="row between wrap"><h2>Open Token 账本</h2>${badge("演示计量")}</div>
    <p>选择一份冻结样本，运行校验与分组复算。结果仅用于演示。</p>
    <div class="row wrap samples" role="group" aria-label="账本样例">${cases.map(([id, label]) => `<button data-case="${id}" aria-pressed="false">${label}</button>`).join("")}</div>
  </section>
  <div id="ledger" role="status"><div class="box empty">点击「正常」，查看汇总后再切换异常样例。</div></div>`;
  const ledger = root.querySelector("#ledger");
  const buttons = [...root.querySelectorAll("[data-case]")];
  let seq = 0;
  function rejected(data) {
    const faults = [
      ...(data.conflicts || []).map(
        (c) => `事件 ${c.event_id} 内容冲突，涉及第 ${c.lines.join("、")} 行`,
      ),
      ...(data.errors || []).map(
        (e) =>
          `第 ${e.line} 行 · ${{ bad_signature: "签名无效", non_integer: "计量值必须为整数" }[e.code] || "校验异常"}（${e.code}）`,
      ),
    ];
    ledger.innerHTML = `<section class="box"><div class="row between"><h2>无法入账</h2>${badge("已拒绝", "bad")}</div>
      <div class="alert">${faults.map((reason) => `<p>${esc(reason)}</p>`).join("")}</div>
      <p>异常样例未计入汇总。切换到「正常」即可重新校验。</p></section>`;
  }
  function report(data) {
    if (
      !Number.isSafeInteger(data.events) ||
      !Number.isSafeInteger(data.duplicates) ||
      data.duplicates < 0 ||
      data.events < data.duplicates
    )
      throw Error("事件计数无效。");
    const stats = { ...data, unique: data.events - data.duplicates };
    const groups = dimensions.map(([field, title]) => {
      const items = Object.entries(data[field]);
      if (
        items.some(([, value]) => !Number.isSafeInteger(value)) ||
        items.reduce((sum, [, value]) => sum + value, 0) !== data.total
      )
        throw Error("分项复算不一致。");
      return `<section class="box grouping" data-group="${field}">
        <div class="row between"><h2>按${title}</h2><small>合计 ${data.total}</small></div>
        ${items.map(([name, value]) => `<div class="measure"><div class="row between"><code>${esc(name)}</code><b data-value="${value}">${value}</b></div><progress value="${value}" max="${data.total}" aria-label="${esc(name)}"></progress></div>`).join("")}
      </section>`;
    });
    ledger.innerHTML = `<section class="box">
      <div class="row between"><h2>事件汇总</h2>${badge("验签通过", "ok")}</div>
      <div class="metrics">${[
        ["total", "总计量"],
        ["unique", "有效事件"],
        ["duplicates", "重复事件"],
      ]
        .map(
          ([k, name]) =>
            `<div><small>${name}</small><strong data-stat="${k}">${Number(stats[k])}</strong></div>`,
        )
        .join("")}</div>
      <p>共读取 ${data.events} 条记录，相同事件只计一次。四个维度已分别复算，分组总数一致。</p>
    </section><div class="split">${groups.join("")}</div>`;
  }
  for (const button of buttons)
    button.onclick = async () => {
      const ticket = ++seq;
      for (const other of buttons) {
        other.disabled = true;
        other.setAttribute("aria-pressed", String(other === button));
      }
      const selected = button.dataset.case;
      ledger.innerHTML = '<div class="box empty">正在核验账本…</div>';
      try {
        const data = (await runtime.sample(selected))[selected];
        if (ticket !== seq) return;
        if (data.ok === true) report(data);
        else if (data.ok === false) rejected(data);
        else throw Error("未收到有效的校验结果。");
      } catch (error) {
        if (ticket === seq) ledger.innerHTML = `<div class="box error">${esc(error.message)}</div>`;
      } finally {
        buttons.forEach((b) => (b.disabled = false));
      }
    };
  runtime.onRefresh = () => {
    if (!runtime.data?.active?.matches) {
      seq++;
      ledger.innerHTML = '<div class="box error">服务不可用或版本已变更，请恢复后重新校验。</div>';
    }
  };
}
