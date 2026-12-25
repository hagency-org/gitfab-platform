// Assertions for a real published board. This module also runs without Playwright in CI.
"use strict";
const assert = require("node:assert/strict");
const hash = /^sha256:[0-9a-f]{64}$/;
const hosts = { github: "github.com", gitcode: "gitcode.com", gitee: "gitee.com" };
const keys = ["stars", "forks", "issues", "prs", "contributors", "commits"];

function decode(html, expected) {
  const packed = html.match(/<template id="gitfab-program">([A-Za-z0-9+/=]+)<\/template>/);
  assert(packed, "missing publication");
  const { spec } = JSON.parse(Buffer.from(packed[1], "base64").toString());
  assert.match(spec.digest, hash);
  if (expected !== null) assert.equal(spec.digest, expected);
  return spec;
}

function canRead(url, spec, method, target, body) {
  if (!spec) return method === "GET" && target === url.href && body === null;
  // Match the actual wire encoding. Duplicate keys and extra parameters must not get through.
  return (
    method === "POST" &&
    target === url.origin + "/api/insights" &&
    body === JSON.stringify({ op: "read", version: spec.digest })
  );
}

function checkRows({ plan }, data) {
  assert.match(data.digest, hash);
  assert(Number.isSafeInteger(data.now));
  assert.equal(data.freshness, 3600);
  assert(Number.isInteger(data.interval) && data.interval >= 60 && data.interval <= 1800);
  assert(Number.isInteger(plan.threshold) && plan.threshold >= 1 && plan.threshold <= 365);
  assert([7, 14, 30, 90].includes(plan.window));
  assert(plan.fields.length && plan.fields.every((key) => keys.includes(key)));
  assert.equal(new Set(plan.fields).size, plan.fields.length);
  assert(plan.sources.length && plan.sources.length <= 12);
  assert.equal(new Set(plan.sources.map((s) => s.id)).size, plan.sources.length);
  assert.deepEqual(
    data.items.map((r) => r.source),
    plan.sources,
  );
  return data.items.map(({ source, metrics, reason, state, attempt, idle }) => {
    assert(Object.hasOwn(hosts, source.host));
    assert(
      reason === null ||
        ["access", "missing", "rate", "unconfirmed", "server", "transport"].includes(reason),
    );
    assert(Number.isSafeInteger(attempt) && attempt <= data.now + 300 && attempt > 0);
    let expected = "missing",
      days = null,
      age = null;
    const values = {};
    if (metrics !== null) {
      const { latest, success } = metrics;
      assert(Number.isSafeInteger(success) && success > 0 && success <= attempt);
      if (!reason) assert.equal(success, attempt);
      age = data.now - success;
      if (reason || age > data.freshness) expected = "stale";
      else if (latest === null) expected = "empty";
      else {
        assert(Number.isSafeInteger(latest) && latest >= 0 && latest <= success + 300);
        days = Math.floor(Math.max(0, data.now - latest) / 86400);
        expected = days >= plan.threshold ? "stalled" : "active";
      }
      for (const k of plan.fields) {
        assert(Number.isSafeInteger(metrics[k]) && metrics[k] >= 0);
        values[k] = metrics[k];
      }
    } else assert(reason);
    assert.equal(state, expected, source.id);
    assert.equal(idle, days, source.id);
    return {
      source,
      state,
      reason,
      attempt,
      idle,
      age,
      values,
      fresh: !["stale", "missing"].includes(expected),
      success: metrics?.success ?? null,
      latest: metrics?.latest ?? null,
      sha: metrics?.sha ?? null,
    };
  });
}

async function inspectCards(page, rows, plan) {
  const cards = page.locator("#report .source-panel");
  assert.equal(await cards.count(), rows.length);
  const labels = {
    active: "正常",
    stalled: "停滞预警",
    stale: "待更新",
    missing: "采集失败",
    empty: "空仓库",
  };
  for (const [i, row] of rows.entries()) {
    const { source: s, state, values } = row;
    const card = cards.nth(i);
    assert.equal(await card.getAttribute("data-source"), s.id);
    assert.equal(await card.locator("h3").textContent(), s.name);
    assert.equal(
      await card.locator("a.project-link").getAttribute("href"),
      "https://" + hosts[s.host] + "/" + s.repo,
    );
    assert.equal(await card.locator(".health").textContent(), labels[state]);
    assert.equal(await card.locator(".alert").count(), Number(state === "stalled"));
    if (state === "stalled")
      assert((await card.locator(".alert").innerText()).includes(row.idle + " 天"));
    if (row.reason === "rate")
      assert.match(await card.locator(".caution").innerText(), /达到采集限额/);
    const buttons = card.locator("button.stat");
    const displayed = await buttons.evaluateAll((els) =>
      els.map((e) => [e.dataset.key, e.querySelector("strong").textContent]),
    );
    const expected = Object.entries(values).map(([key, n]) => [key, n.toLocaleString("zh-CN")]);
    assert.deepEqual(displayed, expected, s.id);
    for (let j = 0; j < expected.length; j++) {
      await buttons.nth(j).click();
      assert.equal(await buttons.nth(j).getAttribute("aria-pressed"), "true");
      const slider = card.getByRole("slider");
      for (const [key, n] of [
        ["Home", 1],
        ["End", plan.window],
      ]) {
        await slider.press(key);
        assert.equal(await slider.getAttribute("aria-valuenow"), String(n));
      }
    }
  }
}
module.exports = { canRead, checkRows, decode, inspectCards };
