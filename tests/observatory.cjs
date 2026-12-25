// Smoke-test the private editor and approved public catalogue in Chrome.
// Passing --lab opts into writes to an isolated local test database only.
"use strict";
const assert = require("node:assert/strict"),
  fs = require("node:fs"),
  path = require("node:path");
const { pathToFileURL } = require("node:url");
const { chromium } = require("playwright-core");
const url = new URL(process.argv[2] || "http://127.0.0.1:17912/insights");
const lab = process.argv.includes("--lab");
const published = url.pathname === "/published";
assert.equal(url.protocol, "http:");
assert.equal(url.hostname, "127.0.0.1");
assert(!url.username && !url.password && !url.hash);
assert(published || url.pathname === "/insights");
if (published) {
  assert(!lab, "a published page is read-only");
  assert(
    !url.search ||
      (url.searchParams.size === 1 && /^sha256:[0-9a-f]{64}$/.test(url.searchParams.get("v"))),
  );
}
if (lab) assert.equal(url.port, "17913");
const saved = process.env.GITFAB_METRICS_PROOF;
const exe =
  process.env.CHROME_BIN ||
  (process.platform === "darwin"
    ? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
    : "/usr/bin/google-chrome");
const sizes = [
  [1920, 1080],
  [1366, 768],
  [1440, 950],
  [1130, 740],
  [890, 900],
  [390, 830],
  [320, 760],
];
const stats = {},
  errors = [],
  outside = [];
const click = (page, key) => page.locator("#" + key).click();
const byText = (page, text) => page.getByRole("button", { name: text, exact: true }).click();
async function screen(p, file) {
  if (!saved) return;
  fs.mkdirSync(saved, { recursive: true, mode: 0o700 });
  await p.screenshot({ path: path.join(saved, file + ".png"), fullPage: true });
}
async function fits(p) {
  const bad = await p.evaluate(() =>
    [...document.querySelectorAll(".source-panel,.workspace,.stat,.mast,.report,body")]
      .filter((n) => n.scrollWidth > n.clientWidth + 2)
      .map((n) => [n.className || n.tagName, n.scrollWidth, n.clientWidth]),
  );
  assert.deepEqual(bad, [], JSON.stringify([p.viewportSize(), bad]));
}
async function frames(p) {
  return p.evaluate(
    () =>
      new Promise((resolve) => {
        const sample = [];
        const target = document.querySelector(".trend-plot");
        const step = (t) => {
          sample.push(t);
          const x = target.getBoundingClientRect();
          target.dispatchEvent(
            new PointerEvent("pointermove", {
              clientX: x.left + ((sample.length % 60) * x.width) / 60,
            }),
          );
          if (sample.length < 151) return requestAnimationFrame(step);
          const values = sample
            .slice(1)
            .map((n, i) => n - sample[i])
            .sort((a, b) => a - b);
          const durationMs = t - sample[0];
          const fps = (1000 * values.length) / durationMs;
          resolve({
            durationMs,
            fps,
            atLeast60: fps >= 60,
            slowestMs: values[values.length - 1],
            elapsedMs: sample.map((n) => n - sample[0]),
            medianMs: +values[74].toFixed(2),
            p95Ms: +values[142].toFixed(2),
            over34ms: values.filter((d) => d > 34).length,
            frames: 150,
          });
        };
        requestAnimationFrame(step);
      }),
  );
}
async function checkRead(p) {
  await p.locator("#report .source-panel").first().waitFor();
  stats.firstMs = await p.evaluate(() => Math.ceil(performance.now()));
  assert(stats.firstMs <= 3000);
  stats.sources = await p.locator(".source-panel").count();
  assert.equal(stats.sources, 4);
  for (const [key, n] of [
    ["github", 1],
    ["gitcode", 2],
    ["gitee", 1],
  ])
    assert.equal(await p.locator(".provider." + key).count(), n);
  stats.alerts = await p.locator(".stalled .alert").count();
  assert.equal(await p.locator(".missing,.stale").count(), 0);
  assert.equal(await p.locator(".source-panel.stalled[data-source=isulad-gitee]").count(), 1);
  await p.waitForTimeout(330);
  await screen(p, "studio");
  const first = p.locator(".source-panel").first();
  for (const k of ["stars", "forks", "issues", "prs", "contributors", "commits"]) {
    await first.locator("button[data-key=" + k + "]").click();
    const slider = first.getByRole("slider");
    await slider.press("Home");
    assert.equal(await slider.getAttribute("aria-valuenow"), "1");
    await slider.press("End");
    assert.equal(await slider.getAttribute("aria-valuenow"), "30");
  }
  await first.locator("button[data-key=contributors]").click();
  const activePlot = first.getByRole("slider");
  const bounds = await activePlot.boundingBox();
  await p.touchscreen.tap(bounds.x + 2, bounds.y + bounds.height / 2);
  assert.equal(await activePlot.getAttribute("aria-valuenow"), "1");
  await activePlot.press("End");
  assert.equal(await activePlot.getAttribute("aria-valuenow"), "30");
  stats.simulatedTouch = true;
  for (const [width, height] of sizes) {
    await p.setViewportSize({ width, height });
    await fits(p);
    if (width === 390) await screen(p, "studio-mobile");
  }
  await p.setViewportSize({ width: 1440, height: 950 });
  await click(p, "expand");
  await fits(p);
  await screen(p, "preview");
  stats.chart = await frames(p);
  await click(p, "expand");
}
async function draft(p, phrase) {
  if (phrase) await p.fill("#goal", phrase);
  const response = p.waitForResponse((r) => r.url().endsWith("/api/insights"));
  await click(p, "generate");
  const data = await (await response).json();
  assert(data.ok, data.error);
  await p.locator("#confirm:enabled").waitFor();
  return data;
}
async function publish(p) {
  await click(p, "confirm");
  await byText(p, "确认发布此版本");
  await p.getByRole("heading", { name: "大屏已发布" }).waitFor();
  const href = await p.locator("#modal .project-link").first().getAttribute("href");
  assert(href.startsWith("/published?v=sha256%3A"));
  return new URL(href, url).href;
}
async function checkWrite(p, context) {
  const one = await draft(p, "生成 GitHub 看板，近 7 天");
  await p.fill("#goal", "生成不在清单中的项目大屏");
  assert(await p.isDisabled("#confirm"));
  await click(p, "generate");
  await p.locator(".notice.error").waitFor();
  const second = await draft(p, "生成三平台运营大屏，近 30 天展示全部指标，连续 7 天无提交标红。");
  assert.notEqual(second.draft.digest, one.draft.digest);
  assert.equal(second.draft.previous, one.draft.digest);
  const firstPage = await publish(p);
  const live = await context.newPage();
  await live.goto(firstPage);
  await live.locator(".connection").filter({ hasText: "已同步" }).waitFor();
  stats.liveFirstMs = await live.evaluate(() => Math.ceil(performance.now()));
  assert(stats.liveFirstMs <= 3000);
  assert.equal(await live.locator(".source-panel").count(), 4);
  await fits(live);
  for (const [width, height] of [
    [1440, 900],
    [1920, 1080],
    [1366, 768],
    [1280, 800],
    [1440, 950],
  ]) {
    await live.setViewportSize({ width, height });
    await fits(live);
    const bottom = await live
      .locator(".source-panel")
      .last()
      .evaluate((node) => node.getBoundingClientRect().bottom);
    assert(
      bottom <= height,
      "last report card not visible at " + width + "×" + height + " (" + bottom + ")",
    );
  }
  await live.waitForTimeout(320);
  await screen(live, "published");
  stats.liveChart = await frames(live);
  const result = await Promise.all([
    p.waitForEvent("download"),
    p.getByText("下载网页", { exact: true }).click(),
  ]);
  const downloaded = result[0];
  const name = downloaded.suggestedFilename();
  assert.match(name, /^gitfab-[a-f0-9]{10}\.html$/);
  const tmp = fs.mkdtempSync(path.join(require("node:os").tmpdir(), "gitfab-offline-"));
  const file = path.join(tmp, name);
  await downloaded.saveAs(file);
  assert(fs.readFileSync(file, "utf8").includes("gitfab-program"));
  const disconnected = await context.browser().newContext({ offline: true });
  const offline = await disconnected.newPage();
  offline.setDefaultTimeout(5500);
  offline.on("pageerror", (e) => errors.push(e.message));
  await offline.goto(pathToFileURL(file).href);
  await offline.locator(".connection").filter({ hasText: "离线快照" }).waitFor();
  assert.equal(await offline.locator(".source-panel").count(), 4);
  stats.offline = true;
  await offline.close();
  await disconnected.close();
  fs.unlinkSync(file);
  fs.rmdirSync(tmp);
  await click(p, "close");
  await p.locator("#options summary").click();
  await p.locator("#sources input").first().uncheck();
  await p.locator("#fields input").first().uncheck();
  await p.selectOption("#range", "14");
  await p.selectOption("#theme", "light");
  await p.locator("#threshold").fill("12");
  assert.ok(await p.isDisabled("#confirm"));
  assert.equal(await p.locator("#sources .source-choice small").count(), 4);
  assert.equal(await p.locator("#compose").count(), 0);
  const phrase = await p.inputValue("#goal");
  assert.ok(phrase.includes("14 天") && phrase.includes("12 天"));
  const third = await draft(p);
  assert.equal(third.draft.plan.window, 14);
  assert.equal(third.draft.plan.sources.length, 3);
  assert.deepEqual(third.draft.plan.sources, second.draft.plan.sources.slice(1));
  assert.equal(third.draft.plan.fields.length, 5);
  assert.deepEqual(third.draft.plan.fields, second.draft.plan.fields.slice(1));
  assert.equal(third.draft.plan.threshold, 12);
  assert(!third.draft.plan.dark);
  await screen(p, "custom");
  const freshPage = await publish(p);
  assert.notEqual(firstPage, freshPage);
  await click(p, "close");
  await live.goto(url.origin + "/published");
  await live.locator(".source-panel").first().waitFor();
  assert.equal(await live.locator(".source-panel").count(), 3);
  await click(p, "history");
  await p.locator("#modal .version").nth(1).getByText("恢复此版本", { exact: true }).click();
  await byText(p, "确认恢复");
  await p.getByRole("heading", { name: "大屏已发布" }).waitFor();
  await live.reload();
  await live.locator(".source-panel").first().waitFor();
  assert.equal(await live.locator(".source-panel").count(), 4);
  await live.goto(freshPage);
  await live.locator(".source-panel").first().waitFor();
  assert.equal(await live.locator(".source-panel").count(), 3);
  stats.previousVersion = true;
  await click(p, "close");
  // Exercise all nonempty subsets of the four-source fixture. In particular the
  // two same-name mirrors cannot turn one checked repository into two.
  const approved = second.draft.plan.sources;
  const metrics = second.draft.plan.fields;
  for (let mask = 1; mask < 1 << approved.length; mask++) {
    const selected = approved.filter((_, i) => mask & (1 << i));
    const metric = metrics[(mask - 1) % metrics.length];
    await p.locator("#options summary").click();
    await p.locator("#sources input, #fields input").evaluateAll(
      (inputs, values) => {
        for (const input of inputs) {
          if (input.checked !== values.includes(input.value)) input.click();
        }
      },
      [...selected.map((s) => s.id), metric],
    );
    if (mask === 1) {
      await p.locator("#threshold").fill("0");
      assert(await p.isDisabled("#generate"));
      assert(await p.isDisabled("#confirm"));
    }
    await p.locator("#threshold").fill(String(mask));
    const response = await draft(p);
    assert.deepEqual(response.draft.plan.sources, selected);
    assert.deepEqual(response.draft.plan.fields, [metric]);
    assert.equal(response.draft.plan.threshold, mask);
    assert.equal(response.history.active, second.draft.digest);
  }
  stats.sourceCombinations = (1 << approved.length) - 1;
}
async function checkPublished(p) {
  const { canRead, checkRows, decode, inspectCards } = require("./published.cjs");
  let spec, failure;
  const pin = url.searchParams.get("v");
  let reads = 0;
  await p.context().route("**/*", async (route) => {
    const r = route.request();
    try {
      assert(canRead(url, spec, r.method(), r.url(), r.postData()), "out of scope request");
      const response = await route.fetch({ maxRedirects: 0 });
      assert.equal(response.status(), 200);
      if (spec) reads++;
      else spec = decode(await response.text(), pin);
      await route.fulfill({ response });
    } catch (err) {
      failure = err;
      await route.abort();
    }
  });
  const response = p.waitForResponse((r) => r.url() === url.origin + "/api/insights");
  const [, metrics] = await Promise.all([p.goto(url.href), response]).catch((e) => {
    throw failure || e;
  });
  assert.equal(metrics.status(), 200);
  const { ok, active, data } = await metrics.json();
  assert.equal(ok, true);
  assert.equal(typeof active, "boolean");
  assert(active || pin);
  await p.locator(".connection").filter({ hasText: "已同步" }).waitFor();
  const timings = await p.evaluate(async () => {
    const synced = performance.now();
    await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
    return { synced, first: performance.getEntriesByName("first-contentful-paint")[0]?.startTime };
  });
  assert(Number.isFinite(timings.first) && timings.first > 0);
  const rows = checkRows(spec, data);
  const method = await p.locator(".method").textContent();
  assert(method.includes(spec.digest) && method.includes(data.digest));
  Object.assign(stats, {
    spec: spec.digest,
    active,
    plan: spec.plan,
    metrics: data.digest,
    now: data.now,
    captured: data.captured,
    interval: data.interval,
    freshness: data.freshness,
    firstMs: timings.first,
    syncedMs: timings.synced,
    within3s: timings.first <= 3000,
    rows,
    allFresh: rows.every((r) => r.fresh),
  });
  await screen(p, "published");
  if (rows.some((r) => r.state !== "missing")) stats.liveChart = await frames(p);
  await inspectCards(p, rows, spec.plan);
  await p.evaluate(() => window.scrollTo(0, 0));
  for (const [width, height] of sizes) {
    await p.setViewportSize({ width, height });
    await fits(p);
    if (width === 390) await screen(p, "published-mobile");
  }
  if (failure) throw failure;
  assert.equal(reads, 1, "cannot mix two refreshes in one measurement");
  stats.sizes = sizes;
  stats.checked = true;
}
async function main() {
  const browser = await chromium.launch({
    executablePath: exe,
    headless: true,
    args: ["--no-proxy-server"],
  });
  try {
    const ctx = await browser.newContext({
      viewport: { width: 1440, height: 950 },
      locale: "zh-CN",
      hasTouch: true,
      serviceWorkers: "block",
    });
    ctx.setDefaultTimeout(7500);
    ctx.on("page", (p) => {
      p.on("pageerror", (e) => errors.push(e.message));
      p.on("console", (m) => {
        if (m.type() === "error") errors.push(m.text().slice(0, 180));
      });
      p.on("request", (r) => {
        if (!r.url().startsWith(url.origin + "/") && !r.url().startsWith("file://"))
          outside.push(r.resourceType());
      });
    });
    const p = await ctx.newPage();
    try {
      if (published) await checkPublished(p);
      else {
        await p.goto(url.href);
        await checkRead(p);
        if (lab) await checkWrite(p, ctx);
      }
    } catch (e) {
      await screen(p, "error");
      throw e;
    }
    assert.deepEqual(errors, []);
    assert.deepEqual(outside, []);
    stats.version = browser.version();
    stats.time = new Date().toISOString();
    stats.lab = lab;
    console.log(JSON.stringify(stats, (key, value) => (key === "elapsedMs" ? undefined : value)));
    if (saved) fs.writeFileSync(path.join(saved, "checks.json"), JSON.stringify(stats, null, 2));
  } finally {
    await browser.close();
  }
}
main().catch((err) => {
  console.error(err, errors, stats);
  process.exitCode = 1;
});
