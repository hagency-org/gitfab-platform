// Isolated rendering tests only. Intercept every request without connecting to a workshop.
"use strict";
const assert = require("node:assert/strict");
const path = require("node:path");
const { chromium } = require("playwright-core");
const chrome =
  process.env.CHROME_BIN ||
  (process.platform === "darwin"
    ? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
    : "/usr/bin/google-chrome");

async function run() {
  const browser = await chromium.launch({ executablePath: chrome, headless: true });
  try {
    const page = await browser.newPage({ viewport: { width: 1360, height: 900 }, locale: "zh-CN" });
    page.setDefaultTimeout(4000);
    const errors = [],
      outside = [];
    page.on("pageerror", (e) => errors.push(e.message));
    const projects = Array.from({ length: 5 }, (_, i) => {
      const id = "DEMO-0" + (i + 1),
        repo = "sample/" + id;
      const base = { sha: "a".repeat(40), image: "image", tag: "v1.0.0", deployed: 1000, cases: 3 };
      const active = {
        sha: "b".repeat(40),
        image: "new",
        tag: "v2.0.0",
        receipt_id: "test-2",
        sbom_digest: "digest",
      };
      const url = "https://github.com/" + repo + "/pull/1";
      return {
        id,
        title: "页面测试 " + id,
        repo,
        backend: "github",
        base,
        candidate: {
          title: "测试任务",
          url,
          pr: 1,
          state: "merged",
          sha: "c".repeat(40),
          tests: [],
          read: "2026-01-02T00:00:00Z",
          native: "passed",
          proposal: "# Test\n\n## 使用场景\n\n<svg onload=alert(1)>\n",
        },
        newTask: {
          project: id,
          run: "test-" + id,
          pr: url,
          release: "https://github.com/" + repo + "/releases/tag/v2.0.0",
          revision: 18,
          active,
          state: "restored",
          confirmedBy: "@test:example.invalid",
          specRevision: 2,
          approvedAt: 1000,
          deployed: 1000,
          receipt: "fake-id",
          board: "test-card",
          tests: 3,
          room: "!room:example.invalid",
          implementer: "implemented",
          reviewer: "reviewed",
          root: "$root",
          spec: "test-hash",
          evidence: 6,
        },
      };
    });
    const board = {
      projects,
      space: "仅限测试",
      office: "@test:example.invalid",
      changes: projects.map((p) => ({
        project: p.id,
        active: p.newTask.active.sha,
        state: p.newTask.state,
        receipt: "test",
      })),
    };
    const ops = [];
    let expired = false;
    const respond = (data) => {
      if (data.op === "board") return { ok: true, board };
      if (data.op === "status")
        return {
          ok: true,
          items: projects.map((p) => ({
            id: p.id,
            tag: p.newTask.active.tag,
            sha: p.newTask.active.sha,
            state: "matched",
          })),
          checked: Date.now(),
        };
      const p = projects.find((p) => p.id === data.id);
      assert.equal(data.sha, p.newTask.active.sha);
      assert.equal(data.revision, p.newTask.revision);
      assert.ok(!data.session && !data.task?.session);
      ops.push(data.op);
      let result;
      if (data.op === "compare")
        result = {
          expected: data.previous ? p.base.sha : data.sha,
          git_sha: data.sha,
          version: "v2.0.0",
          matches: !data.previous,
        };
      if (data.op === "tasks") {
        if (data.task.op === "start") result = { items: [], lifetime_secs: 600 };
        else if (data.task.op === "view") {
          assert.equal(data.task.filter, "done");
          result = { filter: "done", items: [], counts: { all: 0, open: 0, done: 0 } };
        }
      }
      if (data.op === "document" || data.op === "check")
        result = {
          input: data.text || "# file",
          commit: data.sha,
          path: "specs/next.md",
          matches: true,
          review: true,
          edited: !!data.text,
          original: "old",
          source: "new",
          response: { summary: { error: 0, warning: 0 }, findings: [] },
        };
      if (data.op === "notes")
        result = {
          markdown: "# Release",
          source: "source",
          digest: "digest",
          count: 4,
          merged: true,
          repository: projects[0].repo,
          range: ["v1.0.0", "v2.0.0"],
          rangeVerified: true,
        };
      if (data.op === "ledger")
        result = {
          checked: true,
          events: 8,
          duplicates: 4,
          total: 4,
          projects: { "DEMO-01": 4 },
          dimensions: { module: 1, spec: 4, contributor: 2 },
          audit: {
            dimensions: Object.fromEntries(
              ["module", "spec", "project", "contributor"].map((k) => [k, { groups: 1, total: 4 }]),
            ),
          },
        };
      assert.ok(result);
      return {
        ok: true,
        id: p.id,
        sha: data.sha,
        checked: Date.now(),
        revision: expired ? 11 : data.revision,
        result,
      };
    };
    await page.route("**/*", async (route) => {
      try {
        const request = route.request(),
          u = new URL(request.url());
        assert.equal(u.origin, "http://127.0.0.1:17999");
        if (u.pathname === "/api/delivery")
          return await route.fulfill({ json: respond(request.postDataJSON()) });
        const key = u.pathname.slice(1) || "index.html";
        assert.ok(["index.html", "delivery.css", "delivery.js"].includes(key));
        return await route.fulfill({ path: path.join(__dirname, "..", "ui", "delivery", key) });
      } catch (e) {
        outside.push(e.message);
        return route.abort();
      }
    });
    const click = (name) => page.getByRole("button", { name, exact: true }).click();
    const text = (value) =>
      page.getByText(value, { exact: false }).first().waitFor({ state: "visible" });
    const pick = (id) => page.locator('[data-project="DEMO-0' + id + '"] button.pick').click();
    await page.goto("http://127.0.0.1:17999/");
    for (let i = 1; i <= 5; i++) {
      await pick(i);
      await click("查看需求");
      await text("Human 已确认");
      assert.equal(await page.locator(".proposal svg").count(), 0);
      assert.equal(await page.getByText("复制需求草稿").count(), 0);
      await click("查看交付记录");
      await text("交付记录");
      await click("操作应用");
      if (i === 1) {
        await click("核对本次发布");
        await text("本次发布与实例一致");
        await click("对照上个版本");
        await text("上个版本与实例不同");
        expired = true;
        await click("对照上个版本");
        await text("版本已变化");
        expired = false;
      } else if (i === 2) {
        await click("打开临时清单");
        await page.getByLabel("新任务标题").fill("草稿在这里");
        await click("已完成 0");
        await text("已核对三类计数");
        assert.equal(await page.getByLabel("新任务标题").inputValue(), "草稿在这里");
      } else if (i === 3) {
        await click("读取并检查交付 PR");
        await text("已核对 PR 文档");
        await page.getByLabel("Markdown 正文").fill("# 修订");
        await click("检查当前内容");
        await text("本地修订 · 未提交");
      } else if (i === 4) {
        await click("生成并比对");
        await text("已逐字核对");
        await text("v1.0.0..v2.0.0");
      } else {
        await click("重复输入两次");
        await text("四维审计报告与原账本一致");
        const [file] = await Promise.all([page.waitForEvent("download"), click("下载汇总报告")]);
        assert.equal(file.suggestedFilename(), "ledger-audit.json");
        await file.delete();
      }
      await page.setViewportSize({ width: 360, height: 776 });
      assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
      await page.setViewportSize({ width: 1360, height: 900 });
    }
    for (const p of projects) {
      p.newTask.active = p.base;
      p.newTask.state = "rolled_back";
      p.newTask.revision++;
    }
    await page.reload();
    await pick(1);
    await text("当前已回退");
    assert.equal(await page.getByText("核对本次发布").count(), 0);
    assert.equal(await page.getByText("运行 4 项检查").count(), 1);
    assert.deepEqual(errors, []);
    assert.deepEqual(outside, []);
    console.log(
      "Offline rendering only, tested five views, stale response, rollback and " +
        ops.length +
        " intercepted actions.",
    );
  } finally {
    await browser.close();
  }
}
run().catch((e) => {
  console.error(e);
  process.exitCode = 1;
});
