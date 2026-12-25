// Exercise the shipped monitor functions in isolation. The optional browser run uses a disposable server.
"use strict";
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const pageCode = ["monitor-signals.js", "monitor.js"]
  .map(file => fs.readFileSync(path.join(__dirname, "..", "ui", file), "utf8"))
  .join("\n");
const ctx = vm.createContext({});
vm.runInContext(pageCode, ctx);
const run = {
  order: { agents: { implementer: "a", reviewer: "b" } },
  stage: "executing",
  mode: "live",
  version: 4,
};
const activity = { verified: true, records: [] };
const shown = (role = "implementer", at = 60000, replay = false) =>
  ctx.roleSignal(run, activity, role, at, replay)[0];
assert.equal(shown(), "未收到回报");
activity.records.push({ role: "implementer", state: "processing", revision: 4, at: 59000 });
assert.equal(shown(), "处理中");
assert.equal(shown("reviewer"), "未收到回报");
assert.equal(shown("implementer", 110000), "等待新回报");
assert.equal(shown("implementer", 110000, true), "处理中");
run.version = 5;
assert.equal(shown(), "等待新派工");
activity.records[0].state = "received";
assert.equal(shown(), "等待新派工");
activity.records[0].state = "processing";
run.version = 3;
assert.equal(shown(), "未收到回报");
run.version = 4;
run.stage = "manual";
assert.ok(shown().startsWith("上次"));
activity.verified = false;
assert.equal(shown(), "记录未核实");
run.mode = "rehearsal";
assert.equal(shown(), "演练身份");
for (const state of ["replay", "stale", "invalid", "unconfigured", "unknown"]) {
  const view = ctx.probeInfo({ state, worker: { pane: 12, session: 2 }, linux: { elapsed: 2 } });
  assert.equal(view.worker, "未确认");
  assert.equal(view.runner, "未确认");
  assert.ok(!view.workerInfo && !view.runnerInfo);
}
const partial = ctx.probeInfo({ state: "recent", worker: { pane: 12, session: 2 }, linux: null });
assert.equal(partial.worker, "已连通");
assert.match(partial.workerInfo, /tmux \$2 · %12/);
assert.equal(partial.runner, "探测未通过");
const all = ctx.probeInfo({ state: "recent", worker: null, linux: { elapsed: 12, tmux: null } });
assert.equal(all.runner, "镜像已核对");
assert.equal(all.runnerInfo, "未观测到 tmux");
assert.equal(ctx.readableMs(null), "尚无记录");
assert.equal(ctx.readableMs(61000), "1 分 1 秒");
ctx.revision = null;
ctx.esc = text => String(text).replaceAll("<", "&lt;");
ctx.tag = value => value;
const fleet = {
  verified: true, project: "DEMO-01", seq: 7, online: 1, held: "<missing approval>",
  totals: {available: 13, earned: 3, reserved: 2, charged: 4, released: 6, pending_receipts: 1, model_tokens: 123}
};
assert.match(ctx.fleetPanel(fleet), /模型 token.*123/);
assert.match(ctx.fleetPanel(fleet), /预留 2/);
assert.match(ctx.fleetPanel(fleet), /&lt;missing approval/);
assert.doesNotMatch(ctx.fleetPanel({...fleet,verified:false}), /123/);
assert.equal(ctx.fleetPanel(null), "");
ctx.revision = 4;
assert.equal(ctx.fleetPanel(fleet), "");
console.log("Monitor roles, stale readings, hidden sessions, partial connectivity and project compute OK");

async function browserCheck(base) {
  const url = new URL(base);
  assert.equal(url.protocol, "http:");
  assert.equal(url.hostname, "127.0.0.1");
  assert.ok(url.port && !url.username && !url.password);
  const chrome =
    process.env.CHROME_BIN ||
    (process.platform === "darwin"
      ? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
      : "/usr/bin/google-chrome");
  const { chromium } = require("playwright-core");
  const browser = await chromium.launch({ executablePath: chrome, headless: true });
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 930 }, locale: "zh-CN" });
    const errors = [];
    page.setDefaultTimeout(10000);
    page.on("pageerror", (e) => errors.push(e.message));
    let offline = false,
      watched = 0;
    await page.route("**/*", async (route) => {
      const req = route.request(),
        path = new URL(req.url());
      if (path.origin !== url.origin || req.method() !== "GET") {
        errors.push("unexpected network request");
        return route.abort();
      }
      if (path.pathname === "/api/state" && path.searchParams.get("monitor") === "1") {
        watched += 1;
        if (offline) return route.abort();
      }
      return route.continue();
    });
    const seen = (s) => page.getByText(s, { exact: false }).first().waitFor({ state: "visible" });
    await page.goto(url.origin + "/?view=monitor");
    await seen("派工与回复");
    await seen("条已验签");
    await seen("演练身份");
    const save = async (name) => {
      if (process.env.MONITOR_PROOF)
        await page.screenshot({
          path: path.join(process.env.MONITOR_PROOF, name + ".png"),
          fullPage: true,
        });
    };
    await save("monitor");
    await page.locator(".monitor [data-revision]").last().click();
    await seen("历史回放");
    assert.equal(await page.locator(".probe-strip").count(), 0);
    assert.equal(await page.locator(".projects").count(), 0);
    await save("during");
    await page.getByRole("button", { name: "回到最新" }).click();
    await seen("选择事件回放");
    offline = true;
    await seen("监控连接中断");
    assert.equal(await page.locator(".monitor").count(), 0);
    offline = false;
    await seen("派工与回复");
    await seen("条已验签");
    for (const width of [1366, 1024, 768, 390, 320]) {
      await page.setViewportSize({ width, height: 820 });
      const size = await page.evaluate(() => [document.documentElement.scrollWidth, innerWidth]);
      assert.ok(size[0] <= size[1], "horizontal overflow " + size);
      if (width === 390) await save("narrow");
    }
    assert.deepEqual(errors, []);
    assert.ok(watched >= 5);
    console.log(
      "Disposable workshop monitor replay, connection loss, recovery and five viewport widths OK",
      browser.version(),
    );
  } finally {
    await browser.close();
  }
}
if (process.argv[2])
  browserCheck(process.argv[2]).catch((e) => {
    console.error(e);
    process.exitCode = 1;
  });
