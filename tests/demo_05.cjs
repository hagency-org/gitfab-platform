"use strict";
const assert = require("node:assert/strict");
module.exports = async function check(page, capture = async () => {}) {
  const ledger = page.locator("#ledger");
  async function select(name) {
    const reply = page.waitForResponse((r) => r.url().endsWith("/api/samples"));
    await page.click(`[data-case="${name}"]`);
    const r = await reply;
    assert.ok(r.ok());
    const body = (await r.json()).result;
    assert.deepEqual(Object.keys(body), [name]);
    await ledger.locator("section").first().waitFor();
    return body[name];
  }
  for (const sample of ["valid", "duplicate"]) {
    const res = await select(sample);
    assert.equal(res.ok, true);
    assert.equal(res.events, sample === "valid" ? 4 : 5);
    assert.ok((await ledger.innerText()).includes("共读取 " + res.events + " 条记录"));
    assert.deepEqual(await ledger.locator("[data-stat]").allTextContents(), [
      "13",
      "4",
      sample === "valid" ? "0" : "1",
    ]);
    assert.match(await ledger.innerText(), /验签通过/);
    for (const field of ["by_project", "by_spec", "by_module", "by_contributor"]) {
      const amounts = await ledger
        .locator(`[data-group="${field}"] .measure`)
        .evaluateAll((rows) =>
          rows.map((row) => [
            row.querySelector("code").textContent,
            Number(row.querySelector("b").textContent),
          ]),
        );
      assert.deepEqual(Object.fromEntries(amounts), res[field]);
      assert.equal(
        amounts.reduce((sum, [, n]) => sum + n, 0),
        13,
      );
    }
    if (sample === "duplicate") await capture("ledger");
  }
  for (const [sample, explanation] of [
    ["conflict", /m2.*2、5 行/],
    ["tampered", /第 1 行.*bad_signature/],
    ["float", /第 2 行.*non_integer/],
  ]) {
    assert.equal((await select(sample)).ok, false);
    assert.match(await ledger.innerText(), explanation);
    assert.match(await ledger.innerText(), /已拒绝/);
    assert.doesNotMatch(await ledger.innerText(), /验签通过/);
    assert.equal(await ledger.locator("[data-stat], [data-group]").count(), 0);
  }
  await capture("rejected");
  return {
    events: 4,
    total: 13,
    groups: 4,
    duplicates: 1,
    rejected: ["conflict", "tampered", "float"],
  };
};
