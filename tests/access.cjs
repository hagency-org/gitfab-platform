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
assert.equal(state(null, now)[2], false);
for (const at of [now - 3600001, now + 300001, "not a timestamp", undefined]) {
  const result = state({ ...reading, at }, now);
  assert.equal(result[0], "需重新核对");
  assert.equal(result[2], false);
}
