// Run only against the loopback delivery portal. No operator login or live workflow writes.
"use strict";
const assert = require("node:assert/strict");
const fs = require("node:fs"),
  path = require("node:path");
const { createHash } = require("node:crypto");
const { chromium } = require("playwright-core");
const base = new URL(process.argv[2] || "http://127.0.0.1:17912/");
assert.ok(
  base.protocol === "http:" &&
    base.hostname === "127.0.0.1" &&
    base.port &&
    !base.username &&
    !base.password,
);
const saved = process.env.GITFAB_APP_PROOF;
const chrome =
  process.env.CHROME_BIN ||
  (process.platform === "darwin"
    ? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
    : "/usr/bin/google-chrome");
const sizes = [
  { width: 1440, height: 950 },
  { width: 1120, height: 768 },
  { width: 820, height: 1100 },
  { width: 390, height: 844 },
  { width: 320, height: 760 },
];
const rows = {},
  errors = [],
  outside = [];
async function start(browser, project) {
  const page = await browser.newPage({ viewport: sizes[0], colorScheme: "light", locale: "zh-CN" });
  page.setDefaultTimeout(25000);
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("request", (r) => {
    if (!r.url().startsWith(base.origin + "/")) outside.push(r.url().split(":")[0]);
  });
  page.on("console", (m) => {
    if (m.type() === "error") errors.push(m.text().slice(0, 130));
  });
  await page.goto(base.origin + "/#" + project);
  await page.waitForFunction(() => document.querySelectorAll(".project .signal.good").length === 5);
  assert.equal(await page.locator(".project").count(), 5);
  return page;
}
async function save(page, name) {
  if (saved) {
    fs.mkdirSync(saved, { recursive: true, mode: 0o700 });
    // Capture a single painted viewport. Some headless hosts repeat the first tile
    // when Chromium composites a tall full-page capture from multiple surfaces.
    const size = page.viewportSize();
    const offset = await page.evaluate(() => [scrollX, scrollY]);
    const height = await page.evaluate(() => document.documentElement.scrollHeight);
    try {
      await page.setViewportSize({ width: size.width, height: Math.max(size.height, height) });
      await page.evaluate(() => scrollTo(0, 0));
      await page.screenshot({ path: path.join(saved, name + ".png") });
    } finally {
      await page.setViewportSize(size);
      await page.evaluate(([x,y]) => scrollTo(x, y), offset);
    }
  }
}
async function fits(page) {
  const data = await page.evaluate(() => [document.documentElement.scrollWidth, innerWidth]);
  assert.ok(data[0] <= data[1] + 1, "horizontal overflow " + data);
}
const click = (page, text) => page.getByRole("button", { name: text, exact: true }).click();
const has = (page, label) =>
  page.locator(".result").getByText(label, { exact: false }).first().waitFor();
const use = (page, id) => page.locator('[data-project="' + id + '"] .pick').click();
async function main() {
  const browser = await chromium.launch({
    executablePath: chrome,
    headless: true,
    args: ["--no-proxy-server", "--disable-gpu"],
  });
  try {
    const p = await start(browser, "DEMO-01");
    rows.initialMs = await p.evaluate(() => Math.round(performance.now()));
    console.log("Ready", rows.initialMs + " ms");
    await save(p, "overview");
    if (process.argv.includes("--prepared")) {
      await p.locator("#timings summary").click();
      assert.equal(await p.locator("#timing-body article").count(), 5);
      assert.match(await p.locator("#timing-result").textContent(), /暂不计算/);
      const dl = p.waitForEvent("download");
      await click(p, "导出计时记录");
      const file = await dl;
      rows.timing = JSON.parse(fs.readFileSync(await file.path(), "utf8"));
      await file.delete();
      assert.equal(rows.timing.bounded, 0);
      assert.equal(rows.timing.accepted, 0);
      assert.equal(rows.timing.p95UpperMs, null);
      assert.ok(rows.timing.projects.length===5 && rows.timing.projects.every(x=>x.status==="pending"));
      await save(p, "timings");
      for (const size of sizes) {
        await p.setViewportSize(size);
        await fits(p);
      }
      await p.locator("#timings summary").click();
    }
    for (const size of sizes) {
      await p.setViewportSize(size);
      await fits(p);
    }
    await p.setViewportSize(sizes[0]);
    for (const id of ["DEMO-01", "DEMO-02", "DEMO-03", "DEMO-04", "DEMO-05"]) {
      await use(p, id);
      await click(p, "核验证据");
      assert.ok((await p.locator("#detail").textContent()).includes("已验签"));
      if (process.argv.includes("--prepared")) {
        const proof = await p.locator("#detail").textContent();
        assert.ok(proof.includes("拒绝无改动提交"));
        if (["DEMO-01", "DEMO-03"].includes(id)) {
          if (proof.includes("独立 Linux 节点")) {
            assert.match(proof, /GitCode 审查/);
            assert.match(proof, /GitCode 合入/);
            assert.doesNotMatch(proof, /delivery\.yml|运行 ID|原生 CI 通过/);
          } else {
            assert.ok(proof.includes("delivery.yml"));
            assert.equal(proof.includes("运行 ID"), proof.includes("原生 CI 通过"));
          }
        }
      }
      await click(p, "查看需求");
      if (process.argv.includes("--prepared")) {
        const wait = p.waitForEvent("download");
        await click(p, "下载 Spec 草稿");
        const file = await wait;
        const contents = fs.readFileSync(await file.path(), "utf8");
        await file.delete();
        assert.ok(file.suggestedFilename().startsWith(id + "-"));
        assert.ok(
          contents.startsWith("> 离线预览") &&
            contents.includes("待授权") &&
            contents.includes("## 验收"),
        );
        await p.getByText("展开完整 Spec 预览", { exact: true }).click();
        const body = await p.locator("details[open] pre").textContent();
        const hash = "sha256:" + createHash("sha256").update(body).digest("hex");
        assert.ok(contents.endsWith(body) && (await p.locator("#detail").textContent()).includes(hash));
        assert.ok(body.includes("# " + id + " · ") && body.includes("对照测试摘要"));
        (rows.previews ||= {})[id] = hash;
        if (id === "DEMO-01") await save(p, "draft");
        assert.equal(new URL(p.url()).hash, "#" + id + "/spec");
        const order = await p.locator("#detail pre.prose").last().textContent();
        const request = order.slice(order.indexOf(id) + id.length).trim();
        const bytes = Buffer.byteLength(request, "utf8");
        assert.ok(bytes > 0 && bytes <= 3000);
        assert.ok((await p.locator("#detail").textContent()).includes("正文 " + bytes + " / 3000 个 UTF-8 字节"));
        (rows.requestBytes ||= {})[id] = bytes;
        const cards = p.locator(".module-preview details");
        assert.equal(await cards.count(), 5);
        assert.match(await p.locator(".module-preview").textContent(), /尚未派工/);
        for (let m = 0; m < 5; m++) {
          const part = cards.nth(m);
          await part.locator("summary").click();
          assert.equal(await part.getAttribute("open"), "");
          const title = await part.locator("summary").textContent();
          assert.ok(title.includes(["强编码", "强编码", "强测试", "强审查", "发布与探活"][m]));
          if (m < 2) assert.ok(body.includes(await part.locator(".note").textContent()));
        }
        assert.match(await cards.nth(2).textContent(), /依赖 01、02/);
        (rows.modules ||= {})[id] = await cards.count();
        await p.getByText("展开完整 Spec 预览", { exact: true }).click();
        for (const size of sizes) {
          await p.setViewportSize(size);
          await fits(p);
        }
        await p.setViewportSize(sizes[0]);
        if (id === "DEMO-01") await save(p, "module-preview");
      }
      const draft = await p.locator("#detail pre").last().textContent();
      assert.ok(draft.startsWith("@") && draft.includes(" " + id + " ") && !draft.includes(" UI "));
      await click(p, "操作应用");
    }
    await use(p, "DEMO-01");
    await click(p, "运行 4 项检查");
    await has(p, "405 · method_not_allowed");
    await has(p, "404 · not_found");
    await save(p, "01");
    rows.inspect = true;
    await use(p, "DEMO-02");
    const other = await start(browser, "DEMO-02");
    for (const page of [p, other]) {
      await click(page, "打开临时清单");
      await has(page, "清单为空");
    }
    const title = "中文任务 <b>原样显示</b>";
    await p.locator("input").fill(title);
    await click(p, "添加");
    await has(p, "HTTP 201");
    assert.equal(await p.locator(".listitem b").count(), 0);
    await click(other, "刷新清单");
    await has(other, "清单为空");
    assert.equal(await other.locator(".listitem").count(), 0);
    await click(p, "查看");
    await has(p, "HTTP 200");
    await click(p, "完成");
    await p.locator(".done").waitFor();
    await click(p, "再次完成");
    await has(p, "HTTP 200");
    await save(p, "02");
    await click(p, "删除");
    await has(p, "删除后再次读取为 404");
    for (const page of [p, other]) {
      await click(page, "关闭副本");
      await has(page, "副本已关闭");
    }
    await other.close();
    rows.sessions = true;
    await use(p, "DEMO-03");
    await p.locator(".primary,.outline").filter({ hasText: "读取并检查 PR" }).click();
    await has(p, "CLI 与 HTTP 一致");
    await p.locator("textarea").fill("# 发布\n[空]()\n");
    await click(p, "检查当前内容");
    await has(p, "MD002");
    await click(p, "第 2 行");
    assert.equal(
      await p.locator("textarea").evaluate((e) => e.value.slice(e.selectionStart, e.selectionEnd)),
      "[空]()",
    );
    await save(p, "03");
    await p.locator("textarea").fill("# 发布\n[规格](specs/next.md)\n");
    await click(p, "检查当前内容");
    await has(p, "0 处错误");
    rows.markdown = true;
    await use(p, "DEMO-04");
    await click(p, "生成并比对");
    await has(p, "两次结果一致");
    const [download] = await Promise.all([p.waitForEvent("download"), click(p, "下载 Markdown")]);
    const digest =
      "sha256:" +
      createHash("sha256")
        .update(fs.readFileSync(await download.path()))
        .digest("hex");
    assert.ok((await p.locator(".result").textContent()).includes(digest));
    await save(p, "04");
    rows.notes = digest;
    await use(p, "DEMO-05");
    await click(p, "验签与复算");
    await has(p, "签名与四维汇总一致");
    const total = await p
      .locator(".result dl div")
      .filter({ hasText: "演练总量" })
      .locator("dd")
      .textContent();
    await click(p, "重复输入两次");
    await has(p, "签名与四维汇总一致");
    assert.equal(
      total,
      await p.locator(".result dl div").filter({ hasText: "演练总量" }).locator("dd").textContent(),
    );
    assert.match(await p.locator(".result").textContent(), /· [1-9]\d* 条重复/);
    await save(p, "05");
    await p.locator("#theme").click();
    await save(p, "dark");
    for (const kind of ["同 ID 冲突", "签名被篡改", "非整数"]) {
      await click(p, "测试拒绝 · " + kind);
      await has(p, "异常样本已被拒绝");
    }
    rows.accounting = { total, rejections: 3 };
    await p.setViewportSize(sizes[3]);
    await p.locator("#theme").click();
    await use(p, "DEMO-01");
    await save(p, "small");
    for (const i of [1, 2, 3, 4, 5]) {
      await use(p, "DEMO-0" + i);
      for (const panel of ["操作应用", "核验证据", "查看需求"]) {
        await click(p, panel);
        await fits(p);
      }
    }
    assert.deepEqual(errors, []);
    assert.deepEqual(outside, []);
    rows.browser = browser.version();
    rows.completed = new Date().toISOString();
    console.log(JSON.stringify(rows));
    if (saved) fs.writeFileSync(path.join(saved, "checks.json"), JSON.stringify(rows, null, 2));
  } finally {
    await browser.close();
  }
}
main().catch((e) => {
  console.error(e, errors);
  process.exitCode = 1;
});
