"use strict";
const assert = require("node:assert/strict");
const source = require("node:fs").readFileSync(
  require("node:path").join(__dirname, "../ui/delivery/delivery.js"),
  "utf8",
);
const start = source.indexOf("function accessState(");
const end = source.indexOf("function showAccess(");
assert.ok(start >= 0 && end > start);
const state = require("node:vm").runInNewContext(source.slice(start, end) + "; accessState");
const now = 10_000_000;
const rooms = { common: 2, eligible: 2, candidates: 2, pairRooms: 1, assigned: 1 };
const reading = { at: now, rooms, production: true };
const shown = (d) => state({ ...reading, rooms: { ...rooms, ...d } }, now)[0];
assert.equal(shown({ common: 0 }), "待加入频道");
assert.equal(shown({ eligible: 0 }), "待核对频道");
assert.equal(shown({ candidates: 1, pairRooms: 0, assigned: 0 }), "待补齐 Agent");
assert.equal(shown({ assigned: 0 }), "待核对分工");
assert.equal(state({ ...reading, production: false }, now)[0], "待核对生产配置");
assert.equal(shown({}), "已核对分工");
const split = { ...reading, rooms: { ...rooms, candidates: 1, assigned: 0, pairRooms: 0 }, reviewRoute: { ready: true } };
assert.equal(state(split, now)[0], "已核对双频道分工");
assert.equal(state({ ...split, production: false }, now)[0], "待核对生产配置");
assert.equal(state({ ...reading, reviewRoute: { ready: false } }, now)[0], "待核对审查频道");
assert.equal(state({ ...split, rooms: { ...rooms, eligible: 1 } }, now)[0], "待核对审查频道");
assert.equal(state(null, now)[2], false);
for (const at of [now - 3600001, now + 300001, "not a timestamp", undefined]) {
  const result = state({ ...reading, at }, now);
  assert.equal(result[0], "需重新核对");
  assert.equal(result[2], false);
}
const latest = require("node:vm").runInNewContext(source.slice(start, end) + "; latestAccess");
const archive = { signature: "original", access: reading };
const fresh = { ...reading, production: false, at: now + 100 };
const update = { board: "original", state: "verified", access: fresh };
assert.equal(latest(archive, undefined), reading);
assert.equal(latest(archive, update), fresh);
assert.equal(latest(archive, { ...update, state: "unavailable" }), null);
assert.equal(latest(archive, { ...update, board: "other" }), null);
assert.equal(latest(archive, null), null);
assert.equal(state(latest(archive, update), now + 3600101)[2], false);
assert.equal(archive.access, reading);
