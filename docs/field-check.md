# 在分机部署的现场重跑交付用例

用一台 Linux x86_64 执行机核对正在提供服务的版本，在同一台机器上启动临时副本并重新运行冻结用例。任一项目都可以独立执行。此命令不会发 Matrix 消息、变更审批、推送、发布、回退或恢复。原生协调服务和 Hagency 保持运行。

现场选一个项目从新需求开始完整执行，保留独立审查、合入、部署及任务读回。其他项目也逐一执行实际用例。用本命令补充运行记录，并在交付页操作各项新增业务。完整现场执行和双方见证仍要另外记录。

## 在受控工作站准备

1. 在项目交付页选择实际部署或已经恢复的版本。对照独立批准的交付记录核对项目、任务号、版本、Spec、提交、镜像、索引和完整交付包摘要。旧包也可能有合法签名，应当按本批清单选择。回退期间请用回退核对流程。
2. 将该次交付的 `delivery.tar.gz`、`handoff.json`、`matrix-anchors.json` 原样传送到 Linux 的私有目录 `SNAPSHOT`。不要复制数据库、访问令牌、SSH 或签名私钥。用包外渠道核对 `KEYS` 目录下的 `runner.pub` 和 `workshop.pub`。目录权限 0700，证据文件 0600。
3. 使用经过验证的 `gitfab-platform` 和相同交付版本的 `acceptance/fixtures`，将 `FIXTURES` 指向后者，其中保留 `DEMO-01` 至 `DEMO-05` 子目录。命令从所选项目目录重算冻结用例摘要。脚本随 Rust 程序编译，只执行固定的 `container_check.py` 和 `blackbox.py`，不会解包执行收到的脚本。

## 先预览，再执行

`PROJECT` 取本次项目编号，`ARCHIVE_DIGEST` 由本批已核准的外部记录提供，格式为 `sha256:` 加 64 位小写十六进制。两个命令都不需要指定协调服务主目录。

```sh
umask 077
"$BIN/gitfab-platform" field-check --project "$PROJECT" \
  --snapshot "$SNAPSHOT" --keys "$KEYS" --fixtures "$FIXTURES" \
  --archive-digest "$ARCHIVE_DIGEST"
```

预览只核验交付材料和用例。核对 `task`、`revision`、`spec`、`sha`、`tag` 和 `image`。此时 `executed=false`，没有实测结果。

在对应项目正在运行的 Linux 主机上使用非特权账户。准备本地 Docker Unix socket、Python 3、GNU `timeout`、已测试镜像和可写临时目录。项目端口必须由同一健康容器以 `127.0.0.1` 映射到容器端口 8080。程序只连接本机，忽略远程上下文和 HTTP 代理。使用自定义 socket 时将 `DOCKER_HOST` 指向该本机 Unix socket。临时容器不能拉取或覆盖正式镜像。

```sh
set -eu
umask 077
run_dir=$(mktemp -d "$REPORTS/$PROJECT.XXXXXXXX")
"$BIN/gitfab-platform" field-check --project "$PROJECT" \
  --snapshot "$SNAPSHOT" --keys "$KEYS" --fixtures "$FIXTURES" \
  --archive-digest "$ARCHIVE_DIGEST" --execute \
  >"$run_dir/field.json" 2>"$run_dir/stderr.log"
```

`REPORTS` 须是已存在的私有目录。每次试验使用新目录。退出码为零且 `executed=true` 才能记录本次执行。命令核对运行容器、启动时间、镜像、端口、`/health` 和 `/version`，随后以镜像摘要启动隔离测试，按原始分组核对全部通过数和失败明细，最后再次核对服务。失败时保留日志，调查身份、用例摘要、镜像、实例和端口，重新执行并保留两次记录。

## 现场还要操作的业务

| 项目 | 操作 | 预期 |
| --- | --- | --- |
| DEMO-01 | 核对当前发布，再对照上一版本 | 当前匹配，旧提交显示差异，实际镜像保持不变 |
| DEMO-02 | 两个会话创建临时清单，在其中一个添加中文任务、筛选、重复完成、删除 | 两个会话隔离，分组计数和草稿正确，删除后返回 404，关闭两个副本 |
| DEMO-03 | 从交付 PR 读入原文，再检查 `samples/combined.md` | 来源不变，编辑内容有独立摘要，命令行和网页报出同一组行号、3 个错误和 1 个警告 |
| DEMO-04 | 按前序项目已合入的两个标签生成、比对和下载 | 范围、仓库、变更数和 Markdown 一致，重复生成不漂移 |
| DEMO-05 | 用[完整的四项输入](ledger-input.md)核验，重复导入并分别测试冲突、篡改和非整数 | 四维合计一致，按事件去重，拒绝三类异常，清空后可以再次导入 |

`field.json` 是本机当次执行的观察记录，保留二进制摘要、人员、时间、终端信息和对应项目操作结果，与原签名交付包分开归档。人工确认和现场签收按[验收清单](../milestones/rollout.md)另行记录。
