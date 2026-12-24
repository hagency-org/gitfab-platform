"use strict";
const assert = require("node:assert/strict");
const test = require("node:test");
const { canRead, checkRows, decode } = require("./published.cjs");

const now = 1780000000;
const digest = "sha256:" + "d".repeat(64);
const url = new URL("http://127.0.0.1:17912/published");
const endpoint = url.origin + "/api/insights";
const sources = ["github", "gitcode", "gitee"].map((host) => ({
  id: host,
  host,
  repo: "owner/repo",
  name: "Example",
}));
const spec = { digest, plan: { sources, threshold: 7, window: 30, fields: ["stars"] } };
function fixture() {
  const items = sources.map((source, i) => ({
    source,
    state: ["active", "stalled", "stale"][i],
    idle: [0, 7, null][i],
    reason: i === 2 ? "rate" : null,
    attempt: now - 30,
    metrics: { latest: now - i * 7 * 86400, success: now - 30, stars: 0 },
  }));
  return { now, items, interval: 1500, freshness: 3600, digest: "sha256:" + "b".repeat(64) };
}

test("only the requested page and its version-bound read can reach the portal", () => {
  const read = JSON.stringify({ op: "read", version: digest });
  assert(canRead(url, null, "GET", url.href, null));
  assert(canRead(url, spec, "POST", endpoint, read));
  assert(!canRead(url, null, "POST", endpoint, read));
  assert(!canRead(url, spec, "GET", url.origin + "/insights", null));
  assert(!canRead(url, spec, "POST", endpoint + "?target=other", read));
  assert(!canRead(url, spec, "POST", "https://example.org/api/insights", read));
  for (const body of [
    null,
    "{",
    read.replace("read", "publish"),
    read.replace("ddd", "aaa"),
    '{"op":"publish",' + read.slice(1),
    read.slice(0, -1) + ',"draft":true}',
  ]) {
    assert(!canRead(url, spec, "POST", endpoint, body));
  }
});

test("bind to the requested version and reject missing publication payloads", () => {
  const raw = Buffer.from(JSON.stringify({ spec })).toString("base64");
  const html = '<template id="gitfab-program">' + raw + "</template>";
  assert.deepEqual(decode(html, digest), spec);
  assert.throws(() => decode(html, digest.replace("ddd", "abc")));
  assert.throws(() => decode("<main></main>", null));
});

test("compute idle days and data age separately, even on a newly failed refresh", () => {
  const d = fixture();
  assert.deepEqual(
    checkRows(spec, d).map((r) => r.fresh),
    [true, true, false],
  );
  d.items[1].metrics.success = d.items[1].attempt = now - 3600;
  assert(checkRows(spec, d)[1].fresh);
  d.items[1].metrics.success--;
  d.items[1].attempt--;
  assert.throws(() => checkRows(spec, d));
  Object.assign(d.items[1], { state: "stale", idle: null });
  assert(!checkRows(spec, d)[1].fresh);
  Object.assign(d.items[2], { state: "stalled", idle: 14 });
  assert.throws(() => checkRows(spec, d));
});

test("missing and empty are distinct, reordered rows or missing metrics fail", () => {
  const d = fixture();
  Object.assign(d.items[0], { metrics: null, state: "missing", reason: "access", idle: null });
  Object.assign(d.items[1], { state: "empty", idle: null });
  d.items[1].metrics.latest = null;
  assert.deepEqual(
    checkRows(spec, d).map((r) => r.fresh),
    [false, true, false],
  );
  for (const f of [
    (x) => x.items.pop(),
    (x) => x.items.reverse(),
    (x) => delete x.items[1].metrics.stars,
    (x) => {
      x.items[1].idle = 0;
    },
    (x) => {
      x.items[1].state = "stalled";
    },
    (x) => {
      x.freshness = 7200;
    },
    (x) => {
      x.items[1].reason = "not verified";
    },
    (x) => delete x.items[0].metrics,
    (x) => {
      x.items[2].metrics.success = x.items[2].attempt + 1;
    },
  ]) {
    const invalid = structuredClone(d);
    f(invalid);
    assert.throws(() => checkRows(spec, invalid));
  }
});
