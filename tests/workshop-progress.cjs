"use strict";
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const source = fs.readFileSync(path.join(__dirname, "../ui/delivery/shared.js"), "utf8");
const context = vm.createContext({crypto: {randomUUID: () => "test-tab"}});
vm.runInContext(source.slice(0, source.indexOf("function theme(")), context);
const projects = Array.from({length: 5}, (_, i) => ({
  id: "DEMO-0" + (i + 1), newTask: null, candidate: {state: "merged"}
}));
const board = {signature: "signed", projects};
const items = projects.map(({id}, n) => ({
  id, version: n + 1,
  stage: n % 2 ? "complete" : "awaiting_spec",
  status: n % 2 ? "已交付" : "等待确认",
}));
const response = {ok: true, live: {board: board.signature, items}};
const progress = (data = response, ms = 0, replay = false) =>
  context.workshopProgress(board, data, ms, replay);
assert.equal(progress().done, 2);
assert.equal(progress(response, 60000).done, 2);
assert.equal(progress(response, 0, true), null);
for (const ms of [-1, 60001, Infinity, NaN]) assert.equal(progress(response, ms), null);
for (const broken of [
  null, {ok: true}, {ok: true, live: null}, {...response, ok: false},
  {ok: true, live: {...response.live, board: "other"}},
]) assert.equal(progress(broken), null);
for (const wrong of [
  items.slice(1), [...items].reverse(), [items[1], ...items.slice(1)],
  [null, ...items.slice(1)], [{...items[0], version: -1}, ...items.slice(1)],
  [{...items[0], stage: "complete"}, ...items.slice(1)],
]) assert.equal(progress({ok: true, live: {...response.live, items: wrong}}), null);
const original = JSON.stringify(board);
items[1] = {...items[1], stage: "rolled_back", status: "已回退"};
assert.equal(progress().done, 1);
items[3] = {...items[3], stage: "reporting", status: "待回写"};
assert.equal(progress().done, 0);
assert.equal(JSON.stringify(board), original);
assert.equal(projects.filter((p) => p.newTask).length, 0);
console.log("OK: signed workspace, exact project set, expiry, replay, rollback, archive independence");
