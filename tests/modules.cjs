"use strict";
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");
const { runInNewContext } = require("node:vm");
const input = JSON.parse(readFileSync(0, "utf8"));
const code = (name) => readFileSync(join(__dirname, "..", "ui", name), "utf8");
const app = code("app.js");
const declaration = (a, b) =>
  app.slice(app.indexOf(a), app.indexOf(b, app.indexOf(a)));
const render = runInNewContext(
  [
    declaration("const esc =", "const icons"),
    declaration("const tag =", "\n"),
    declaration("const kv =", "\n"),
    code("modules.js"),
    "moduleDetails",
  ].join("\n"),
);
const { run, view } = input;
const rows = render(run, view);
assert.equal((rows.match(/class="module-row"/g) || []).length, 5);
for (const m of run.module_plan.items) {
  assert.ok(rows.includes(m.capability) && rows.includes(m.test));
}
assert.ok(rows.includes("依赖 01、02") && rows.includes("完成 3 / 5"));
for (const id of view.ids) assert.ok(rows.includes(id));
for (const compact of [true, false]) {
  assert.match(render(run, { ...view, held: true }, compact), /已暂停本任务/);
  assert.doesNotMatch(render(run, { ...view, held: true, history: true }, compact), /已暂停本任务/);
}
const history = render(run, { ...view, history: true });
assert.ok(!view.ids.some((id) => history.includes(id)));
const compact = render(run, view, true);
assert.ok(
  compact.includes("审查中") && !compact.includes('class="module-row"'),
);
const reject = (content) =>
  assert.ok(content.includes("未通过核对") && !content.includes("module-row"));
reject(render({ ...run, round: 1 }, view));
reject(render({ ...run, spec: { ...run.spec, digest: "wrong" } }, view));
reject(render(run, { ...view, verified: false }));
assert.equal(render({ ...run, module_plan: null }, view), "");
run.module_plan.items[0].route = "<img src=x onerror=secret()>";
view.cards[0].status = "<script>alert(0)</script>";
const safe = render(run, view);
assert.ok(!safe.includes("<img") && !safe.includes("<script>"));
assert.ok(safe.includes("&lt;img"));
assert.ok(!render(run, view, true).includes("<script>"));
