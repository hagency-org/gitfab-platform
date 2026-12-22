// Read-only Chrome checks against a running local rehearsal with at least one verified task.
// If GITFAB_HOME is supplied, verify operator login + logout as well. No writes or model calls.
"use strict";
const { chromium } = require("playwright-core");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const os = require("node:os");
const proc = require("node:child_process");
const home = process.env.GITFAB_HOME || "var/lab";
const config = JSON.parse(fs.readFileSync(path.join(home, "config.json")));
assert.equal(config.mode, "rehearsal");
const base = "http://127.0.0.1:" + config.bind_port + "/";
const bin = path.resolve(process.env.GITFAB_BIN || "target/debug/gitfab-platform");
const snapshots = process.env.GITFAB_BROWSER_OUTPUT;
if (snapshots) fs.mkdirSync(snapshots, { recursive: true, mode: 0o700 });
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gitfab-ui-"));
async function main() {
  const all = await (await fetch(base + "api/state")).json();
  const run =
    process.argv[2] ||
    all.runs.find((r) => ["complete", "rolled_back"].includes(r.stage) && !r.pending)?.id;
  assert.match(run, /^gf-[0-9a-f]{20}$/);
  const selected = (await (await fetch(base + "api/state?run=" + run)).json()).selected;
  const browser = await chromium.launch({
    executablePath:
      process.env.CHROME ||
      (process.platform === "darwin"
        ? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
        : "/usr/bin/google-chrome"),
    headless: true,
    args: ["--no-proxy-server"],
  });
  try {
    const context = await browser.newContext({ viewport: { width: 1440, height: 960 } });
    const page = await context.newPage();
    page.setDefaultTimeout(20000);
    let connection,
      websockets = 0;
    const errors = [];
    page.on("pageerror", (error) => errors.push(error.message));
    page.on("response", (r) => {
      if (r.status() >= 400) errors.push(r.status() + " " + new URL(r.url()).pathname);
    });
    await page.routeWebSocket("**/changes", async (ws) => {
      connection = ws;
      websockets++;
      ws.connectToServer();
    });
    const shot = async (name) => {
      if (snapshots) {
        await page.evaluate(() => window.scrollTo({ top: 0, left: 0, behavior: "instant" }));
        await page.screenshot({ path: path.join(snapshots, name + ".png"), fullPage: true });
      }
    };
    const viewport = async (w, h) => {
      await page.setViewportSize({ width: w, height: h });
      const sizes = await page.evaluate(() => [document.documentElement.scrollWidth, innerWidth]);
      assert.ok(sizes[0] <= sizes[1], `overflow (${sizes})`);
    };
    await page.goto(base + "?run=" + run);
    await page.waitForSelector("article.detail");
    await page.getByText("实时更新", { exact: true }).waitFor();
    assert.match(await page.locator("article").innerText(), new RegExp(run));
    assert.equal(await page.locator("#role").innerText(), "只读 · 登录");
    await shot("studio");
    await page.click("[data-action=runtime]");
    await page.waitForSelector("#probe .badge");
    assert.ok((await page.locator("#probe").innerText()).includes(selected.run.project.port));
    assert.equal(await page.locator('#probe a[href$="/health"]').count(), 1);
    assert.equal(await page.locator('#probe a[href$="/version"]').count(), 1);
    await viewport(390, 844);
    await page.click("#cancel");
    await viewport(1440, 960);
    const picker = page.locator(".project-picker");
    const cards = picker.locator("button");
    const visibleRuns = () =>
      page.locator(".ticket").evaluateAll((rows) => rows.map((row) => row.dataset.run));
    assert.equal(await cards.count(), all.projects.length + 1);
    assert.deepEqual(await visibleRuns(), all.runs.map((r) => r.id));
    for (const [i, project] of all.projects.entries()) {
      const rows = all.runs.filter((r) => r.project === project.id);
      const card = cards.nth(i + 1);
      assert.equal(await card.locator("b").innerText(), project.title);
      assert.equal(await card.locator("small").innerText(), rows.length + " 条任务");
      await card.click();
      await picker.locator('[aria-pressed=true]').filter({ hasText: project.id }).waitFor();
      assert.equal(new URL(page.url()).searchParams.get("project"), project.id);
      assert.deepEqual(await visibleRuns(), rows.map((r) => r.id));
      if (rows.length) {
        assert.match(await page.locator("article .meta").innerText(), new RegExp(rows[0].id));
      } else {
        assert.equal(await page.locator("article").count(), 0);
        assert.ok((await page.locator(".studio > .blank").innerText()).includes(project.title));
      }
    }
    const matches = all.runs.filter(
      (r) => r.project === all.projects.at(-1).id && r.stage === "complete",
    );
    await page.selectOption("#filter", "complete");
    await page.waitForFunction((n) => document.querySelectorAll(".ticket").length === n, matches.length);
    if (matches.length) {
      await page.locator(".ticket.active").filter({ hasText: "已交付" }).waitFor();
    } else {
      await page.locator(".studio > .blank").filter({ hasText: "当前状态" }).waitFor();
      assert.equal(await page.locator("article").count(), 0);
    }
    assert.deepEqual(await visibleRuns(), matches.map((r) => r.id));
    await cards.first().click();
    await picker.locator('[data-project=""][aria-pressed=true]').waitFor();
    assert.deepEqual(await visibleRuns(), all.runs.map((r) => r.id));
    assert.equal(await page.locator("#filter").inputValue(), "all");
    await page.locator(`[data-run="${run}"]`).click();
    await page.locator("article .meta").filter({ hasText: run }).waitFor();
    await page.click("[data-tab=history]");
    await page.click('[data-revision="1"]');
    await page.waitForSelector("[data-action=now]");
    assert.equal(await page.locator("article .controls button").count(), 0);
    assert.equal(await page.locator("[data-action=runtime]").count(), 0);
    assert.match(await page.locator("article").innerText(), /历史回放/);
    await page.click("[data-action=now]");
    await page.waitForSelector("[data-action=audit]");
    await page.click("nav [data-view=monitor]");
    await page.waitForSelector(".monitor");
    assert.equal(await page.locator(".monitor strong").innerText(), String(selected.run.tokens));
    assert.equal(await page.locator(".projects button").count(), all.projects.length);
    assert.equal(await page.locator(".monitor [data-action=runtime]").count(), 1);
    await shot("monitor");
    await viewport(1366, 768);
    await shot("monitor-1366");
    await viewport(390, 844);
    await viewport(1440, 960);
    await connection.close({ code: 1000, reason: "reconnect-test" });
    await page.getByText("轮询中", { exact: true }).waitFor();
    await page.getByText("实时更新", { exact: true }).waitFor();
    assert.ok(websockets >= 2, "did not reconnect to changes");
    await page.click("nav [data-view=audit]");
    await page.waitForSelector(".verified");
    await shot("audit");
    await page.selectOption("#search-module", "execute");
    await page.click("[data-action=search]");
    await page.waitForSelector(".lookup details");
    assert.ok(
      (await page.locator(".lookup summary").allInnerTexts()).every((t) => t.startsWith("execute")),
    );
    const event = page.waitForEvent("download");
    await page.click('a[href^="/api/bundle"]');
    const file = await event;
    const bundle = path.join(tmp, "result.tar.gz");
    await file.saveAs(bundle);
    const verified = JSON.parse(
      proc.execFileSync(bin, ["check", bundle, "--keys", path.resolve(home, "keys")], {
        encoding: "utf8",
        cwd: tmp,
      }),
    );
    assert.equal(verified.ok, true);
    assert.equal(verified.run, run);
    assert.equal(verified.tokens, selected.run.tokens);
    if (process.env.GITFAB_FULL_SUITE) {
      const download = async (name) => {
        const received = page.waitForEvent("download");
        await page.locator(`.verified a[href*="${name}"]`).click();
        const dest = path.join(tmp, name);
        await (await received).saveAs(dest);
        return dest;
      };
      const index = await download("handoff.json");
      const anchors = await download("matrix-anchors.json");
      const proof = JSON.parse(fs.readFileSync(anchors));
      assert.equal(proof.run, run);
      assert.equal(proof.approval.event_id, selected.run.spec.approval_event);
      const args = [
        "check",
        bundle,
        "--keys",
        path.resolve(home, "keys"),
        "--index",
        index,
        "--anchors",
        anchors,
      ];
      assert.equal(JSON.parse(proc.execFileSync(bin, args, { encoding: "utf8", cwd: tmp })).ok, true);
      proof.events[0].sender = "@unexpected:example";
      fs.writeFileSync(anchors, JSON.stringify(proof));
      assert.equal(proc.spawnSync(bin, args, { cwd: tmp }).status, 1);
      assert.match(await page.locator(".audit").innerText(), /Rust 清单/);
    }
    const data = fs.readFileSync(bundle);
    data[Math.floor(data.length / 2)] ^= 1;
    fs.writeFileSync(bundle, data);
    assert.notEqual(
      proc.spawnSync(bin, ["check", bundle, "--keys", path.resolve(home, "keys")], { cwd: tmp }).status,
      0,
    );
    await viewport(390, 844);
    await page.click("nav [data-view=acceptance]");
    await page.waitForSelector(".check-grid");
    await viewport(390, 844);
    const reference = page.locator('.check-nav a[href*="view=ael"]');
    assert.equal(await reference.getAttribute("href"), "https://hagency-org.github.io/gitfab-platform/?view=ael&lang=zh");
    assert.equal(await reference.getAttribute("rel"), "noopener noreferrer");
    await page.click("[data-section=info]");
    assert.equal(await page.locator(".check-line").count(), 10);
    await page.click('[data-annotate="info-0"]');
    await page.waitForSelector("dialog textarea[readonly]");
    await page.click("#cancel");
    await viewport(1440, 960);
    await page.click("[data-section=DEMO-01]");
    assert.equal(await page.locator(".check-line").count(), 9);
    await shot("acceptance");
    const dl = page.waitForEvent("download");
    await page.click("[data-action=export-sheet]");
    const exported = await dl;
    const sheetPath = path.join(tmp, "worksheet.json");
    await exported.saveAs(sheetPath);
    const sheet = JSON.parse(fs.readFileSync(sheetPath));
    assert.equal(sheet.items.length, 60);
    assert.equal(sheet.info.length, 10);
    assert.equal(sheet.mode, "rehearsal");
    const deliver = sheet.links.filter((l) => l.kind === "delivery" && l.verified_index);
    const restored = sheet.links.filter((l) => l.kind === "rollback" && l.verified_index);
    assert.ok([...deliver, ...restored].every((l) => l.matrix));
    // Local exercises must remain visible without replacing the latest room evidence.
    const latest = new Map();
    for (const r of all.runs) {
      if (r.pending || !["complete", "rolled_back"].includes(r.stage)) continue;
      const state = await (await context.request.get(base + "api/state?run=" + r.id)).json();
      const matrix = state.selected.run.input.matrix;
      const key = [r.project, r.stage, matrix].join("/");
      if (!latest.has(key)) latest.set(key, r.id);
    }
    assert.deepEqual(sheet.links.map((l) => l.id).sort(), [...latest.values()].sort());
    const pairs = deliver.filter((d) =>
      restored.some(
        (b) =>
          b.project === d.project &&
          b.sha === d.sha &&
          b.tag === d.tag &&
          b.report.rollback.image === d.report.image,
      ),
    );
    if (process.env.GITFAB_FULL_SUITE) {
      assert.equal(deliver.length, 5);
      assert.equal(pairs.length, 5);
      assert.equal(
        deliver.reduce((n, d) => n + d.report.blackbox, 0),
        44,
      );
      const ids = process.env.GITFAB_FULL_SUITE.split(",");
      if (ids.length === 5) assert.deepEqual(deliver.map((d) => d.id).sort(), ids.sort());
    }
    if (snapshots) fs.copyFileSync(sheetPath, path.join(snapshots, "worksheet.json"));
    await page.click("[data-view=studio]");
    await page.waitForSelector("article.detail");
    await viewport(390, 844);
    await shot("studio-mobile");
    await page.click("[data-action=create]");
    await page.waitForSelector("dialog input[type=password]");
    await page.click("#cancel");
    await viewport(1440, 960);
    await page.click("#role");
    await page.fill("[name=token]", fs.readFileSync(path.join(home, "operator.token"), "utf8").trim());
    await page.click("dialog button[type=submit]");
    await page.getByText("操作员 · 退出", { exact: true }).waitFor();
    await cards.last().click();
    await picker.locator('[aria-pressed=true]').filter({ hasText: all.projects.at(-1).id }).waitFor();
    await page.click("[data-action=create]");
    assert.equal(await page.locator('dialog [name="project"]').inputValue(), all.projects.at(-1).id);
    await page.click("#cancel");
    await page.click("#role");
    assert.equal(await page.evaluate(() => sessionStorage.getItem("gitfab-operator") === null), true);
    assert.deepEqual(errors, []);
    console.log(
      JSON.stringify({
        ok: true,
        version: browser.version(),
        run,
        websockets,
        downloadVerified: true,
        observationVerified: Boolean(process.env.GITFAB_FULL_SUITE),
        tamperRejected: true,
        items: sheet.items.length,
        projects: deliver.length,
        studioProjects: all.projects.length,
        rollbackPairs: pairs.length,
        manualConfirmed: sheet.items.filter((row) => row.result === "已核验").length,
        tokens: verified.tokens,
      }),
    );
  } finally {
    await browser.close();
  }
}
main()
  .catch((e) => {
    console.error(e.message);
    process.exitCode = 1;
  })
  .finally(() => fs.rmSync(tmp, { recursive: true, force: true }));
