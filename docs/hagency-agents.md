# 在 GitFab 按 Hagency Space 分配 Agent

查看[五个界面、分工与操作步骤](demo-apps.md)。派工记录可以从原始需求、讨论串和 Space 项目看板核对。打开演示应用、预览模板或复制需求都不会发送任务。

Hagency 管理 Agent、运行设备、模型和授权。GitFab 通过现有 Matrix 和项目看板接口发任务、读结果，不改 Hagency 源码。每个独立实例对应一个 Space 和一对执行身份，无需绑定房间。先用仅 UI 提案模式核对 DEMO-01，再依次准备 DEMO-02 至 DEMO-05。

## 在管理页指定 Space

1. 在 Desktop 左侧点 **＋ → 创建空间或聊天室 → Agent 空间**。需要共用目录时，在创建时填共享项目文件夹。已有普通空间可在“管理空间”里登记为 Agent 项目，登记前设置目录。工坊不修改目录，也不接收本机绝对路径。
2. 管理员在 mini 私有设置页展开 **管理员设置 · 工坊身份**，为 GitFab 连接一个独立的团队 Matrix 账号。这是工坊发审批请求、派工和更新看板的身份。该账号只需连接一次。若浏览器默认复用个人登录，请复制官方授权网址，在隐私窗口用团队账号登录，核对身份和设备码。不要发送设备码或复制 Desktop 凭据。
3. 需求确认人点 **连接我的账号**，在官方页面授权。工坊用确认人的视角核对消息、审批和看板回写。配置页会检查确认人可见的项目，也会显示双方共有的活动 Space。只有一个个人账号时，不能同时充当工坊。接入服务不会代为开户。
4. 指定 Space。请选择其中的**实现 Agent**和**审查 Agent**。管理员可让同事把现有 Agent 加入项目会话。同名 Agent 以完整 Matrix ID 区分。Hagency 的成员接口没有工坊角色字段。管理页沿用 Desktop 的命名提示，账号或显示名为 `implementer`、`reviewer` 或以相应下划线后缀结尾时可建议角色。唯一候选会预选，同名候选、角色冲突和 `final_reviewer` 不会误选为审查者。请核对后再启用。
5. 「审查房间」默认跟随发起需求的会话。也可选择[独立审查房间](review-room.md)。点 **启用此工作空间**，预检会分别核对角色、房间和可见性。等待页面显示监听中。执行身份按已选的 `puppetMxid` 固定，改名不会更改分工。如需换角色，请在没有执行中的任务时停用后重新选择。当前 mini 管理页同时管理一个活动实例。
6. 在所选 Space 的项目会话里，从成员列表中只提及一次工坊账号，输入 `DEMO-01 UI 增加健康状态页`。在原讨论串确认 Spec，随后看工坊依次派工与审查。

| 发起方式 | 行为 |
| --- | --- |
| 只 @ 实际工坊账号 | 指定确认人可发起工坊流程，等待 Spec 确认 |
| 只 @ 实现者 | 使用 Hagency 自己的 Agent，会绕过工坊的 Spec 门槛 |
| 同时 @ 工坊与执行 Agent | 工坊忽略多目标提及，Hagency 仍可能直接启动 Agent |

Space 只决定任务范围。服务从双方可见的项目会话中动态核对成员和服务状态。仅邀请、未加密、历史非公开且已加入的会话可用。新加入或重新加入的会话先建立接收起点，不接收此前的历史消息。任何会话都不能批准另一个会话的 Spec。移出 Space、暂停服务或撤销权限后，禁止改发到其他会话。

工坊读不到目录名称时会提示由执行端解析。即使能看到目录名，UI 模式也只收取受限的代码提案。工坊在独立临时目录生成差异与检查报告，不会直接改动共享工作目录。实际设备运行能力需要现场核验。

mini 上的管理入口、工坊监听和演练大屏相互隔离。演练入口只试用样例。原生管理组件的安装与验证见[部署说明](mini-workspace.md)。

## 开始前

| 身份 | 要求 |
| --- | --- |
| Human | `owner` 在所选 Space 发起需求、核对 Spec、点确认或退回。为服务另行授予同一身份的独立读取凭据 |
| 协调账号 | `coordinator` 是单独的 Matrix 账号，可以发消息、读取房间成员，并有项目看板读写权限。不要把执行 Agent 绑到这个账号上 |
| 实现者 | `hagency.agents.implementer` 填 Hagency 返回的完整 `puppetMxid` |
| 审查者 | `hagency.agents.reviewer` 填另一个已绑定 Agent 的完整 `puppetMxid` |

四个身份必须不同。使用专用、仅邀请加入、历史非公开且未加密的项目房间。协调账号及 Human 都应能读取原消息与看板。实现者需要在发起需求的房间中，审查者需要在执行审查的房间中。两位 Agent 均需绑定有效，并允许协调账号派工。设备、模型授权、预算和实际接单能力需在 Hagency 中核实。停用或授权撤销后，先在 Hagency 处理。工坊不会自动启用账号、换人、换模型或改权限。

**房间中的成员可以看到需求、差异和测试摘要。** 只用获准共享的输入。给执行身份配置合适的工具权限，提案只需返回 JSON。禁止在聊天、Git、截图或可公开的配置里放凭据。不要复制桌面端正在使用的刷新凭据。

## 使用命令行准备独立实例

在 GitFab 仓库根目录执行。需要 Git、Python 3.9+、Node.js、Rust 及可执行的 agent-spec 2.0.0。可选的 Rust 提案文件需要 rustfmt。准备好依赖后，工单检查会离线运行。

```sh
umask 077
export GITFAB_ROOT="$PWD"
export GITFAB_BIN_DIR="$PWD/target/debug"
export GITFAB_HOME="$PWD/var/space-ui"
export AGENT_SPEC_BIN=/absolute/path/to/agent-spec
"$AGENT_SPEC_BIN" --version
cargo build --workspace --locked
cargo fetch --manifest-path acceptance/order-check/Cargo.toml --locked
mkdir -p "$HOME/.config/gitfab"
cfg="$HOME/.config/gitfab/space-ui.json"
test -e "$cfg" || cp config/space.example.json "$cfg"
```

1. 按[配置样例](../config/space.example.json)填写授权环境的地址、项目 ID、Space ID、确认人、协调账号和两个授权文件的路径。两个文件分别归当前用户所有，使用 0600，目录使用 0700。保留 `ui_only: true` 和 `registry: null`。服务只监听本机，远程使用 SSH 隧道。
2. 先保留两个 Agent 的占位 MXID，执行以下查找。它仅使用临时实例读取可见成员，退出后新实例目录仍不存在。使用导出的源码且没有 Git 元数据时，为两次 `live_setup.py` 调用补上 `--source-commit` 和对应的完整 40 位 GitFab 提交号。

```sh
python3 -B scripts/live_setup.py --config "$cfg" --home "$GITFAB_HOME" \
  --bin-dir "$GITFAB_BIN_DIR" --list-agents
```

3. 将返回结果中两个已选身份的 `puppetMxid` 填回私有配置。创建新目录并预检。是否能共同接单以预检结果为准。

```sh
python3 -B scripts/live_setup.py --config "$cfg" --home "$GITFAB_HOME" \
  --bin-dir "$GITFAB_BIN_DIR"
"$GITFAB_BIN_DIR/gitfab-platform" --home "$GITFAB_HOME" roster
"$GITFAB_BIN_DIR/gitfab-platform" --home "$GITFAB_HOME" preflight
```

已建实例可用 `roster --all` 查看可见候选。上述命令不创建房间任务。预检不能证明设备在线或模型一定会按约定回答。切换 Space 或角色时请建立新实例，停止旧实例的监听，重新由 Human 确认。旧的[单房间配置](../config/room.example.json)仍可读取。`space` 与 `room` 二选一，不可在已有任务目录中切换。

## 实际派工

下列命令会允许服务在该 Space 的授权会话内发送消息并回写项目看板，仅在已获授权的环境运行。保持 `AGENT_SPEC_BIN` 和 `GITFAB_ROOT` 指向已核对的工具与源码。

```sh
GITFAB_LIVE_WRITE=authorized "$GITFAB_BIN_DIR/gitfab-platform" --home "$GITFAB_HOME" serve
```

1. 打开 [Agent 与派工](http://127.0.0.1:17870/?view=agents&order=DEMO-01)。启用自定义端口时相应替换地址。查看模板无需登录。执行“核对工作空间”时，在右上角用本机 `$GITFAB_HOME/operator.token` 登录。此检查不会给 Agent 发消息。
2. 选择项目，复制派工消息。由 Human 在该 Space 的项目会话里单独发一条新消息，只点名协调账号。例如 `@gitfab_coordinator:team.example DEMO-01 UI 实现健康与版本页`。不要同时点名实现者和审查者。服务启动后先等房间连接就绪，再发送新消息。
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

服务交付使用[部署手册](operations.md)的 Linux Runner、仓库基线和 Registry。另建配置，在 `config/live.example.json` 的 `hagency` 内将 `room` 换成 `space`，填写关联的 `project`，加入相同的 `agents` 对象，保留 `ui_only` 为 `false` 或省略。通过 `--baseline` 传入已核对的服务基线。跳过独立模型适配器的文件配置和检查，执行服务预检。

传入带 `production` 基线的项目只接收普通业务需求。项目号后以独立单词 `UI` 开头的消息留给提案实例处理。普通服务需求经确认后可以触发外部 Git 写入、发布和部署，需单独核准相应资源。服务使用同一份确认过的 Spec 核对身份、Linux 测试和冻结黑盒用例。没有配置 `hagency.agents` 的原有服务实例仍使用原适配器，不接收 UI 工单。
