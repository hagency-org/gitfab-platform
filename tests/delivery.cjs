// Render the complete extracted cover without starting a local HTTP server.
"use strict";
const fs = require("node:fs");
const path = require("node:path");
const { pathToFileURL, fileURLToPath } = require("node:url");
const assert = require("node:assert/strict");
const { chromium } = require("playwright-core");
const folder = path.resolve(process.argv[2]);
const save = process.argv[3] && path.resolve(process.argv[3]);
const chrome =
  process.env.CHROME_BIN ||
  (process.platform === "darwin"
    ? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
    : "/usr/bin/google-chrome");

async function test() {
  const browser = await chromium.launch({
    executablePath: chrome,
    headless: true,
    args: ["--no-proxy-server"],
  });
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 980 } });
    const errors = [];
    page.setDefaultTimeout(22000);
    page.on("pageerror", (e) => errors.push(e.message));
    page.on("console", (m) => {
      if (m.type() === "error") errors.push(m.text().slice(0, 250));
    });
    const remote = [];
    page.on("request", (r) => {
      if (/^https?:/.test(r.url())) remote.push(r.url());
    });
    const url = pathToFileURL(path.join(folder, "index.html")).href;
    await page.goto(url);
    if (save) fs.mkdirSync(save, { recursive: true, mode: 0o700 });
    const capture = async (name) => {
      if (save) await page.screenshot({ path: path.join(save, name + ".png"), fullPage: false });
    };
    const checkWidth = async (width, height) => {
      await page.setViewportSize({ width, height });
      const bounds = await page.evaluate(() => [document.documentElement.scrollWidth, innerWidth]);
      assert(bounds[0] <= bounds[1] + 1, "horizontal document overflow " + bounds);
    };
    assert.equal(await page.locator(".project").count(), 5);
    assert.equal(await page.locator(".metric").count(), 5);
    assert.equal(await page.locator(".metric:last-child .num").textContent(), "0 / 60");
    const pageData = JSON.parse(await page.locator("#data").textContent());
    if (pageData.batches?.length) {
      assert.equal(
        await page.locator("#batch-note > div").count(),
        pageData.batches.length + (pageData.interventions?.length ? 1 : 0),
      );
      if (pageData.batches.length === 2)
        assert.equal(pageData.batches[1].matches, pageData.batches[1].commands);
      if (pageData.interventions?.length) {
        assert.equal(pageData.interventions[0].outcome, "manual_intervention");
        assert.match(await page.locator(".intervention").innerText(), /两次自动返工/);
      }
    }
    await capture("wide");
    const targets = new Set();
    for (let i = 0; i < 5; i++) {
      await page.locator(".project").nth(i).click();
      assert.match(await page.locator("#case").textContent(), new RegExp("DEMO-0" + (i + 1)));
      assert.equal(await page.locator(".step").count(), 3);
      assert.equal(
        await page.locator(".step code").first().innerText(),
        await page.locator(".step code").last().innerText(),
      );
      assert.notEqual(
        await page.locator(".step code").first().innerText(),
        await page.locator(".step code").nth(1).innerText(),
      );
      for (const a of await page.locator("a[href]").evaluateAll((list) => list.map((n) => n.href))) {
        const u = new URL(a);
        if (u.protocol === "file:") {
          const file = fileURLToPath(u);
          assert(fs.existsSync(file), path.basename(file));
          targets.add(file);
        } else assert.equal(u.hostname, "127.0.0.1");
      }
    }
    await page.locator("nav a[href='#screens']").click();
    for (let i = 0; i < 4; i++) {
      await page.locator("#screen-pick button").nth(i).click();
      await page.locator("#hero-img").evaluate((img) => img.decode());
      await page.click("#enlarge");
      await page.locator("dialog[open] img").evaluate((img) => img.decode());
      await page.click("#close");
    }
    await page.locator("nav a[href='#overview']").click();
    await checkWidth(1024, 730);
    await checkWidth(834, 1024);
    await checkWidth(390, 844);
    await capture("mobile");
    await page.locator(".project").nth(2).click();
    await checkWidth(360, 760);
    await checkWidth(320, 640);
    await checkWidth(1440, 980);
    await page.evaluate(() => scrollTo(0, 0));
    await page.emulateMedia({ media: "print" });
    assert.equal(await page.locator(".case-print:visible").count(), 5);
    if (save)
      await page.pdf({
        path: path.join(save, "print.pdf"),
        printBackground: true,
        preferCSSPageSize: true,
      });
    await page.emulateMedia({ media: "screen" });
    assert.deepEqual(errors, []);
    assert.deepEqual(remote, []);
    console.log(
      JSON.stringify({
        ok: true,
        projects: 5,
        screenViews: 4,
        localLinks: targets.size,
        externalRequests: 0,
        minimumWidth: 320,
      }),
    );
  } finally {
    await browser.close();
  }
}
test().catch((e) => {
  console.error(e);
  process.exitCode = 1;
});
