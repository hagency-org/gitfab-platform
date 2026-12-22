export async function mount(root, runtime) {
  const { escape: esc, badge } = runtime;
  let session,
    expires,
    expiryTimer,
    generation = 0,
    rows = [],
    sending = false,
    composing = false,
    region,
    current;
  root.innerHTML = `<section class="box">
    <div class="row between wrap"><div><h2>我的临时清单</h2>
    <p id="session-state">首次添加时启动独立副本，最长保留 15 分钟。</p></div>
    <button id="reset-list">新建空清单</button></div>
    <form id="task-form" class="task-entry"><div class="grow"><label for="task-title">任务标题</label>
    <input id="task-title" autocomplete="off" placeholder="例如，核对发布版本" aria-describedby="task-meter"></div>
    <button class="primary" id="add-task" type="submit">＋ 添加任务</button></form>
    <div class="row between"><span class="error" role="alert" id="task-error"></span><small id="task-meter">0 / 200</small></div>
  </section>
  <section class="box">
    <div class="row between"><h2>任务列表</h2><div class="row"><span id="done-count"></span><button class="subtle" id="reload-list">重新读取</button></div></div>
    <div id="task-list"></div>
    <div id="response" role="status"></div>
    <div id="detail" hidden></div>
  </section>
  <p class="callout">这里的任务只存在于独立的演示副本中。离开本页会关闭副本，原运行清单不变。</p>`;
  const q = (id) => root.querySelector("#" + id);
  const title = q("task-title");
  const meter = () => {
    q("task-meter").textContent = `${Array.from(title.value.trim()).length} / 200`;
  };
  title.oninput = () => {
    meter();
    q("task-error").textContent = "";
  };
  title.oncompositionstart = () => {
    composing = true;
  };
  title.oncompositionend = () => {
    composing = false;
    meter();
  };
  // A candidate-confirming Enter belongs to the IME. Do not submit or interrupt composition.
  title.onkeydown = (e) => {
    if (e.key === "Enter" && (e.isComposing || composing || e.keyCode === 229)) {
      region = true;
      setTimeout(() => {
        region = false;
      }, 0);
    }
  };
  function render() {
    q("session-state").textContent = session
      ? `独立副本已启动，${runtime.clock(expires)} 自动关闭。`
      : "首次添加时启动独立副本，最长保留 15 分钟。";
    q("done-count").innerHTML = badge(
      `${rows.filter((t) => t.completed).length} / ${rows.length} 已完成`,
    );
    q("reload-list").disabled = !session || sending;
    q("task-list").innerHTML = rows.length
      ? rows
          .map(
            (t) => `<div class="task-row" data-task="${t.id}">
      <div class="grow"><button class="task-link" data-op="get">${esc(t.title)}</button>
      <small>#${t.id} · ${esc(runtime.clock(t.created_at))}</small></div>
      <div class="row">${t.completed ? badge("已完成", "ok") : ""}
      <button data-op="complete">${t.completed ? "再次完成" : "完成"}</button>
      <button class="danger" data-op="delete">删除</button></div></div>`,
          )
          .join("")
      : '<div class="empty">暂无任务，添加第一条试试。</div>';
    q("detail").hidden = true;
    if (current) {
      const t = rows.find((t) => t.id === current);
      if (t) {
        q("detail").innerHTML =
          `<b>任务 #${t.id}</b> ${badge(t.completed ? "已完成" : "待处理", t.completed ? "ok" : "")}<p>${esc(t.title)}</p><small>创建于 ${esc(t.created_at)}</small>`;
        q("detail").hidden = false;
      }
    }
  }
  function busy(value) {
    sending = value;
    for (const el of root.querySelectorAll("button")) el.disabled = value;
    q("reload-list").disabled = !session || sending;
    title.readOnly = value;
  }
  async function open(ticket) {
    const got = await runtime.task({ op: "start" });
    if (ticket !== generation) {
      await runtime.task({ op: "close", session: got.session });
      return;
    }
    session = got.session;
    expires = Date.now() + got.lifetime_secs * 1000;
    clearTimeout(expiryTimer);
    expiryTimer = setTimeout(() => {
      end();
      q("task-error").textContent = "临时副本已到期。请新建清单或添加任务。";
    }, got.lifetime_secs * 1000);
    rows = got.items;
    current = null;
    render();
  }
  async function perform(op, id) {
    if (sending) return;
    q("task-error").textContent = "";
    const text = title.value.trim();
    if (op === "add" && (!text || Array.from(text).length > 200)) {
      q("task-error").textContent = text ? "标题不能超过 200 个字符。" : "请输入任务标题。";
      title.focus();
      return;
    }
    if (op === "start" && rows.length && !confirm("关闭本页的临时副本并新建空清单？")) return;
    busy(true);
    const ticket = generation;
    const msg = q("response");
    msg.textContent = session ? "正在访问临时清单…" : "正在启动临时清单…";
    try {
      if (op === "start" && session) {
        await runtime.task({ op: "close", session });
        if (ticket !== generation) return;
        clearTimeout(expiryTimer);
        session = null;
        rows = [];
        current = null;
        render();
      }
      if (!session) {
        await open(ticket);
        if (ticket !== generation) return;
        if (op === "start") {
          msg.textContent = "已准备空清单。";
          return;
        }
      }
      const data = await runtime.task({ op, session, id }, op === "add" ? text : undefined);
      if (ticket !== generation) return;
      rows = data.items;
      current = op === "get" ? id : null;
      if (op === "add") {
        title.value = "";
        meter();
      }
      msg.textContent = {
        get: "已读取任务详情。",
        list: "清单已更新。",
        add: "添加成功 · HTTP 201",
        complete: "已完成 · HTTP 200",
        delete: `已删除 · HTTP ${data.code}，再次读取返回 ${data.after_delete}`,
      }[op];
      render();
    } catch (err) {
      if (ticket !== generation) return;
      msg.textContent = "";
      if (session && Date.now() >= expires) {
        session = null;
        rows = [];
        render();
      }
      q("task-error").textContent = err.message + (session ? " 如副本已关闭，请新建空清单。" : "");
    } finally {
      busy(false);
      if (op === "add") title.focus();
    }
  }
  q("task-form").onsubmit = (e) => {
    e.preventDefault();
    if (!composing && !region) perform("add");
  };
  q("reset-list").onclick = () => perform("start");
  q("reload-list").onclick = () => perform("list");
  q("task-list").onclick = (e) => {
    const action = e.target.closest("[data-op]");
    if (action) perform(action.dataset.op, Number(action.closest("[data-task]").dataset.task));
  };
  const end = () => {
    generation++;
    clearTimeout(expiryTimer);
    if (session) runtime.task({ op: "close", session }).catch(() => {});
    session = null;
    current = null;
    rows = [];
    render();
    q("response").textContent = "";
  };
  window.addEventListener("pagehide", end);
  window.addEventListener("end-demo-session", end);
  runtime.onRefresh = () => {
    if (session && runtime.data?.active?.matches) perform("list");
  };
  render();
}
