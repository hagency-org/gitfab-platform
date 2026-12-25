// Two fresh loopback replicas, direct HTTP only. No fake responses or page injection.
"use strict";
const { chromium } = require("playwright-core");
const assert = require("node:assert/strict");

function endpoint(port) {
  assert(/^\d+$/.test(port) && +port >= 1024 && +port <= 65535);
  return "http://127.0.0.1:" + port;
}

async function check(browser, ports, capture) {
  const contexts = [];
  const blocked = [], errors = [];
  const origins = ports.map(endpoint);
  assert.equal(new Set(origins).size, 2);
  async function open(i) {
    const context = await browser.newContext({
      serviceWorkers: "block", acceptDownloads: false,
      viewport: i ? { width: 390, height: 844 } : { width: 1152, height: 790 },
    });
    contexts.push(context);
    const origin = origins[i];
    await context.route("**/*", route => {
      const u = new URL(route.request().url());
      if (u.origin === origin && /^\/(?:index\.html|app\.js|app\.css|favicon\.ico|tasks(?:\/(?:view\/(?:all|done|open)|\d+(?:\/complete)?))?)?$/.test(u.pathname))
        return route.continue();
      blocked.push(true);
      return route.abort();
    });
    const p = await context.newPage();
    p.on("pageerror", () => errors.push(true));
    p.setDefaultTimeout(5500);
    const page = await p.goto(origin + "/", { waitUntil: "load" });
    assert.equal(page.status(), 200, "root document did not load");
    assert.match(page.headers()["content-type"], /^text\/html\b/i);
    await p.locator("#draft").waitFor();
    await p.waitForFunction(() => !document.querySelector("#status").textContent.includes("加载"));
    return p;
  }
  async function read(i, path, options, status = 200) {
    const r = await fetch(origins[i] + path, { ...options, redirect: "error", signal: AbortSignal.timeout(4500) });
    assert.equal(r.status, status, path);
    return status === 204 ? null : r.json();
  }
  const first = "核对发布清单", second = "准备中文草稿", sample = "  尚未提交的中文草稿，继续核对！  ";
  const send = (title, status) => read(0, "/tasks", {
    method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ title }),
  }, status);
  try {
    const p = await open(0);
    const field = p.locator("#draft");
    const create = async (title, count) => {
      await field.fill(title);
      const response = p.waitForResponse(r => r.url() === origins[0] + "/tasks" && r.request().method() === "POST");
      await p.locator('#create-task button[type="submit"]').click();
      assert.equal((await response).status(), 201);
      await p.waitForFunction(n => document.querySelectorAll("#tasks li").length === n, count);
      assert.equal(await field.inputValue(), "");
    };
    assert.deepEqual(await read(0, "/tasks"), []);
    await create(first, 1);
    await create(second, 2);
    await p.getByRole("button", { name: "完成", exact: true }).first().click();
    await p.waitForFunction(() => document.querySelector("#count-done").textContent === "1");
    const items = await read(0, "/tasks");
    assert.deepEqual(items.map(r => [r.title, r.completed]), [[first, true], [second, false]]);
    assert.deepEqual(await read(0, "/tasks/" + items[0].id + "/complete", { method: "POST" }), items[0]);

    const ime = await p.context().newCDPSession(p);
    await field.focus();
    await ime.send("Input.imeSetComposition", { text: "zhongwen", selectionStart: 8, selectionEnd: 8 });
    await ime.send("Input.insertText", { text: sample });
    await ime.detach();
    assert.equal(await field.inputValue(), sample);
    const switches = ["open", "done", "all"];
    for (const key of switches) {
      const button = p.locator('[data-filter="' + key + '"]');
      const response = p.waitForResponse(r => r.url() === origins[0] + "/tasks/view/" + key);
      await button.click();
      const r = await response;
      assert.equal(r.status(), 200);
      const expected = items.filter(row => key === "all" || row.completed === (key === "done"));
      assert.deepEqual(await r.json(), { counts: { all: 2, open: 1, done: 1 }, items: expected });
      await p.waitForFunction(titles =>
        JSON.stringify([...document.querySelectorAll("#tasks li span")].map(s => s.textContent)) === JSON.stringify(titles),
        expected.map(x => x.title)
      );
      assert.equal(await button.getAttribute("aria-pressed"), "true");
      for (const [k, n] of [["all", 2], ["open", 1], ["done", 1]])
        assert.equal(await p.locator("#count-" + k).textContent(), String(n));
      assert.equal(await field.inputValue(), sample);
    }
    const phone = await open(1);
    assert.deepEqual(await read(1, "/tasks"), []);
    assert.equal(await phone.locator("#tasks li").count(), 0);
    assert.equal(await phone.locator("#draft").inputValue(), "");
    assert(await phone.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    if (capture) await p.screenshot({ path: capture, fullPage: true });
    await p.getByRole("button", { name: "删除", exact: true }).first().click();
    await p.waitForFunction(() => document.querySelectorAll("#tasks li").length === 1);
    await read(0, "/tasks/" + items[0].id, {}, 404);
    await send("   ", 400);
    await send("界".repeat(201), 400);
    assert.equal((await send("界".repeat(200), 201)).title.length, 200);
    assert.deepEqual(await read(1, "/tasks"), []);
    const reloaded = await p.goto(origins[0] + "/#test-chinese-draft");
    if (!reloaded) await p.reload();
    await p.locator('#regression[data-result="pass"]').waitFor();
    assert.deepEqual(blocked, []);
    assert.deepEqual(errors, []);
    return { filters: switches, counts: [2, 1, 1], draft: "preserved", ime: "chromium-cdp",
      replicas: 2, after_delete: 404, lengths: [400, 201, 400], regression: "passed" };
  } finally {
    await Promise.all(contexts.map(c => c.close()));
  }
}

async function main() {
  const browser = await chromium.launch({ headless: true, executablePath: process.env.CHROME_BIN || "/usr/bin/chromium",
    args: ["--disable-background-networking", "--disable-extensions", "--no-proxy-server", "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1"] });
  try {
    const result = await check(browser, process.argv.slice(2, 4), process.argv[4]);
    console.log(JSON.stringify({ engine: "Chromium", version: browser.version(), ...result }));
  } finally {
    await browser.close();
  }
}

main().catch(e => { console.error(e); process.exitCode = 1; });
