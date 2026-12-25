"use strict";
// Run the shipped pointer and accessibility handlers without a browser or credentials.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
let assignments = 0;
class Mock {
  constructor() {
    this.children = [];
    this.attrs = {};
  }
  setAttribute(k, v) {
    assignments++;
    this.attrs[k] = String(v);
  }
  append(...nodes) { this.children.push(...nodes); }
  replaceChildren(...nodes) { this.children = nodes; }
  getBoundingClientRect() { return { left: 20, width: 400 }; }
}
const document = {
  createElement: () => new Mock(),
  createElementNS: () => new Mock(),
  getElementById: () => null,
};
const sandbox = vm.createContext({ document });
vm.runInContext(fs.readFileSync(path.resolve(__dirname, "../ui/observatory/charts.js"), "utf8"), sandbox);
const root = new Mock();
sandbox.chart(root, "contributors", [
  { day: "2026-01-01", value: 1, new: 1 },
  { day: "2026-01-02", value: 4, new: 3 },
  { day: "2026-01-03", value: 4, new: 0 },
]);
const slider = root.children[1];
const index = () => slider.attrs["aria-valuenow"];
assert.equal(index(), "3");
slider.onpointermove({clientX: 201});
assert.equal(index(), "2");
assert.match(slider.attrs["aria-valuetext"], /新增 3/);
const before = assignments;
for (let i=0; i<20;i++) slider.onpointermove({clientX: 211+i});
assert.equal(assignments, before);
slider.onpointerdown({clientX: 15, pointerType: "touch"});
assert.equal(index(), "1");
slider.onpointerleave({pointerType: "touch"});
assert.equal(index(), "1");
for (const [key, value] of [["End", "3"], ["Home", "1"], ["ArrowRight", "2"]]) {
  let prevented = false;
  slider.onkeydown({key, preventDefault: () => { prevented = true; } });
  assert(prevented);
  assert.equal(index(), value);
}
slider.onpointerleave({pointerType: "mouse"});
assert.equal(index(), "3");
