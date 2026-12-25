"""Operator-only GitCode diagnostics. No writes and no alternative source of PR evidence."""

from production import require

ALT = ".atomgit/workflows/delivery.yml"
FAILED = {"failed", "failure", "error", "canceled", "cancelled"}
PIPELINE = FAILED | {"success", "passed", "running", "pending", "checking", "skipped"}
GUIDANCE = {
    "no_workflows": "核对项目的 Actions 开通状态、默认分支上的文件和可用 Runner。仅凭空列表无法判定具体原因。",
    "delivery_not_listed": "已发现其他工作流。请检查当前仓库的交付工作流是否已注册。",
    "alternate_path": "平台列出了另一个目录的交付工作流。请核对项目使用的目录和受保护基线。",
    "no_pr_runs": "核对工作流的 PR 触发条件与目标分支。手动运行不能代替 PR 检查。",
    "different_commit": "已有运行属于其他提交。请等待当前提交的 PR 检查。",
    "different_trigger": "核对本次 PR 的源分支、MR 事件和交付工作流路径。",
    "ambiguous_runs": "当前运行记录不完整或有歧义。请核对工作流和运行编号。",
    "running": "当前提交的交付工作流仍在运行。完成后重新读取。",
    "not_completed": "查看当前提交最新一次交付工作流的状态与日志，处理失败或中止原因。",
    "aggregate_pending": "交付工作流已完成。请核对 PR 汇总状态和其他必需检查。",
    "aggregate_failed": "PR 汇总检查未通过。请在平台核对失败项。",
    "matched": "已匹配本次提交的交付工作流和 PR 汇总状态。请使用正式核对命令重新获取证据。",
}


def explain(observation, inventory, records, latest, delivery):
    """Project only approved fields. Empty inventory is not proof of a permissions issue."""
    workflows = inventory["workflows"]
    require(
        type(inventory["total_count"]) is int
        and isinstance(workflows, list)
        and len(workflows) == inventory["total_count"] <= 100
        and all(isinstance(item["file_path"], str) and item["file_path"] for item in workflows),
        "incomplete workflow inventory",
    )
    paths = {item["file_path"] for item in workflows}
    current = [row for row in records if row["head_sha"] == observation["sha"]]
    pipeline = observation["pipeline_status"]
    if "gitcode_check" in observation:
        reason = "matched"
    elif observation["ci"]:
        if latest is None:
            reason = "ambiguous_runs"
        elif latest["status"] == "RUNNING":
            reason = "running"
        elif latest["status"] != "COMPLETED":
            reason = "not_completed"
        elif pipeline in FAILED:
            reason = "aggregate_failed"
        else:
            reason = "aggregate_pending"
    elif current:
        reason = (
            "alternate_path"
            if any(row.get("file_path") == ALT for row in current)
            else "different_trigger"
        )
    elif records:
        reason = "different_commit"
    elif not workflows:
        reason = "no_workflows"
    elif delivery in paths:
        reason = "no_pr_runs"
    elif ALT in paths:
        reason = "alternate_path"
    else:
        reason = "delivery_not_listed"
    return {
        "schema": "gitfab.gitcode-diagnosis.v1",
        **{k: observation[k] for k in ("id", "slug", "pr", "url", "sha", "state", "last_read")},
        "workflows": len(workflows),
        "delivery_listed": delivery in paths,
        "alternate_listed": ALT in paths,
        "pr_runs": len(records),
        "current_runs": len(current),
        "pipeline_status": pipeline if pipeline in PIPELINE else ("unknown" if pipeline else None),
        "reason": reason,
        "next": GUIDANCE[reason],
    }
