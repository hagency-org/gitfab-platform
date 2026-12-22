"use strict";
const assert = require("node:assert/strict");

module.exports = async function check(page, capture = async () => {}) {
  const doc = page.locator("#markdown"),
    go = page.locator("#check-markdown"),
    issues = page.locator("#issues");
  await page.click('[data-input="combined"]');
  await page.waitForFunction(() => !!document.querySelector("#markdown").value);
  await go.click();
  await page.waitForSelector(".diagnosis");
  const errors = await page.locator("#totals .pill").allTextContents();
  assert.deepEqual(errors, ["3 个错误", "1 个警告"]);
  const lines = await page
    .locator(".diagnosis")
    .evaluateAll((rows) => rows.map((row) => Number(row.dataset.line)));
  assert.deepEqual(lines, [1, 1, 5, 7]);
  await capture("markdown");
  const original = await doc.inputValue();
  for (const n of new Set(lines)) {
    await page.click(`[data-line="${n}"]`);
    const position = await doc.evaluate((el) => [
      el.selectionStart,
      el.value.slice(el.selectionStart, el.selectionEnd),
      document.activeElement === el,
    ]);
    const rows = original.split("\n");
    assert.deepEqual(position, [
      rows.slice(0, n - 1).reduce((s, r) => s + r.length + 1, 0),
      rows[n - 1],
      true,
    ]);
  }
  await page.click('[data-input="clean"]');
  await page.waitForFunction(
    (before) => document.querySelector("#markdown").value !== before,
    original,
  );
  await go.click();
  await issues.locator(".positive").waitFor();
  await doc.fill("# 有效标题");
  await go.click();
  await issues.locator(".positive").waitFor();
  assert.deepEqual(await page.locator("#totals .pill").allTextContents(), ["0 个错误", "0 个警告"]);
  const long = "中".repeat(2731);
  await doc.fill(long);
  assert.equal(await doc.inputValue(), long);
  assert.ok(await go.isDisabled());
  assert.match(await issues.innerText(), /超过 8 KiB/);
  assert.equal(await page.locator("#totals").innerText(), "");
  const plain = "# 有效标题\n\n<em id='plain-data'>只是原文</em>";
  await doc.fill(plain);
  await go.click();
  await issues.locator(".positive").waitFor();
  assert.equal(await page.locator("#plain-data").count(), 0);
  await page.route("**/api/samples", (r) => r.abort("connectionfailed"), { times: 1 });
  await go.click();
  await page.waitForSelector("#issues.error");
  assert.equal(await doc.inputValue(), plain);
  assert.equal(await page.locator("#totals").innerText(), "");
  assert.match(await issues.innerText(), /连接/);
  await go.click();
  await issues.locator(".positive").waitFor();
  return {
    lines,
    errors: 3,
    warnings: 1,
    afterEdit: [0, 0],
    limitBytes: 8192,
    offline: "single-tab request aborted and live recovery",
  };
};
