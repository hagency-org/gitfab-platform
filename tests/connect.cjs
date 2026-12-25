"use strict";
// Disposable Topcoat server, two fake office identities, no account or message writes.
const { chromium } = require("playwright-core");
const assert = require("node:assert/strict");
const { randomBytes } = require("node:crypto");
const path = require("node:path");
const fs = require("node:fs");
const os = require("node:os");
const net = require("node:net");
const { spawn } = require("node:child_process");
const { once } = require("node:events");

const sample = String.raw`import json,sys
r=json.load(sys.stdin)
a=r['action']
owner={"mxid":"@human:example.invalid"}
coordinator={"mxid":"@workshop:example.invalid"}
sp={"project":"prj_test","space":"!main:example.invalid","name":"项目空间"}
identity={"owner":owner,"coordinator":coordinator}
if a=="state":
 result=identity
elif a=="spaces":
 result={"spaces":[sp,dict(sp,space="!many:example.invalid")]}
elif a=="team":
 assert "room" not in r
 people=[{"name":"实现","id":"@dev:example.invalid","suggested_role":"implementer"},
         {"name":"审查","id":"@check:example.invalid","suggested_role":"reviewer"}]
 if r["space"]!=sp["space"]:
  people.append({"name":"审查二","id":"@review2:example.invalid","suggested_role":"reviewer"})
 result={"folder":"项目工作目录","people":people,"channels":[
    {"name":"同名频道","id":"!delivery:example.invalid","agents":["@dev:example.invalid"]},
    {"name":"同名频道","id":"!review:example.invalid","agents":["@check:example.invalid"]}]}
elif a=="enable":
 assert "room" not in r and r["space"]==sp["space"] and r["project"]==sp["project"]
 assert r["implementer"]=="@dev:example.invalid" and r["reviewer"]=="@check:example.invalid"
 assert r["review_room"]=="!review:example.invalid"
 result={**identity,"active":dict(sp,**r,folder="项目工作目录",ready=True)}
else:
 raise RuntimeError("unexpected endpoint")
print(json.dumps(dict(ok=True,**result)))
`;

async function main() {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gitfab-connect-"));
  const controller = path.join(tmp, "controller.py"),
    cfg = path.join(tmp, "key");
  const token = randomBytes(32).toString("hex");
  fs.writeFileSync(cfg, token, { mode: 0o600 });
  fs.writeFileSync(controller, sample, { mode: 0o600 });
  const reservation = net.createServer();
  reservation.listen(0, "127.0.0.1");
  await once(reservation, "listening");
  const port = reservation.address().port;
  reservation.close();
  await once(reservation, "close");
  const origin = "http://127.0.0.1:" + port;
  const child = spawn(
    process.env.GITFAB_CONNECT_BIN || path.resolve("target/debug/gitfab-connect"),
    ["--controller", controller, "--key-file", cfg, "--port", String(port)],
    { stdio: "ignore" },
  );
  let browser;
  try {
    browser = await chromium.launch({
      ...(process.env.CHROME_BIN ? { executablePath: process.env.CHROME_BIN } : { channel: "chrome" }),
      headless: true,
      args: ["--disable-gpu", "--no-proxy-server"],
    });
    for (let i = 0; i < 60; i++) {
      if (
        await fetch(origin)
          .then((r) => r.ok)
          .catch(() => false)
      )
        break;
      await new Promise((resolve) => setTimeout(resolve, 50));
    }
    const headers = {
      "Content-Type": "application/json",
      Authorization: "Bearer " + token,
      Origin: origin,
      "X-GitFab-Setup": "1",
    };
    for (let field of ["Origin", "Authorization", "X-GitFab-Setup"]) {
      const h = { ...headers };
      delete h[field];
      assert.equal(
        (
          await fetch(origin + "/api/connect", {
            method: "POST",
            headers: h,
            body: '{"action":"state"}',
          })
        ).status,
        403,
      );
    }
    for (const action of [
      { action: "exec" },
      { action: "team", project: "prj_test", space: "!main", room: "!other" },
    ]) {
      const response = await fetch(origin + "/api/connect", {
        method: "POST",
        headers,
        body: JSON.stringify(action),
      });
      assert.ok([400, 422].includes(response.status));
    }
    const page = await browser.newPage({ locale: "zh-CN" });
    const errors = [];
    page.setDefaultTimeout(7500);
    page.on("pageerror", (e) => errors.push(e.name));
    await page.route("**/*", (route) =>
      new URL(route.request().url()).origin === origin ? route.continue() : route.abort(),
    );
    await page.goto(origin + "/#" + token);
    await page.waitForSelector("#space:enabled");
    assert.equal(page.url(), origin + "/");
    assert.equal(await page.locator("#demo option").count(), 5);
    assert.equal(await page.locator("#admin").getAttribute("open"), null);
    await page.selectOption("#space", "!many:example.invalid");
    await page.waitForSelector("#reviewer:enabled");
    await page.selectOption("#reviewRoom", "!review:example.invalid");
    assert.equal(await page.inputValue("#reviewer"), "");
    assert.equal(await page.inputValue("#implementer"), "@dev:example.invalid");
    assert(await page.locator("#enable").isDisabled());
    await page.selectOption("#space", "!main:example.invalid");
    await page.waitForSelector("#reviewRoom:enabled");
    assert.equal(await page.inputValue("#reviewRoom"), "");
    assert(await page.locator("#enable").isDisabled());
    const labels = await page.locator("#reviewRoom option").allTextContents();
    assert(labels[1].includes("!delivery:example.invalid") && labels[2].includes("!review:example.invalid"));
    await page.selectOption("#reviewRoom", "!delivery:example.invalid");
    assert(await page.locator("#enable").isDisabled());
    await page.selectOption("#reviewRoom", "!review:example.invalid");
    await page.waitForSelector("#enable:enabled");
    assert.equal(await page.inputValue("#reviewer"), "@check:example.invalid");
    assert((await page.innerText("#spaceInfo")).includes("项目工作目录"));
    await page.selectOption("#reviewer", "@dev:example.invalid");
    assert(await page.locator("#enable").isDisabled());
    await page.selectOption("#reviewer", "@check:example.invalid");
    await page.click("#enable");
    await page.waitForSelector("#active");
    assert.equal(await page.innerText("#activeName"), "项目空间");
    assert((await page.innerText("#activeMeta")).includes("!review:example.invalid"));
    assert.equal(await page.innerText("#mention"), "@workshop:example.invalid");
    assert.equal(await page.locator("#setup").isHidden(), true);
    for (let width of [1366, 800, 390, 320]) {
      await page.setViewportSize({ width, height: 920 });
      assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth));
    }
    assert.deepEqual(errors, []);
    console.log(
      "Space settings: authentication guards, role hints, ambiguous names, assignment, 5 briefs, phone & desktop OK",
    );
  } finally {
    if (browser) await browser.close();
    if (child.exitCode === null) {
      child.kill();
      await once(child, "exit");
    }
    fs.rmSync(tmp, { recursive: true, force: true });
  }
}
main().catch((e) => {
  console.error(e.name, e.message.replace(/[a-f0-9]{64}/gi, "[private]"));
  process.exitCode = 1;
});
