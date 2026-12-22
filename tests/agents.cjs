"use strict";
// Isolated Chrome, no real clipboard writes, no decisions or Matrix messages.
const { chromium } = require("playwright-core");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const port = Number(process.env.GITFAB_AGENTS_PORT || "17889");
assert.ok(Number.isInteger(port) && port >= 1024 && port <= 65535);
const base = `http://127.0.0.1:${port}/`;
const output = process.env.GITFAB_BROWSER_OUTPUT;
const state = () => fetch(base + "api/state").then((r) => r.json());

async function main() {
  const info = await state();
  const ids = info.projects.map((p) => p.id);
  const browser = await chromium.launch({
    channel: "chrome",
    headless: true,
    args: ["--no-proxy-server", "--disable-gpu"],
  });
  const faults = [];
  if (output) fs.mkdirSync(output, { recursive: true, mode: 0o700 });
  try {
    const page = await browser.newPage({ locale: "zh-CN" });
    page.setDefaultTimeout(6500);
    page.on("pageerror", (error) => faults.push(error.message));
    page.on("request", (req) => {
      if (req.method() !== "GET" || !req.url().startsWith(base)) faults.push(req.method());
    });
    await page.addInitScript(() => {
      Object.defineProperty(navigator, "clipboard", {
        value: {
          writeText: async (text) => {
            window.copied = text;
          },
        },
      });
    });
    await page.goto(base + "?view=agents");
    await page.locator(".order-brief").waitFor();
    assert.equal(await page.locator("[data-brief]").count(), ids.length);
    for (const id of ids) {
      await page.locator(`[data-brief="${id}"]`).click();
      assert.equal(await page.locator(".order-brief li").count(), 3);
      await page.locator('[data-action="brief-copy"]').click();
      const copied = await page.evaluate(() => window.copied);
      assert.ok(copied.startsWith(`${info.agents ? info.coordinator + " " : ""}${id} UI `));
      assert.equal(new URL(page.url()).searchParams.get("order"), id);
    }
    await page.reload();
    await page.locator(`[data-brief="${ids.at(-1)}"][aria-pressed=true]`).waitFor();
    await page.locator(`[data-brief="${ids[0]}"]`).click();
    await page.locator("#toast:not(.on)").waitFor({ state: "attached" });
    for (const [width, height] of [
      [1440, 900],
      [1100, 780],
      [820, 960],
      [390, 844],
      [320, 720],
    ]) {
      await page.setViewportSize({ width, height });
      const overflow = await page.evaluate(() => document.documentElement.scrollWidth - innerWidth);
      assert.ok(overflow <= 1, `width ${width} overflows by ${overflow}`);
      if (output)
        await page.screenshot({ path: path.join(output, `agents-${width}.png`), fullPage: true });
    }
    await page.setViewportSize({ width: 1440, height: 900 });
    if (info.agents && info.runs.some((r) => r.ui && r.project === ids[0])) {
      await page.locator("[data-order-run]").click();
      await page.locator(".summary").waitFor();
      const summary = await page.locator(".summary").innerText();
      assert.ok(
        summary.includes(info.agents.implementer) && summary.includes(info.agents.reviewer),
      );
      assert.ok(summary.includes("待人工验证"));
      assert.equal(await page.locator(".proposal-steps .step").count(), 5);
      assert.equal(await page.locator('[data-action="runtime"]').count(), 0);
      const waiting = info.runs.filter((r) =>
        ["manual", "awaiting_spec", "needs_revision", "ui_reviewed"].includes(r.stage),
      );
      assert.ok(
        (await page.locator(".metrics").innerText())
          .replace(/\s/g, "")
          .includes("等待处理" + waiting.length),
      );
      const checks = page.locator(".milestone-checks");
      await checks.locator("summary").click();
      assert.equal(await checks.locator("li").count(), 6);
      assert.equal(await checks.locator("li .green").count(), 3);
      assert.equal(await checks.locator("li .orange").count(), 3);
      assert.ok((await checks.innerText()).includes("2.0.0"));
      if (output) await page.screenshot({ path: path.join(output, "task.png"), fullPage: true });
      await page.locator('[data-view="monitor"]').click();
      await page.locator(".monitor").waitFor();
      assert.ok(!(await page.locator(".monitor").innerText()).includes("等待部署"));
      if (output) await page.screenshot({ path: path.join(output, "monitor.png"), fullPage: true });
    }
    assert.deepEqual(faults, []);
    console.log("Chrome checks passed", {
      configured: !!info.agents,
      projects: ids.length,
      widths: 5,
    });
  } finally {
    await browser.close();
  }
}
main().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
