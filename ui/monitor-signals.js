"use strict";

// Keep runtime observations separate from workflow progress and deployment history.
const signalLabels = {
  dispatched: ["已派工，等待回报", "blue"],
  waiting: ["排队中", "amber"],
  processing: ["处理中", "blue"],
  delivery: ["回复投递中", "amber"],
  received: ["已收到回复", "green"],
  failed: ["执行失败", "red"],
  rejected: ["权限被拒", "red"],
  expired: ["请求过期", "red"],
  interrupted: ["结果未知", "red"],
};
const deviceLabels = {
  ready: "执行端已连接",
  offline: "执行端离线",
  not_running: "Agent 未启动",
  unassigned: "未分配设备",
};
function roleSignal(run, activity, role, now, replay) {
  if (run.mode === "rehearsal") return ["演练身份", ""];
  if (!run.order?.agents) return ["未绑定房间角色", ""];
  if (!activity?.verified) return ["记录未核实", "red"];
  const last = activity.records.filter((x) => x.role === role && x.revision <= run.version).at(-1);
  if (!last) return ["未收到回报", ""];
  const label = signalLabels[last.state] || ["状态未知", ""];
  const live =
    (run.stage === "executing" && role === "implementer") ||
    (run.stage === "reviewing" && role === "reviewer");
  if (live && last.revision !== run.version) return ["等待新派工", ""];
  if (["processing", "waiting", "delivery", "dispatched"].includes(last.state)) {
    if (!live || last.revision !== run.version) return ["上次 · " + label[0], ""];
    if (!replay && (!Number.isFinite(now) || now < last.at - 300000 || now - last.at > 45000))
      return ["等待新回报", "amber"];
  }
  return label;
}
function probeInfo(nodes) {
  const state = nodes?.state;
  if (state !== "recent")
    return {
      label:
        {
          replay: "回放不显示实时节点",
          stale: "节点回报已过期",
          invalid: "配置或回报不一致",
          unconfigured: "未启用跨机探测",
        }[state] || "尚无节点回报",
      worker: "未确认",
      runner: "未确认",
    };
  const tmux = (v) => (v ? "tmux $" + v.session + " · %" + v.pane : "未观测到 tmux");
  return {
    label: "最近探测",
    worker: "已连通",
    runner: nodes.linux ? "镜像已核对" : "探测未通过",
    workerInfo: tmux(nodes.worker),
    runnerInfo: nodes.linux ? tmux(nodes.linux.tmux) : "未取得可验证结果",
  };
}
function readableMs(ms) {
  if (!Number.isFinite(ms) || ms < 0) return "尚无记录";
  if (ms < 1000) return ms + " ms";
  if (ms < 60000) return (ms / 1000).toFixed(1) + " 秒";
  return Math.floor(ms / 60000) + " 分 " + Math.floor((ms % 60000) / 1000) + " 秒";
}
