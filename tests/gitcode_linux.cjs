"use strict";
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");
const { runInNewContext } = require("node:vm");

// Exercise the delivery page's row selection without a browser, a workshop or a forge.
const source = readFileSync(join(__dirname, "../ui/delivery/delivery.js"), "utf8");
const render = runInNewContext(
  source.slice(source.indexOf("const branches ="), source.indexOf("function card(")) +
    source.slice(source.indexOf("function baselineChecks("), source.indexOf("function proofView(")) +
    ";baselineChecks",
  { code: String },
);
const rows = (candidate, backend = "gitcode") => Object.fromEntries(render({ backend, candidate }));
const receipt = "sha256:" + "a".repeat(64);
const linux = {
  gitcodeLinux: { review: "none", verified: true },
  native: "missing",
  state: "open",
  tests: [{ key: "probe", verdict: "pass" }],
  checkReceipt: receipt,
};
const open = rows(linux);
assert.equal(open["GitCode 审查"], "暂无审查记录");
assert.equal(open["GitCode 合入"], "待合入");
assert.equal(open["外部检查"], "独立 Linux 节点");
assert.equal(open["平台 CI"], "无平台运行记录");
assert.equal(open["Linux 回执"], receipt);
assert.match(open["交付测试"], /1 项通过/);
const merged = rows({ ...linux, gitcodeLinux: { review: "approved", verified: true }, state: "merged" });
assert.equal(merged["GitCode 合入"], "已合入");
assert.equal(merged["GitCode 审查"], "已批准");
for (const changes of [
  { gitcodeLinux: { review: "pending", verified: false } },
  { gitcodeLinux: { review: "changes_requested", verified: true } },
  { gitcodeLinux: { review: "none", verified: false } },
  { state: "closed" },
  { native: "passed" },
  { workflow: { run_number: 7, workflow_run_id: "wrong" } },
  { external: "success" },
  { tests: [] },
  { tests: [{ verdict: "fail" }] },
  { checkReceipt: null },
  { checkReceipt: "not-a-digest" },
]) {
  const blocked = rows({ ...linux, ...changes });
  assert.equal(blocked["交付测试"], "回执未匹配当前提交");
  assert.equal(blocked["Linux 回执"], undefined);
  assert.doesNotMatch(JSON.stringify(blocked), /通过|delivery\.yml|运行 ID/);
}
const native = rows({ native: "passed", workflow: { run_number: 8, workflow_run_id: "legacy" } });
assert.equal(native["平台 CI"], "原生 CI 通过");
assert.equal(native["运行 ID"], "legacy");
const github = rows({ external: "success", checkReceipt: receipt, native: "missing" }, "github");
assert.equal(github["外部检查"], "GitHub 已匹配本次 Linux 回执");
assert.equal(github["回执摘要"], receipt);

// Optional full-page exercise. Every page request is answered in memory or aborted.
async function browserCheck() {
  const { chromium } = require("playwright-core");
  const browser = await chromium.launch({
    executablePath: process.env.CHROME_BIN ||
      (process.platform === "darwin"
        ? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
        : "/usr/bin/google-chrome"),
    args: ["--disable-background-networking", "--no-proxy-server", "--host-resolver-rules=MAP * ~NOTFOUND"],
  });
  try {
    const page = await browser.newPage({ locale: "zh-CN", offline: true, serviceWorkers: "block" });
    page.setDefaultTimeout(5000);
    const errors = [];
    page.on("pageerror", (e) => errors.push(e.message));
    const assets = (file) => readFileSync(join(__dirname, "../ui/delivery", file), "utf8");
    const origin = "http://127.0.0.1:17999";
    const samples = [
      linux,
      { ...linux, state: "merged", gitcodeLinux: { review: "approved", verified: true } },
      { ...linux, gitcodeLinux: { review: "changes_requested", verified: false }, checkReceipt: null },
      { native: "passed", workflow: { run_number: 8, workflow_run_id: "legacy" } },
      { native: "missing", external: "success", checkReceipt: receipt },
    ];
    const projects = samples.map((sample, i) => {
      const id = "DEMO-0" + (i + 1);
      const repo = "example/" + id;
      const backend = i === 4 ? "github" : "gitcode";
      const url = "https://" + backend + ".com/" + repo + (i === 4 ? "/pull/7" : "/merge_requests/7");
      return {
        id, repo, backend, title: id,
        base: { release: id, sha: "a".repeat(40), tag: "v1.0.0", cases: 1, deployed: 1000 },
        candidate: {
          title: "页面测试", proposal: "离线样例", read: 1000, state: "open", sha: "b".repeat(40),
          agentSpec: "2.0.0", pr: 7, url, ...sample, tests: [{ key: "probe", test: "check", verdict: "pass" }],
        },
      };
    });
    await page.route("**/*", async (route) => {
      const request = route.request();
      const url = new URL(request.url());
      if (url.origin === origin) {
        const send = (type, body) => route.fulfill({ contentType: type + "; charset=utf-8", body });
        if (url.pathname === "/")
          return send("text/html", assets("index.html").replace("<!--workshop-header-->", assets("header.html")));
        if (url.pathname === "/delivery.css") return send("text/css", assets("delivery.css"));
        if (url.pathname === "/delivery.js")
          return send("text/javascript", assets("shared.js") + "\n" + assets("delivery.js"));
        if (url.pathname === "/api/delivery") {
          const op = request.postDataJSON().op;
          if (op === "board") return route.fulfill({ json: { ok: true, board: { projects, office: "@bot:example.invalid" } } });
          if (op === "status") return route.fulfill({ json: { ok: true, items: [], checked: 1000 } });
        }
      }
      errors.push("unexpected request");
      return route.abort();
    });
    await page.goto(origin + "/#DEMO-01/proof");
    for (const width of [1360, 360]) {
      await page.setViewportSize({ width, height: 850 });
      for (const [i, project] of projects.entries()) {
        await page.getByRole("link", { name: project.id + " 证据" }).click();
        const proof = await page.locator("#detail").innerText();
        assert.equal(await page.locator("#detail a.pr").getAttribute("href"), project.candidate.url);
        assert.ok(proof.includes(["暂无审查记录", "已批准", "要求修改", "原生 CI 通过", "GitHub 已匹配"][i]));
        if (i < 3) {
          assert.ok(proof.includes(i === 1 ? "已合入" : "待合入"));
          assert.equal(proof.includes("Linux 回执"), i !== 2);
          assert.doesNotMatch(proof, /原生 CI 通过|delivery\.yml|运行 ID/);
        }
        assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1));
        await page.getByRole("button", { name: "查看需求", exact: true }).click();
        assert.equal((await page.locator("#detail").innerText()).includes("独立 Linux 节点测试"), i < 3);
      }
    }
    assert.equal(await page.locator("#released").textContent(), "0/ 5");
    assert.equal(await page.locator("#merged").textContent(), "1/ 5");
    assert.deepEqual(errors, []);
  } finally {
    await browser.close();
  }
}
if (process.argv.includes("--browser")) {
  browserCheck().catch((error) => {
    console.error(error);
    process.exitCode = 1;
  });
}
