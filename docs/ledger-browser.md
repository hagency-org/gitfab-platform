# DEMO-05 发布前复验「再次导入」

本用例复查签名账本审查通过后的一个具体风险。对账成功后点「再次导入」，页面必须清空两个文件选择器、移除本次结果且没有脚本错误。故障能让一条尚未发布的任务退回实现阶段。恢复发布仍需原需求人在 Hagency 里确认。

## 准备

- 在 Linux x86_64 执行机用普通账户操作。设 `LINUX` 为本轮 Runner 工作目录，`BIN` 为受信版本的工具目录。执行机要有 Docker、Node、`timeout`、`/usr/bin/chromium` 和可从 `$LINUX/checks/node_modules` 加载的 `playwright-core`。协调机只运行原生 GitFab。两端使用同一版 [探针](../tests/ledger-reimport.cjs)，其摘要编入协调程序。
- 核对已获批的 Spec、独立审查结论、任务号 `TASK`、当前任务版本 `REVISION` 和轮次 `ROUND`。任务应处于待人工合入的 `manual` 阶段，尚未发布且回写已读回。版本取自当前卡片，轮次从 0 开始。
- 从代码工作站原样传送 `$WORKER/artifacts/$TASK/tests-$ROUND.json` 至受控位置 `REPORT`。它引用 Linux 原始报告。采集器会核对 `$LINUX/candidates/$TASK/state.json`、该目录下的提交报告和本地待测镜像。
- 按[离线对账流程](ledger-input.md)准备输入目录 `INPUT`。只需传送 `events.jsonl`、`workshop.pub`。分别从独立可信记录取得报告、事件文件、公钥的完整文件摘要 `REPORT_DIGEST`、`FIXTURE_DIGEST`、`KEY_DIGEST`，格式为 `sha256:` 加 64 位小写十六进制。保留原始字节。若复现故障时只用了获准的部分项目，复验必须沿用同一份输入。正式对账另需前四项的完整最终回执。
- 采集输入须归执行账号所有，目录权限 0700，文件权限 0600。隔离保管浏览器签名私钥。新环境在 Linux 仅初始化一次，已有密钥时跳过本步。

```sh
umask 077
mkdir -p "$LINUX/checks"
mkdir -m 700 "$LINUX/checks/browser-keys" &&
  "$BIN/gitfab" keygen --key-id workshop --dir "$LINUX/checks/browser-keys"
```

通过独立渠道核验该公钥指纹，只向协调机的 `$COORD/browser-trust/workshop.pub` 分发公钥。它必须与 `$COORD/keys` 中的工坊和 Runner 公钥均不同，保留原有信任目录。复测期间保持签名身份不变。

## 在 Linux 采集

从可信 GitFab 仓库运行。脚本用临时容器加载已测试镜像，限制浏览器请求，核对版本、签名、事件数、去重和总额。采集后关闭容器。

```sh
umask 077
python3 -B scripts/ledger_browser.py --home "$LINUX" --bin-dir "$BIN" \
  --task "$TASK" --revision "$REVISION" --report "$REPORT" --input "$INPUT" \
  --report-digest "$REPORT_DIGEST" --fixture-digest "$FIXTURE_DIGEST" \
  --key-digest "$KEY_DIGEST"
```

输出保存在 `$LINUX/checks/ledger-browser/$TASK-v$REVISION`，已有目录不会覆盖。将其中 `receipt.json` 和 `manifest.json` 两个文件原样传送至协调机私有新目录 `EVIDENCE`。脚本成功只表示采集和签名完成。环境异常、签名失败、目标漂移或缺少观测时，先排查采集问题，不向工坊提交失败结论。

## 在原生协调机核对

```sh
"$BIN/gitfab" check-manifest "$EVIDENCE" --keys "$COORD/browser-trust"
"$BIN/gitfab-platform" --home "$COORD" browser-check "$TASK" \
  --revision "$REVISION" --evidence "$EVIDENCE" --dry-run
```

先核验签名和原始记录。对每种宽度 1280、390 均要求 `before=[1,1]`、`after=[0,0]`、`cleared=true`、`errors=0`。预览输出给出拟变更的版本和状态，保留旧记录。正常首次通过的结果单独存档，无需改变任务。以下操作仅适用于登记已确认的回归故障或对既有故障复测。

1. 核对预览与当前卡片。为独占写入安排短维护窗口，只暂停 GitFab 协调进程，确认锁已释放，用 SQLite 一致性备份保留当前数据及对应附件。
2. 用原来的任务号、版本和证据目录执行一次写入。若版本变化或校验失败则停止，保留日志，重新核对最新状态。成功或失败都需恢复原来的协调服务并复查健康状态。

```sh
GITFAB_LIVE_WRITE=authorized "$BIN/gitfab-platform" --home "$COORD" \
  browser-check "$TASK" --revision "$REVISION" --evidence "$EVIDENCE"
```

3. 对照任务历史、签名事件与房间回写。`browser_failed` 暂停发布并在同一任务下退回实现，最多两次返工。达到上限留在人工介入。旧批准与旧审查保留。
4. 对新提交和新镜像重新测试并独立审查。重新取得任务版本、报告和摘要，用原探针、原输入、原公钥、原浏览器签名身份重新采集。`browser_passed` 只解除故障，任务仍停在等待发布。合入受审提交并核对源码树、完整上游对账及发布条件后，原需求人按[分房间流程](review-room.md)回复最新卡片。

复验工具可用 `python3 -B tests/test_ledger_browser.py -v` 和 `cargo test --locked regression` 检查。测试夹具只验证工具行为。交付记录需保留实际采集的输入指纹、签名观察、试运行结果和两次独立审查。
