"use strict";
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const { createHash } = require("node:crypto");
const path = require("node:path");

module.exports = async function check(page, capture = async () => {}) {
  const expected = readFileSync(path.join(__dirname, "../acceptance/fixtures/DEMO-04/expected.md"));
  const sha = createHash("sha256").update(expected).digest("hex");
  await page.click("#load-changes");
  await page.waitForSelector("#entries li");
  assert.equal(await page.locator("#entries li").count(), 10);
  for (let i = 0; i < 2; i++) {
    const req = page.waitForResponse((r) => r.url().endsWith("/api/samples"));
    await page.click("#generate");
    assert.ok((await req).ok());
    await page.waitForSelector("#output:not([hidden])");
    assert.equal(await page.innerText("#digest"), sha);
    assert.match(await page.innerText("#release-status"), /去重后 9 条/);
    assert.deepEqual(await page.locator("#preview h4").allTextContents(), [
      "Features",
      "Fixes",
      "Documentation",
      "Other",
      "Contributors",
    ]);
    assert.equal(await page.textContent("#raw"), expected.toString());
    const download = page.waitForEvent("download");
    await page.click("#download");
    const file = await download;
    assert.equal(file.suggestedFilename(), "release-v1.0.0.md");
    assert.deepEqual(readFileSync(await file.path()), expected);
    await file.delete();
  }
  // Capture the API payload in this tab without overwriting the user's OS clipboard.
  await page.evaluate(() =>
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: {
        writeText: async (value) => {
          window.copied = value;
        },
      },
    }),
  );
  await page.click("#copy");
  assert.equal(await page.evaluate(() => window.copied), expected.toString());
  await capture("release");
  await page.route(
    "**/api/samples",
    async (route) => {
      const response = await route.fetch();
      const data = await response.json();
      data.result.body = data.result.body.trimEnd();
      await route.fulfill({ response, json: data });
    },
    { times: 1 },
  );
  await page.click("#generate");
  await page.waitForSelector("#release-status .error");
  assert.match(await page.innerText("#release-status"), /摘要不一致/);
  assert.ok(
    (await page.isDisabled("#download")) &&
      (await page.isDisabled("#copy")) &&
      (await page.isHidden("#output")),
  );
  return {
    raw: 10,
    unique: 9,
    sha256: sha,
    downloads: 2,
    copy: "in-page capture",
    digestError: "single-tab trailing newline removed",
  };
};
