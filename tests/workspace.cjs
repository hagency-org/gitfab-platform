// Offline state checks. Passing a private portal URL additionally exercises
// the five project links in Chrome. --lab injects synthetic responses in an
// isolated browser context only, never sending them to the portal.
"use strict";
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const read = (file) => fs.readFileSync(path.join(__dirname, "..", "ui", file), "utf8");
const shared = read("delivery/shared.js");
const monitor = read("delivery/monitor.js");
const context = vm.createContext({ crypto: { randomUUID: () => "tab" } });
const start = monitor.lastIndexOf("startMonitor();");
assert(start > 0);
vm.runInContext(
  [
    shared.slice(0, shared.indexOf("function theme(")),
    read("monitor-signals.js"),
    monitor.slice(0, start),
  ].join("\n"),
  context,
);
const { taskState, projectStatus } = context;

const id = "DEMO-01";
const compute = {verified: true, project: id, online: 1, totals: {opening: 50, earned: 3, available: 39,
  reserved: 10, charged: 4, released: 6, authorized: 20, pending_receipts: 1, model_tokens: 67, difference: 0}};
assert.equal(context.validCompute(compute, id, null), true);
assert.equal(context.validCompute(compute, "DEMO-04", null), false);
assert.equal(context.validCompute(compute, id, {revision: 5}), false);
const previous = {...compute, historical: true, revision: 5};
assert.equal(context.validCompute(previous, id, {revision: 5}), false);
delete previous.online;
assert.equal(context.validCompute(previous, id, {revision: 5}), true);
assert.equal(context.validCompute({...previous, totals: {...previous.totals, available: 100}}, id, {revision:5}), false);
const item = { id, base: { sha: "base", image: "base-image", tag: "v1" } };
const status = { items: [{ ...item.base, id, state: "matched" }] };
assert.equal(projectStatus(status, item, 1).state, "matched");
for (const age of [-1, 60001, NaN, Infinity])
  assert.equal(projectStatus(status, item, age).state, "expired");
assert.equal(projectStatus(null, item, 1).state, "unreachable");
for (const field of ["sha", "tag", "image"]) {
  const changed = { ...item.base, [field]: "other" };
  assert.equal(
    projectStatus(status, { ...item, newTask: { active: changed } }, 0).state,
    "mismatch",
  );
}

function sample(project, replay) {
  const rows = [
    ["task_created", "intake", 1],
    ["spec_approved", "plan", 1],
    ["execute", "execute", 0],
    ["execution_result", "execute", 5],
    ["reviewer_verdict", "review", 2],
    ["deployed", "deploy", 1],
  ];
  const version = replay?.revision || rows.length;
  const events = rows.slice(0, version).map(([action, phase, delta], i) => ({
    action,
    phase,
    delta,
    status: "succeeded",
    at: new Date(1000 + 1000 * i).toISOString(),
    digest: "sha256:" + String(i + 1).repeat(64),
    revision: i + 1,
  }));
  const done = version === rows.length;
  return {
    ok: true,
    project,
    state: replay ? "replay" : "current",
    now: 100000,
    nodes: replay
      ? { state: "replay" }
      : { state: "recent", at: 71000, worker: { session: 124, pane: 20 }, linux: null },
    task: {
      run: "task-local",
      version,
      stage: done ? "complete" : "awaiting_spec",
      status: done ? "已交付" : "等待确认",
      ledger: "sha256:" + "9".repeat(64),
      specRevision: 1,
      confirmed: version >= 2,
      records: done
        ? [
            {
              revision: 3,
              state: "received",
              role: "implementer",
              digest: "sha256:" + "a".repeat(64),
              device: "ready",
              at: 90000,
            },
          ]
        : [],
      events,
      tokens: events.reduce((s, e) => s + e.delta, 0),
      modules:
        version >= 2
          ? ["behavior", "limits", "checks", "review", "delivery"].map((key) => ({
              key,
              state: "done",
              status: "已通过",
            }))
          : null,
      receipt: done
        ? {
            id: "sample-receipt",
            sha: "f".repeat(40),
            healthy: true,
            sbom: "sha256:" + "b".repeat(64),
            tag: "v88.8.8",
          }
        : null,
    },
  };
}
const live = sample(id);
const target = { run: "task-local", revision: 1 };
const past = sample(id, target);
const show = (data, age = 0, request = null) => taskState(data, id, request, age);
for (const state of ["unconfigured", "empty"]) {
  const model = show({ ...live, state });
  assert.equal(model.state, state);
  assert(!model.task);
}
assert.equal(show(live).probes.state, "recent");
assert.equal(show(live, 16001).probes.state, "stale");
assert.equal(show(live, 45001).state, "expired");
assert.equal(show(live, 45001).task, undefined);
assert.equal(show(live, 45001).probes, undefined);
assert.equal(show(null).state, "unavailable");
assert.equal(show(live).task.tokens, 10);
assert.equal(show({ ...past, nodes: live.nodes }, 777777, target).probes.state, "replay");
assert.equal(show(past, 0, target).task.tokens, 1);
assert.equal(show(past, 0, target).task.receipt, null);
assert.equal(show(live, 0, target).state, "unavailable");
assert.equal(show(past).state, "unavailable");
for (const k of ["revision", "run"]) {
  assert.equal(show(past, 0, { ...target, [k]: 99 }).state, "unavailable");
}
for (const value of [
  { ...live, project: "DEMO-03" },
  { ...live, ok: false },
  ...[
    { tokens: 88 },
    { events: live.task.events.slice(1) },
    { records: [{ revision: 10 }] },
    { ledger: null },
    { run: "" },
  ].map((change) => ({ ...live, task: { ...live.task, ...change } })),
]) {
  assert.equal(show(value).state, "unavailable");
  assert(!show(value).task);
}
console.log("OK: project bindings, invalid records, signed counts, expiry, replay isolation");

async function browserCheck(url, lab) {
  const { chromium } = require("playwright-core");
  assert.equal(url.protocol, "http:");
  assert.equal(url.hostname, "127.0.0.1");
  assert(!url.username && !url.password);
  if (lab) assert.equal(url.port, "17913");
  const browser = await chromium.launch({
    executablePath:
      process.env.CHROME_BIN ||
      (process.platform === "darwin"
        ? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
        : "/usr/bin/google-chrome"),
    headless: true,
    args: ["--no-proxy-server"],
  });
  const errors = [];
  const dir = process.env.GITFAB_WORKSPACE_PROOF;
  const sizes = [
    [1440, 900],
    [1920, 1080],
    [1366, 768],
    [1024, 768],
    [768, 1024],
    [430, 932],
    [390, 844],
    [320, 700],
  ];
  async function checkWidth(p, label) {
    for (const [width, height] of sizes) {
      await p.setViewportSize({ width, height });
      const overflow = await p.evaluate(() => document.documentElement.scrollWidth - innerWidth);
      assert(overflow <= 1, label + " overflows at " + width + " by " + overflow);
      assert(await p.locator("#theme").isVisible(), label + " lost theme switch at " + width);
      if (width === 320 && ["projects", "monitor"].includes(label)) {
        const height = await p.locator(".bar").evaluate((node) => node.offsetHeight);
        assert(height <= 70, label + " toolbar wraps onto an extra row");
        const before = await p.locator("html").getAttribute("data-theme");
        await p.locator("#theme").click();
        assert.notEqual(await p.locator("html").getAttribute("data-theme"), before);
        await p.locator("#theme").click();
      }
      if (label === "isolated-sample" && width >= 1366) {
        const bottoms = await p.evaluate(() =>
          [".module-rail", ".telemetry", ".event-row", ".reading", ".receipt"].map((selector) => [
            selector,
            document.querySelector(selector).getBoundingClientRect().bottom,
          ]),
        );
        for (const [key, y] of bottoms)
          assert(y <= height, key + " ends " + y + " at " + width + "×" + height);
      }
      if (dir && [1440, 1366, 390].includes(width)) {
        fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
        await p.screenshot({ path: path.join(dir, label + "-" + width + ".png"), fullPage: true });
      }
    }
    await p.setViewportSize({ width: 1440, height: 900 });
  }
  try {
    const p = await browser.newPage({
      locale: "zh-CN",
      colorScheme: "light",
      viewport: { width: 1440, height: 900 },
    });
    p.setDefaultTimeout(17000);
    p.on("pageerror", (e) => errors.push(e.message));
    p.on("request", (r) => {
      if (!r.url().startsWith(url.origin + "/")) errors.push("unexpected external request");
      if (r.method() === "POST" && !lab) {
        const data = r.postDataJSON();
        if (
          !["board", "status", "open"].includes(data.op) &&
          !(new URL(r.url()).pathname === "/api/monitor" && Object.keys(data).length === 1)
        )
          errors.push("unexpected operation");
      }
    });
    await p.goto(url.origin + "/insights");
    await p.getByRole("link", { name: "软件工坊", exact: true }).click();
    await p.locator("#rows .project .quick").first().waitFor();
    const ids = await p
      .locator(".project")
      .evaluateAll((rows) => rows.map((x) => x.dataset.project));
    assert.equal(ids.length, 5);
    await checkWidth(p, "projects");
    for (const project of ids) {
      for (const [name, view] of [
        ["需求", "spec"],
        ["证据", "proof"],
        ["应用", "app"],
      ]) {
        await p.getByRole("link", { name: project + " " + name, exact: true }).click();
        assert.equal(new URL(p.url()).hash, "#" + project + (view === "app" ? "" : "/" + view));
        assert.equal(
          await p.locator("button[data-pane][aria-pressed=true]").getAttribute("data-pane"),
          view,
        );
        assert((await p.locator("#detail").textContent()).length > 25);
      }
      assert.equal(await p.locator("#monitorLink").getAttribute("href"), "/monitor#" + project);
    }
    await p.locator("#monitorLink").click();
    await p.locator("#work[data-state]:not([data-state=loading])").waitFor();
    const state = await p.locator("#work").getAttribute("data-state");
    assert(["empty", "unconfigured", "current"].includes(state));
    await p.waitForFunction(() => document.querySelector("#refresh").disabled === false);
    assert.equal(new URL(p.url()).hash, "#DEMO-05");
    if (state === "unconfigured")
      assert.equal(await p.locator(".event-row,.module-rail,.reading").count(), 0);
    // Count signals while the monitor is mounted. The delivery page uses a
    // different selector after the return trip.
    const liveSignals = await p.locator("#projects .signal.good").count();
    if (!lab) assert.equal(liveSignals, ids.length);
    await checkWidth(p, "monitor");
    for (const project of ids) {
      await p.locator('#projects a[href="#' + project + '"]').click();
      await p.waitForFunction(
        (id) =>
          document.querySelector("#selected").textContent.startsWith(id) &&
          document.querySelector("#work").dataset.state !== "loading",
        project,
      );
      await p.waitForFunction(() => !document.querySelector("#refresh").disabled);
      assert.equal(await p.locator("#projects [aria-current]").getAttribute("href"), "#" + project);
      assert.equal(await p.locator("#deliveryLink").getAttribute("href"), "/#" + project);
      if (!lab) {
        assert.equal(await p.locator("#projects [aria-current] .signal.good").count(), 1);
        assert.match(await p.locator("#versions").innerText(), /应用探测 · 版本一致/);
      }
    }
    await p.locator("#deliveryLink").click();
    await p.waitForSelector('.project.active[data-project="DEMO-05"]');
    if (lab) {
      let error = false;
      await p.route("**/api/monitor", (route) => {
        const data = route.request().postDataJSON();
        return route.fulfill({
          json: error ? { ok: false, error: "invalid" } : sample(data.project, data.replay),
        });
      });
      await p.goto(url.origin + "/monitor#" + id);
      const wait = (state) => p.locator('#work[data-state="' + state + '"]').waitFor();
      await wait("current");
      assert.match(await p.locator("#report").innerText(), /sample-receipt/);
      assert.match(await p.locator("#report").innerText(), /tmux \$124/);
      await checkWidth(p, "isolated-sample");
      await p.locator('.event-row[data-revision="1"]').click();
      await wait("replay");
      assert.equal(await p.locator(".event-row").count(), 1);
      assert.equal(await p.locator(".reading").textContent(), "1");
      assert(await p.locator("#summary").isHidden());
      assert.doesNotMatch(
        await p.locator("body").innerText(),
        /sample-receipt|tmux|v88.8.8|版本一致|执行节点/,
      );
      await checkWidth(p, "isolated-replay");
      await p.getByRole("button", { name: "返回实时" }).click();
      await wait("current");
      assert.equal(await p.locator(".reading").textContent(), "10");
      error = true;
      await p.waitForFunction(() => document.querySelector("#refresh").disabled === false);
      await p.locator("#refresh").click();
      await wait("unavailable");
      assert.equal(await p.locator(".event-row,.module-rail,.reading").count(), 0);
      assert.doesNotMatch(await p.locator("#work").innerText(), /sample-receipt|tmux|v88.8.8/);
    }
    assert.deepEqual(errors, []);
    console.log(
      JSON.stringify({
        state,
        lab,
        projects: ids.length,
        sections: 15,
        widths: sizes.length,
        liveSignals,
      }),
    );
  } finally {
    await browser.close();
  }
}
if (process.argv[2])
  browserCheck(new URL(process.argv[2]), process.argv.includes("--lab")).catch((e) => {
    console.error(e);
    process.exitCode = 1;
  });
