"use strict";
// Dedicated loopback test harness, never loaded by the application.
const target = document.querySelector("iframe");
const label = document.querySelector("h1");
const widths = [1920, 1366, 1024, 768, 390, 320];
const heights = { 1920: 1080, 1366: 768, 1024: 768, 768: 1024, 390: 844, 320: 640 };
const result = {
  errors: 0,
  sizes: [],
  projects: [],
  channels: 0,
  curves: [],
  sources: [],
  phase: "load",
};
const watch = (w) => {
  w.addEventListener("error", () => result.errors++);
  w.addEventListener("unhandledrejection", () => result.errors++);
};
watch(window);
function check(value) {
  if (!value) throw Error("check failed");
  return value;
}
const wait = (t) => new Promise((r) => setTimeout(r, t));
async function page(path, ready) {
  label.textContent = path === "/" ? "正在复核项目交付页" : "正在复核运营大屏";
  const loaded = new Promise((resolve) => target.addEventListener("load", resolve, { once: true }));
  target.setAttribute("width", String(widths[0]));
  target.src = path === "/" ? "./" : path;
  await loaded;
  const d = target.contentDocument;
  watch(target.contentWindow);
  for (let i = 0; i < 100 && !ready(d); i++) await wait(50);
  check(ready(d));
  return d;
}
function size(d, name, expected) {
  const view = d.documentElement;
  const height = heights[expected];
  result.sizes.push([name, expected, view.clientWidth, view.scrollWidth, height, view.clientHeight]);
  check(view.clientHeight <= height && height - view.clientHeight <= 24);
  check(Math.abs(expected - view.clientWidth) <= 24 && view.scrollWidth <= view.clientWidth + 2);
}
async function viewport(d, width) {
  target.setAttribute("width", String(width));
  target.setAttribute("height", String(heights[width]));
  await wait(60);
  await d.fonts.ready;
}
async function delivery() {
  const d = await page("/", (d) => d.querySelectorAll(".project .signal.good").length === 5);
  result.phase = "roles";
  d.querySelector("#access summary").click();
  check(d.querySelector("#access").open && d.querySelector("#members code"));
  check(d.querySelector("#nextStep").textContent.length);
  result.channels = 1;
  for (const w of widths) {
    await viewport(d, w);
    size(d, "access", w);
  }
  d.querySelector("#access summary").click();
  result.phase = "projects";
  for (const row of d.querySelectorAll(".project")) {
    row.querySelector(".pick").click();
    const id = row.dataset.project;
    check(d.querySelector("#index").textContent === id.slice(-2));
    for (const pane of ["app", "proof", "spec"]) {
      const button = check(d.querySelector('[data-pane="' + pane + '"]'));
      button.click();
      check(
        button.getAttribute("aria-pressed") === "true" &&
          d.querySelector("#detail").childElementCount,
      );
      for (const w of widths) {
        await viewport(d, w);
        size(d, id + "-" + pane, w);
      }
      result.projects.push(id + "-" + pane);
    }
  }
}
async function insights() {
  result.phase = "insights";
  const d = await page("/insights", (d) => d.querySelector(".source-panel"));
  check(!d.querySelector(".stale,.missing"));
  for (const el of d.querySelectorAll(".source-panel")) {
    result.sources.push(el.dataset.source);
    for (const b of el.querySelectorAll("button[data-key]")) {
      result.phase = "curves";
      const metric = b.dataset.key;
      const button = check(el.querySelector('button[data-key="' + metric + '"]'));
      button.click();
      const slider = check(el.querySelector('[role="slider"]'));
      for (const [key, attr] of [
        ["Home", "min"],
        ["End", "max"],
      ]) {
        slider.dispatchEvent(
          new target.contentWindow.KeyboardEvent("keydown", { key, cancelable: true }),
        );
        check(slider.getAttribute("aria-valuenow") === slider.getAttribute("aria-value" + attr));
      }
      result.curves.push(el.dataset.source + "/" + metric);
    }
  }
  result.phase = "layout";
  for (const w of widths) {
    await viewport(d, w);
    size(d, "insights", w);
  }
}
async function start() {
  try {
    await delivery();
    await insights();
    result.phase = "complete";
  } catch {
    result.errors++;
  }
  const res = await fetch("/result", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(result),
  });
  const ok = res.ok && (await res.json()).ok;
  target.remove();
  label.textContent = ok ? "交付与运营大屏复核通过" : "未通过，请查看本机复核记录";
  document.querySelector("p").textContent = ok
    ? "本次只读取临时快照。测试结束，可以关闭此页。"
    : "未修改任何业务数据。";
}
start();
