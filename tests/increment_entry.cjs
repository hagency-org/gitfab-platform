"use strict";
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const { resolve } = require("node:path");
const { runInNewContext } = require("node:vm");
const source = readFileSync(resolve(__dirname, "../ui/agents.js"), "utf8");
const models = Array.from({ length: 5 }, (_, i) => {
  const id = "DEMO-0" + (i + 1);
  return {
    id,
    production: {
      proposal: "# " + id + " · 增量\n\n## 使用场景\n\n新需求 " + id + "\n\n## 验收操作\n\n待审",
    },
  };
});
for (const prod of [true, false]) {
  const model = {
    mode: prod ? "live" : "rehearsal",
    agents: {},
    coordinator: "@coord:example.org",
    orders: models.map(({ id }) => ({ id, goal: "旧提案" })),
    projects: prod ? models : models.map(({ id }) => ({ id })),
  };
  for (const { id } of models) {
    const state = { location: { href: "http://127.0.0.1/?order=" + id }, URL, model };
    const copied = runInNewContext(source + "\norderText(activeBrief());", state);
    assert.equal(
      copied,
      "@coord:example.org " + id + " " + (prod ? "请按项目提案实现以下需求。新需求 " + id : "UI 旧提案"),
    );
  }
}
