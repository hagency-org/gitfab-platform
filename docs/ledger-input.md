# DEMO-05 上游签名事件的离线对账

[正式交付复核单](../milestones/rollout.md)要求第五项复算前四项的真实事件。使用 [ledger_input.py](../scripts/ledger_input.py) 在受控工作站准备只读输入。它不联网、不审批、不部署，也不运行包内代码。第五项自己的回执在发布后单独核验。

## 选择与信任

从独立核准的交付记录取得每项任务的 ID、数值版本、Spec 摘要、交付包、签名索引和 Matrix 读回记录的摘要。公钥及其指纹也从独立可信渠道取得。以下是单项清单的结构示意。使用实际任务 ID 和完整的 `sha256:` 加 64 位小写十六进制摘要，文件指纹按原始字节计算，含末尾换行。

```json
{
  "keys": {"workshop": "sha256:…", "runner": "sha256:…"},
  "sources": [{
    "project": "DEMO-02", "task": "gf-…", "version": 12, "spec": "sha256:…",
    "snapshot": "snapshots/02", "archive": "sha256:…",
    "index": "sha256:…", "anchors": "sha256:…"
  }]
}
```

`snapshot` 为绝对路径或相对清单的目录。`archive`、`index`、`anchors` 依次固定该目录下的 `delivery.tar.gz`、`handoff.json`、`matrix-anchors.json`。两把公钥的文件名为 `workshop.pub` 和 `runner.pub`。只从已批准的清单选择任务。旧包不能替换新包，离线工具本身无法判断一整份旧清单是否已过期。

## 运行与判定

完整清单在 `sources` 中各列一次 DEMO-01 至 DEMO-04。指定可信的本机工具及 DEMO-05 的 `ledger` 二进制，输出路径的父目录须已存在且受控。

```sh
python3 -B scripts/ledger_input.py --manifest "$PLAN" --keys "$KEYS" \
  --platform "$BIN/gitfab-platform" --gitfab "$BIN/gitfab" \
  --ledger "$LEDGER" --out "$NEW_DIR"
```

| 退出码 | 判定 |
| --- | --- |
| 0 | 四项完整且复算一致。仅证明本批输入通过核验，人工签收另记。 |
| 3 | 显式追加 `--allow-partial` 且仅提供一至三项。离线试算通过，`report.json` 中 `ok=false`、`scope=partial`，`remaining` 列出缺项。不得用于正式交付。 |
| 1 / 2 | 核验、读写或调用参数有误。拒绝覆盖既有目录。 |

看到 `pending receipts` 时，按提示回原任务核对交付阶段。`rollback and restore` 表示这份快照只有上线记录。`restore` 表示快照已回退，仍缺恢复记录。先查是否已有较新的正式回执，避免重复切换。确需切换时，由原需求人按卡片授权。待恢复后重新取得签名包、索引与读回记录，并独立核准三份摘要和新版本号。缺少任一终态时退出码为 1，即使给出 `--allow-partial` 也不生成结果。凭据错误时优先报告核验失败。

只有核验完毕才将临时结果改名为新目录。目录内含保留原始签名字节的 `events.jsonl`、`workshop.pub`、仅供核对账本输出的 `expected.json` 和批次判定 `report.json`。后者保留来源指纹、提交、PR 地址摘要、版本和镜像。事件可能含贡献者身份。清单和输出均留在受控目录，不提交到仓库。

输出也可用于[发布前浏览器复验](ledger-browser.md)。部分输入只用于复现和复测同一问题，正式交付仍要求完整清单。

## 验收条件

- 每份快照用固定公钥执行 `gitfab-platform check <包> --index <索引> --keys <公钥目录> --anchors <读回记录>`。任务必须为正式完成状态，请求与批准人对应同一任务，审批事件绑定清单中的最终 Spec，审查通过，回退与恢复健康且恢复到原镜像。
- 按项目排序，仅选择 `gitfab.memory.v1` 原始行。每个任务版本恰有一条记账记录，与同版本签名任务的 Spec 摘要及修订号逐条核对。批准前仅允许通过 `spec_revised` 变更摘要，保留旧版记账并按原摘要分组。自 `spec_approved` 起必须沿用清单中的最终摘要。重复、冲突、跨任务混用、浮点数和错误签名均拒绝。账本单独读取相同事件时仍须幂等。合并上限为 5,000 行和 1,000,000 字节。
- 每项与包内账本逐组比对，合并后用 `gitfab verify --keys` 验证每行签名，再将 `ledger --keys` 的事件数、重复数、演示单位总数及项目、模块、Spec、贡献者的每组结果与独立复算值核对。

运行 `python3 -B tests/test_ledger_input.py -v`。设置 `GITFAB_TEST_BIN` 和 `DEMO05_TEST_BIN` 为两个本地程序的路径，还会用临时测试密钥执行真实验签及复算。自动用例模拟平台交付报告，实际批次必须另用上述命令核验原包和锚点。
