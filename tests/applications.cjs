"use strict";
// Use only a dedicated rehearsal showcase and its limited operator credential (stdin).
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { chromium } = require("playwright-core");
const credential = fs.readFileSync(0, "utf8").trim();
const base = new URL(process.argv[2] || "http://127.0.0.1:17891");
assert.ok(
  base.protocol === "http:" &&
    base.hostname === "127.0.0.1" &&
    base.port &&
    !base.username &&
    !base.password,
);
assert.ok(
  credential.length >= 32 && !/\s/.test(credential),
  "provide a showcase credential on stdin",
);
const out = process.env.GITFAB_APP_PROOF;
const desktop = { width: 1440, height: 930 };
const errors = [],
  reports = {};
const origin = base.origin;
async function login(page) {
  await page.click("#account");
  assert.equal(new URL(page.url()).origin, origin);
  await page.fill("#token", credential);
  await page.click("#login button.primary");
  await page.waitForSelector("#login", { state: "hidden" });
  await page.waitForFunction(() => document.querySelector("#token").value === "");
}
async function snapshot(page, name) {
  if (new URL(page.url()).pathname === "/apps")
    await page.waitForSelector("#toast", { state: "hidden" });
  for (const width of [1440, 1100, 820, 390, 320]) {
    await page.setViewportSize({ width, height: width < 500 ? 844 : 930 });
    const w = await page.evaluate(() => document.documentElement.scrollWidth);
    assert.ok(w <= width, `${name} viewport ${width}, actual ${w}`);
    if (out && [1440, 390].includes(width))
      await page.screenshot({ path: path.join(out, `${name}-${width}.png`), fullPage: true });
  }
  await page.setViewportSize(desktop);
}
async function main() {
  if (out) fs.mkdirSync(out, { recursive: true, mode: 0o700 });
  const browser = await chromium.launch({
    channel: "chrome",
    headless: true,
    args: ["--disable-gpu", "--no-proxy-server"],
  });
  const ctx = await browser.newContext({ viewport: desktop, acceptDownloads: true });
  ctx.setDefaultTimeout(18000);
  ctx.on("page", (p) => p.on("pageerror", (e) => errors.push(e.message.slice(0, 90))));
  try {
    const initial = await ctx.request.get(origin + "/api/state", { maxRedirects: 0 });
    assert.ok(initial.ok());
    const state = await initial.json();
    assert.ok(state.showcase && state.mode === "rehearsal" && state.projects.length === 5);
    const records = ({ runs }) => runs.map((r) => [r.id, r.version, r.stage]);
    const first = state.runs.find((r) => r.project === "DEMO-01" && r.stage === "complete");
    const guest = await ctx.request.post(origin + "/api/samples", {
      data: { run: first.id, revision: first.version },
    });
    assert.equal(guest.status(), 403);
    const headers = { Authorization: "Bearer " + credential };
    const check = await ctx.request.post(origin + "/api/agents/check", {
      headers,
      data: {},
      maxRedirects: 0,
    });
    assert.equal(check.status(), 403);
    const page = await ctx.newPage();
    function stage(name) {
      return snapshot(page, name);
    }
    await page.goto(origin + "/?run=" + first.id);
    await page.click('[data-action="open-app"]');
    await page.waitForURL((u) => u.searchParams.get("run") === first.id && u.pathname === "/apps");
    await page.waitForSelector(".status-hero");
    await login(page);
    const secondTab = async () => {
      const other = await ctx.newPage();
      await other.goto(origin + "/apps?project=DEMO-02");
      await other.waitForSelector("#task-form");
      await login(other);
      return other;
    };
    for (let n = 1; n <= 5; n++) {
      const project = "DEMO-0" + n;
      console.log("Checking", project);
      await page.click(`nav [data-project="${project}"]`);
      await page.waitForSelector(`#projects [data-project="${project}"][aria-current="page"]`);
      await page.waitForSelector("#canvas section");
      assert.equal(await page.innerText("#connect"), "运行正常");
      const proof = await require("./demo_0" + n + ".cjs")(page, stage, secondTab);
      if (n === 1 && process.env.GITFAB_EXPECT_OLD_RECEIPT === "1") assert.ok(proof.mismatch);
      reports[project] = proof;
      console.log(project, "OK");
    }
    await page.click("#brief");
    await page.waitForSelector('[data-brief="DEMO-05"][aria-pressed="true"]');
    await snapshot(page, "orders");
    await page.click('[data-app-project="DEMO-05"]');
    await page.waitForSelector('[data-case="valid"]');
    await page.goto(origin + "/?view=monitor&run=" + first.id);
    await page.waitForSelector('[data-action="open-app"]');
    await snapshot(page, "monitor");
    await page.click('[data-action="open-app"]');
    await page.waitForSelector(".status-hero");
    assert.equal(await page.inputValue("#deliveries"), first.id);
    const final = await (await ctx.request.get(origin + "/api/state")).json();
    assert.deepEqual(records(final), records(state));
    assert.deepEqual(errors, []);
    if (out)
      fs.writeFileSync(
        path.join(out, "browser-results.json"),
        JSON.stringify(
          {
            time: new Date().toISOString(),
            browser: browser.version(),
            deliveries: state.runs.length,
            unchanged: true,
            widths: [1440, 1100, 820, 390, 320],
            reports,
          },
          null,
          2,
        ) + "\n",
        { mode: 0o600 },
      );
    console.log(
      "OK · application navigation, sample permissions, task versions, JavaScript and widths",
    );
  } finally {
    await browser.close();
  }
}
main().catch((e) => {
  console.error(String(e.stack).replaceAll(credential, "[credential]").slice(0, 1100));
  process.exitCode = 1;
});
