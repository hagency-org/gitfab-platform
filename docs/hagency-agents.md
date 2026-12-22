# 在 GitFab 复用 Hagency 房间的 Agent

查看[五个界面、分工与操作步骤](demo-apps.md)。派工记录在指定项目房间的原始需求、讨论串与共享看板中。打开演示应用、预览模板或复制需求都不会发送任务。

Hagency 管理 Agent、运行设备、模型和授权。GitFab 通过现有 Matrix 和项目看板接口发任务、读结果，不改 Hagency 源码。每个独立实例固定一个项目房间和一对执行身份。先用仅 UI 提案模式核对 DEMO-01，再依次准备 DEMO-02 至 DEMO-05。

## 开始前

| 身份 | 要求 |
| --- | --- |
| Human | `owner` 在指定房间提需求、核对 Spec、点确认或退回。为服务另行授予同一身份的独立读取凭据 |
| 协调账号 | `coordinator` 是单独的 Matrix 账号，可以发消息、读取房间成员，并有项目看板读写权限。不要把执行 Agent 绑到这个账号上 |
| 实现者 | `hagency.agents.implementer` 填 Hagency 返回的完整 `puppetMxid` |
| 审查者 | `hagency.agents.reviewer` 填另一个已绑定 Agent 的完整 `puppetMxid` |

四个身份必须不同。使用专用、仅邀请加入、历史非公开且未加密的项目房间。协调账号及 Human 都应能读取原消息与看板。两个 Agent 都要在房间里、绑定有效，并允许协调账号派工。设备、模型授权、预算和实际接单能力需在 Hagency 中核实。停用或授权撤销后，先在 Hagency 处理。工坊不会自动启用账号、换人、换模型或改权限。

**房间中的成员可以看到需求、差异和测试摘要。** 只用获准共享的输入。给执行身份配置合适的工具权限，提案只需返回 JSON。禁止在聊天、Git、截图或可公开的配置里放凭据。不要复制桌面端正在使用的刷新凭据。

## 准备独立实例

在 GitFab 仓库根目录执行。需要 Git、Python 3.9+、Node.js、Rust 及可执行的 agent-spec 2.0.0。可选的 Rust 提案文件需要 rustfmt。准备好依赖后，工单检查会离线运行。

```sh
umask 077
export GITFAB_ROOT="$PWD"
export GITFAB_BIN_DIR="$PWD/target/debug"
export GITFAB_HOME="$PWD/var/room-ui"
export AGENT_SPEC_BIN=/absolute/path/to/agent-spec
"$AGENT_SPEC_BIN" --version
cargo build --workspace --locked
cargo fetch --manifest-path acceptance/order-check/Cargo.toml --locked
mkdir -p "$HOME/.config/gitfab"
cfg="$HOME/.config/gitfab/room-ui.json"
test -e "$cfg" || cp config/room.example.json "$cfg"
```

1. 按[配置样例](../config/room.example.json)填写授权环境的地址、项目 ID、房间 ID、确认人、协调账号和两个授权文件的路径。两个文件分别归当前用户所有，使用 0600，目录使用 0700。保留 `ui_only: true` 和 `registry: null`。服务只监听本机，远程使用 SSH 隧道。
2. 先保留两个 Agent 的占位 MXID，执行以下查找。它仅使用临时实例读取可见成员，退出后新实例目录仍不存在。使用导出的源码且没有 Git 元数据时，为两次 `live_setup.py` 调用补上 `--source-commit` 和对应的完整 40 位 GitFab 提交号。

```sh
python3 -B scripts/live_setup.py --config "$cfg" --home "$GITFAB_HOME" \
  --bin-dir "$GITFAB_BIN_DIR" --list-agents
```

3. 将返回结果中两个已选身份的 `puppetMxid` 填回私有配置。创建新目录并预检。候选列表可能包含暂停的绑定，以预检结果为准。

```sh
python3 -B scripts/live_setup.py --config "$cfg" --home "$GITFAB_HOME" \
  --bin-dir "$GITFAB_BIN_DIR"
"$GITFAB_BIN_DIR/gitfab-platform" --home "$GITFAB_HOME" roster
"$GITFAB_BIN_DIR/gitfab-platform" --home "$GITFAB_HOME" preflight
```

已建实例可用 `roster --all` 查看可见候选。上述命令不创建房间任务。预检不能证明设备在线或模型一定会按约定回答。切换房间或角色时请建立新实例，停止旧实例对这个房间的监听，重新由 Human 确认。

## 实际派工

下列命令会允许服务在指定房间发送消息并回写项目看板，仅在已获授权的环境运行。保持 `AGENT_SPEC_BIN` 和 `GITFAB_ROOT` 指向已核对的工具与源码。

```sh
GITFAB_LIVE_WRITE=authorized "$GITFAB_BIN_DIR/gitfab-platform" --home "$GITFAB_HOME" serve
```

1. 打开 [Agent 与派工](http://127.0.0.1:17870/?view=agents&order=DEMO-01)。启用自定义端口时相应替换地址。查看模板无需登录。执行“核对房间绑定”时，在右上角用本机 `$GITFAB_HOME/operator.token` 登录。此检查不会给 Agent 发消息。
2. 选择项目，复制派工消息。由 Human 在指定 Hagency 房间单独发一条新消息，只点名协调账号。例如 `@gitfab_coordinator:team.example DEMO-01 UI 实现健康与版本页`。不要同时点名实现者和审查者。服务启动后先等房间连接就绪，再发送新消息。
3. 在原讨论串里查看 Spec 的目标、接口范围、三个演示步骤和角色。确认无误后，指定 Human 点击“确认并派工”。退回后旧卡失效。修改后核对新版摘要再确认。网页登录不能替代这个确认。
4. 在任务工作台查看 Spec 版本、看板任务、实现和审查回执。在“交付详情”下载差异、源文件 JSON 和检查报告。每个角色只接受当前派工讨论串的回复。审查意见必须绑定同一提交、Spec、测试报告和平台状态。审查退回最多返工两次，之后转人工介入。
5. 按[五份需求](../ui/orders.json)逐项演示。UI 提案的终态为 **待人工合入与验证**。需审阅代码，在独立 GitFab 环境合入后再用浏览器验证。页面、工坊和脚本都不会把提案算作已部署项目。

## 如何核对结果

- `artifacts/<run>/delivery-vN.md` 保存确认过的里程碑原文。由 `agent-spec verify delivery` 在隔离目录核对，使用固定检查程序，工单返回的代码不会放进验证器运行。
- `tests-N.json` 记录角色回执、Spec 摘要、文件摘要与 `agent_spec` 结果。在交付详情展开 **agent-spec** 可以逐项查看。UI 自动检查包括身份与版本、文件范围和语法。人工操作项均保持 `pending`。仅检查 JS 和 Rust 语法，不执行提案中的浏览器脚本。
- DEMO-01 的提案必须包含 `ui/apps/demo_01.js` 与 `tests/demo_01.cjs`，可加 `src/apps/demo_01.rs` 和 `docs/demo_01.md`。其他项目替换编号。下载的 `changes-N.diff` 来自临时 Git 快照，尚未进入目标分支。
- 账本是可复算的演示计量。回执中的 `hagency/managed` 表示模型由 Hagency 管理。实际模型与账单以执行端记录为准。
- 发生超时或校验失败时，先在 Hagency 核对设备、授权、原派工事件和回复，确认是否已执行，再决定是否重试。单条派工有大小上限。过大的上下文会在发送前被拦截，不会静默切换为另一套执行程序。

## 同一队伍承接服务交付

服务交付使用[部署手册](operations.md)的 Linux Runner、仓库基线和 Registry。另建配置，在 `config/live.example.json` 的 `hagency` 内加入相同的 `agents` 对象，保留 `ui_only` 为 `false` 或省略。通过 `--baseline` 传入已核对的服务基线。跳过独立模型适配器的文件配置和检查，执行服务预检。

该实例同时接受两类工单。项目号后以独立单词 `UI` 开头的消息仅生成提案。普通服务需求经确认后可以触发外部 Git 写入、发布和部署，需单独核准相应资源。服务使用同一份确认过的 Spec 核对身份、Linux 测试和冻结黑盒用例。没有配置 `hagency.agents` 的原有服务实例仍使用原适配器，不接收 UI 工单。
