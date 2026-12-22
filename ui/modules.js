"use strict";

// These cards are a verified view of one order, never buttons to dispatch work.
function moduleDetails(run, view, compact = false) {
  const plan = run.module_plan;
  if (!plan) return "";
  const invalid =
    '<p class="alert">模块记录未通过核对。请检查原任务和签名。</p>';
  const items = plan.items;
  const cards = view?.cards;
  if (
    !view?.verified ||
    !run.spec.approved_by ||
    plan.task_id !== run.id ||
    plan.spec_digest !== run.spec.digest ||
    plan.revision !== run.spec.revision ||
    plan.schema !== "gitfab.module-plan.v1" ||
    items?.length !== 5 ||
    cards?.length !== 5 ||
    items.some(
      (m, i) => m.key !== cards[i].key || run.round !== cards[i].round,
    ) ||
    (!view.history && view.ids && view.ids.length !== items.length)
  )
    return invalid;

  const no = (i) => String(i + 1).padStart(2, "0");
  const index = new Map(items.map((m, i) => [m.key, no(i)]));
  const tones = new Map([
    ["done", "green"],
    ["in_progress", "blue"],
    ["in_review", "blue"],
    ["blocked", "orange"],
    ["todo", ""],
  ]);
  const approved = cards.filter((m) => m.state === "done").length;
  const progress = "完成 " + approved + " / " + items.length;
  const hold = view.held && !view.history
    ? '<p class="alert">启动前核对未通过，已暂停本任务。请核对原频道权限、角色、审批和五张子任务卡。恢复一致后工坊会重试。</p>'
    : "";
  if (compact)
    return `${hold}<div class="module-line" aria-label="模块进度">${items
      .map((m, i) =>
        tag(
          no(i) +
            " " +
            (i === 0 ? "行为" : i === 1 ? "边界" : m.title) +
            " · " +
            cards[i].status,
          tones.get(cards[i].state),
        ),
      )
      .join("")}</div>`;

  const rows = items
    .map((m, i) => {
      const step = cards[i];
      const depends = m.requires.length
        ? "依赖 " + m.requires.map((key) => index.get(key)).join("、")
        : "已确认 Spec";
      const id = view.history
        ? ""
        : kv(
            "项目子卡",
            view.ids ? `<code>${esc(view.ids[i])}</code>` : "等待独立读回",
          );
      return `<details class="module-row">
      <summary><span>${no(i)}</span><b>${esc(m.title)}</b>${tag(step.status, tones.get(step.state))}
        <small>${esc(m.capability)} · ${esc(m.route)} · ${esc(depends)}</small>
      </summary>
      <p>${esc(m.scope)}</p>
      ${kv("验收要求", esc(m.test))}${id}
    </details>`;
    })
    .join("");
  return `${hold}<section class="module-group" aria-label="模块任务">
    <div class="between"><h3>模块任务</h3><small>Spec v${Number(plan.revision)} · 第 ${Number(run.round) + 1} 轮 · ${progress}</small></div>
    ${rows}
    <p class="module-note">前两项由同一位实现者提交，共用一份报告。测试通过后进行独立审查。
    ${view.history ? "回放只显示所选版本。" : "当前进度来自已签名的任务记录。"}</p>
  </section>`;
}
