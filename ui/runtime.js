"use strict";
// Keep service observations separate from the signed, historical delivery details.
function runtimeButton(run) {
  return !revision && ["complete", "rolled_back"].includes(run.stage)
    ? btn("runtime", "测试项目", "", "screen") + btn("open-app", "打开应用", "primary", "arrow")
    : "";
}

function sampleForm(id) {
  switch (id) {
    case "DEMO-01":
      return "<p>调用当前服务的健康与版本接口，并检查未知路径和不支持的方法。</p>";
    case "DEMO-02":
      return `<p>从回执镜像启动临时副本，依次新建、读取、完成两次和删除。现有清单不受影响。</p>
      <label>任务标题<input id="sample-text" type="text" required maxlength="200" value="核对版本与部署回执"></label>`;
    case "DEMO-03":
      return `<p>直接请求当前服务的 POST /check。可修改下方 Markdown，限 8 KiB。</p>
      <label>待检查文档<textarea id="sample-text" rows="5" spellcheck="false">前言 [链接]()

## 说明
## 说明
~~~</textarea></label>`;
    case "DEMO-04":
      return "<p>使用回执镜像中的 relnotes 读取固定的 10 条变更，按示例日期生成发布说明，逐字节比对正文和摘要。</p>";
    case "DEMO-05":
      return "<p>使用回执镜像中的 ledger 校验正常、重复、冲突、改动签名和非整数样例。下方计量来自样例文件，与任务消耗分开。</p>";
  }
}

function sampleSummary(id, result) {
  const line = (k, v) => kv(k, esc(v));
  switch (id) {
    case "DEMO-01":
      return (
        line("GET /health", "200 · " + result.health.status) +
        line("GET /version", "200 · " + result.version.version) +
        line("未知路径", "404 · " + result.missing.error) +
        line("POST /version", "405 · " + result.wrong_method.error)
      );
    case "DEMO-02":
      return (
        line("创建并读取", "201 → 200 · " + result.created.title) +
        line("重复完成", "两次结果一致 · completed = " + result.repeated.completed) +
        line("删除后查询", result.deleted + " → " + result.after_delete)
      );
    case "DEMO-03": {
      const { summary, findings } = result.response;
      return (
        line("检查结果", summary.error + " 个错误，" + summary.warning + " 个警告") +
        findings.map((x) => line("第 " + x.line + " 行", x.rule_id + " · " + x.message)).join("")
      );
    }
    case "DEMO-04":
      return (
        line("去重", result.raw + " 条输入 → " + result.unique + " 条变更") +
        line("摘要一致", result.digest) +
        "<pre>" +
        esc(result.body) +
        "</pre>"
      );
    case "DEMO-05":
      return (
        line("正常账本", result.valid.events + " 条记录，共 " + result.valid.total + " 单位") +
        line(
          "去重后",
          "忽略 " +
            result.duplicate.duplicates +
            " 条重复记录，仍为 " +
            result.duplicate.total +
            " 单位",
        ) +
        line(
          "冲突已拒绝",
          "事件 " +
            result.conflict.conflicts[0].event_id +
            "，第 " +
            result.conflict.conflicts[0].lines.join("、") +
            " 行",
        ) +
        line("签名已拒绝", result.tampered.errors[0].code) +
        line("非整数已拒绝", result.float.errors[0].code)
      );
  }
}

function showRuntime(run, draft) {
  const modal = $("modal");
  const id = run.project.id;
  modal.innerHTML = `<section class="runtime">
    <div class="between"><h2>测试项目</h2><button type="button" id="dismiss" aria-label="关闭">×</button></div>
    <div class="row"><code class="small">${esc(id)}</code><b>${esc(run.project.title)}</b></div>
    <div id="probe" role="status"></div>
    <div id="sample"></div>
    <div class="right"><button class="btn" id="probe-again">重新检查</button><button class="btn" id="cancel">关闭</button></div>
  </section>`;
  const probe = $("probe"),
    area = $("sample"),
    retry = $("probe-again");
  const active = () => modal.open && probe.isConnected;
  $("dismiss").onclick = $("cancel").onclick = () => modal.close();
  async function check() {
    draft = area.querySelector("#sample-text")?.value ?? draft;
    retry.disabled = true;
    probe.textContent = "正在读取执行机上的健康状态与版本…";
    area.replaceChildren();
    try {
      const data = await api("/api/runtime?run=" + encodeURIComponent(run.id));
      if (!active()) return;
      if (data.run !== run.id || data.revision !== run.version) {
        probe.textContent = "任务已更新，请关闭后重新打开。";
        return;
      }
      const live = data.active;
      const base = "http://127.0.0.1:" + data.port;
      const describe = (item) => esc(item.tag) + " · <code>" + esc(item.sha) + "</code>";
      const status = !live
        ? tag("服务未就绪", "red")
        : live.matches
          ? tag("运行中 · 版本一致", "green")
          : tag("运行中 · 版本不同", "orange");
      probe.innerHTML = `<div class="between">${status}<small>执行机检查于 ${time(data.checked)}</small></div>
        ${kv("任务回执", describe(data.expected))}
        ${kv("当前版本", live ? describe(live) : "无法取得有效健康状态或版本")}
        ${kv(
          "直接访问",
          freshLink(base + "/health", "/health") +
            "　" +
            freshLink(base + "/version", "/version") +
            (id === "DEMO-02" ? "　" + freshLink(base + "/tasks", "/tasks") : ""),
        )}
        <small>直接链接使用本机端口 ${data.port}。远程访问需要同端口转发。</small>`;
      if (!live?.matches) {
        area.innerHTML = live
          ? "<p>服务已切换版本。请从项目列表选择与当前版本一致的交付或回退记录。</p>"
          : model.native_demo ? "<p>检查 mini 的原生服务和端口后重试。历史回执仅记录当时的部署结果。</p>"
          : "<p>检查执行机的容器和端口后重试。历史回执仅记录当时的部署结果。</p>";
        return;
      }
      if (run.mode !== "rehearsal") {
        area.innerHTML = "<p>真实接入仅提供只读检查，项目样例请在隔离演练中运行。</p>";
        return;
      }
      area.innerHTML = `<form>${sampleForm(id)}<div class="right"><button class="btn primary" type="submit">${key() ? "运行样例" : "登录后试用"}</button></div></form>
        <div id="sample-result" role="status"></div>`;
      const form = area.querySelector("form"),
        result = $("sample-result");
      const field = $("sample-text"),
        button = form.querySelector("button");
      if (field && draft !== undefined) field.value = draft;
      form.onsubmit = async (e) => {
        e.preventDefault();
        if (!key()) {
          modal.close();
          login(() => showRuntime(run, field?.value));
          return;
        }
        if (button.disabled) return;
        const text = field?.value;
        if (id === "DEMO-03" && new TextEncoder().encode(text).length > 8192) {
          result.textContent = "请将内容缩短到 8 KiB 以内。";
          return;
        }
        if (id === "DEMO-02" && !text.trim()) {
          result.textContent = "请输入任务标题。";
          return;
        }
        retry.disabled = button.disabled = true;
        if (field) field.disabled = true;
        result.textContent = "样例执行中…";
        try {
          const got = await api("/api/samples", { run: run.id, revision: run.version, text });
          if (!active() || !result.isConnected) return;
          if (got.run !== run.id || got.revision !== run.version) throw Error("stale");
          result.innerHTML =
            '<div class="between"><b>运行结果</b><small>' +
            time(got.checked) +
            "</small></div>" +
            sampleSummary(id, got.result) +
            "<details><summary>查看原始返回</summary><pre>" +
            esc(JSON.stringify(got.result, null, 2)) +
            "</pre></details>";
          result.scrollIntoView({ block: "nearest" });
        } catch {
          if (!active()) return;
          roleLabel();
          if (!key()) button.textContent = "登录后试用";
          result.textContent = key()
            ? "样例未通过，请重新检查版本、演练环境或稍后重试。"
            : "登录已过期。";
        } finally {
          retry.disabled = button.disabled = false;
          if (field) field.disabled = false;
        }
      };
    } catch {
      if (active()) probe.textContent = "未能读取部署信息，请重新检查。";
    } finally {
      retry.disabled = false;
    }
  }
  retry.onclick = check;
  modal.showModal();
  check();
}
