"use strict";
const assert = require("node:assert/strict");

module.exports = async function check(page, capture = async () => {}) {
  const current = page.locator("#deliveries");
  const id = await current.inputValue();
  const actual = await page.evaluate(
    async (id) => (await fetch("/api/runtime?run=" + encodeURIComponent(id))).json(),
    id,
  );
  assert.equal(actual.project, "DEMO-01");
  assert.equal(actual.active.matches, true);
  assert.match(actual.expected.sha, /^[a-f0-9]{40}$/);
  for (const field of ["tag", "sha"]) {
    for (const source of ["receipt", "current"]) {
      const value = await page
        .locator(`[data-source="${source}"][data-field="${field}"]`)
        .innerText();
      assert.equal(value, actual.expected[field]);
    }
  }
  await page.click("#test-api");
  await page.locator("#api-results .pill").last().waitFor();
  assert.deepEqual(await page.locator("#api-results .pill").allTextContents(), [
    "200",
    "200",
    "404",
    "405",
  ]);
  await capture("health");
  // A direct link must stay on the chosen delivery, including a superseded release.
  let mismatch = false;
  for (const old of await current
    .locator("option")
    .evaluateAll((items) => items.map((row) => row.value))) {
    if (old === id) continue;
    await current.selectOption(old);
    await page.waitForURL((url) => url.searchParams.get("run") === old);
    await page.waitForSelector(".status-hero");
    assert.equal(await current.inputValue(), old);
    const expected = await page.locator('[data-source="receipt"][data-field="sha"]').innerText();
    const tag = await page.locator('[data-source="receipt"][data-field="tag"]').innerText();
    if (expected !== actual.active.sha || tag !== actual.active.tag) {
      assert.equal(await page.locator("#connect").innerText(), "版本不符");
      assert.equal(
        await page.locator('[data-source="current"][data-field="sha"]').innerText(),
        actual.active.sha,
      );
      assert.ok(await page.isDisabled("#test-api"));
      assert.ok(await page.isVisible("#notice"));
      await capture("mismatch");
      mismatch = true;
      break;
    }
  }
  if ((await current.inputValue()) !== id) {
    await current.selectOption(id);
    await page.waitForURL((url) => url.searchParams.get("run") === id);
    await page.waitForSelector(".status-hero.healthy");
  }
  // Feed an unavailable probe to this tab only. Never stop the shared deployment.
  await page.route(
    "**/api/runtime?*",
    async (route) => {
      const response = await route.fetch();
      await route.fulfill({ response, json: { ...(await response.json()), active: null } });
    },
    { times: 1 },
  );
  await page.click("#refresh");
  await page.waitForSelector(".status-hero.offline");
  assert.equal(await page.locator("#connect").innerText(), "服务不可用");
  assert.ok(await page.isDisabled("#test-api"));
  await page.click("#refresh");
  await page.waitForSelector(".status-hero.healthy");
  assert.ok(await page.isEnabled("#test-api"));
  return {
    run: id,
    tag: actual.expected.tag,
    sha: actual.expected.sha,
    mismatch,
    api: [200, 200, 404, 405],
    offline: "single-tab response override and live recovery",
  };
};
