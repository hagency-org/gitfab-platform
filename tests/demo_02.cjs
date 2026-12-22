"use strict";
const assert = require("node:assert/strict");

module.exports = async function check(page, capture = async () => {}, openSecond = null) {
  const input = page.locator("#task-title"),
    rows = page.locator("#task-list .task-row");
  const msg = page.locator("#response"),
    submit = page.locator("#add-task");
  for (const [str, error] of [
    ["   ", "请输入任务标题"],
    ["中".repeat(201), "不能超过 200"],
  ]) {
    await input.fill(str);
    await submit.click();
    assert.ok((await page.locator("#task-error").innerText()).includes(error));
    assert.equal(await rows.count(), 0);
  }
  const value = "核对发布版本";
  const ime = await page.context().newCDPSession(page);
  await input.fill("");
  await input.focus();
  await page.evaluate(() => {
    window.compositionEvents = [];
    const field = document.querySelector("#task-title");
    for (const kind of ["compositionstart", "compositionend"])
      field.addEventListener(kind, () => window.compositionEvents.push(kind));
  });
  await ime.send("Input.imeSetComposition", {
    text: "heduifabubanben",
    selectionStart: 15,
    selectionEnd: 15,
  });
  await ime.send("Input.insertText", { text: value });
  await ime.detach();
  assert.equal(await input.inputValue(), value);
  assert.deepEqual(await page.evaluate(() => window.compositionEvents), [
    "compositionstart",
    "compositionend",
  ]);
  await input.press("Enter");
  await msg.filter({ hasText: "201" }).waitFor();
  assert.equal(await rows.count(), 1);
  assert.equal(await rows.locator('[data-op="get"]').innerText(), value);
  await rows.locator('[data-op="get"]').click();
  await page.waitForSelector("#detail:not([hidden])");
  assert.ok((await page.innerText("#detail")).includes(value));
  await capture("tasks");
  let isolation = false;
  if (openSecond) {
    const other = await openSecond();
    try {
      await other.fill("#task-title", "另一份清单");
      await other.click("#add-task");
      await other.locator("#response").filter({ hasText: "201" }).waitFor();
      await page.click("#reload-list");
      await msg.filter({ hasText: "已更新" }).waitFor();
      assert.equal(await rows.count(), 1);
      assert.equal(await rows.locator('[data-op="get"]').innerText(), value);
      assert.equal(await other.locator('[data-op="get"]').innerText(), "另一份清单");
      other.once("dialog", (d) => d.accept());
      await other.click("#reset-list");
      await other.locator("#response").filter({ hasText: "已准备空清单" }).waitFor();
      assert.equal(await other.locator(".task-row").count(), 0);
      const closed = other.waitForResponse((r) => r.url().endsWith("/api/samples"));
      await other.click("#account");
      assert.equal((await closed).status(), 200);
      assert.ok((await (await closed).json()).result.closed);
      isolation = true;
    } finally {
      await other.close();
    }
  }
  for (let i = 0; i < 2; i++) {
    const tx = page.waitForResponse((r) => r.url().endsWith("/api/samples"));
    await rows.locator('[data-op="complete"]').click();
    assert.equal((await tx).status(), 200);
    await msg.filter({ hasText: "HTTP 200" }).waitFor();
    assert.equal(await rows.count(), 1);
    assert.match(await page.locator("#done-count").innerText(), /1 \/ 1/);
  }
  await rows.locator('[data-op="delete"]').click();
  await msg.filter({ hasText: "404" }).waitFor();
  assert.equal(await rows.count(), 0);
  return { composition: "Chromium CDP", created: 1, completed: 2, afterDelete: 404, isolation };
};
