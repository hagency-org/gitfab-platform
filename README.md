# gitfab-platform

GitFab 是一套用 Rust 和 [Topcoat](https://github.com/tokio-rs/topcoat) 构建的软件交付工坊。团队在 Hagency 项目房间提出需求，在 Web 工作台跟踪审批、测试和发布，最后从原任务读回带签名的交付记录。

工坊独立构建和部署，通过 Matrix 与 Hagency 接口协作。仓库包含 Web 工作台、监控大屏、编排服务、命令行工具和五个 Rust 示例项目。预览界面和复算示例账本均可在本机完成，无需 Hagency 账号、模型或 Docker。

[快速开始](#快速开始) · [架构](docs/architecture.md) · [部署](docs/operations.md) · [示例项目](docs/demos.md) · [验收与复验](docs/acceptance.md) · [agent-spec 保障](docs/agent-spec.md) · [提示词指南](docs/prompts.md)

## 快速开始

[工作台的两条使用流程](docs/product-scope.md) · [五个项目的正式交付流程](docs/production.md) · [五个演示应用与派工验收](docs/demo-apps.md) · [Hagency 工作空间接入](docs/hagency-agents.md) · [用文字生成项目运营大屏](docs/observatory.md)

已有部署回执时，在工作台或监控大屏点「打开应用」，按顺序演示健康与版本、任务清单、Markdown 检查、发布说明和 Open Token 账本。使用 `showcase` 可为原有演练额外开一个只读查看任务的入口。它只允许已登录的演示操作员运行样例和操作独立的临时清单。

准备 Git、[rustup](https://rustup.rs/) 和 Python 3.9+。仓库通过 [rust-toolchain.toml](rust-toolchain.toml) 固定 Rust 1.100.0。首次构建需要下载工具链和依赖，或使用已有缓存。以下命令在 macOS 或 Linux 的终端执行。

```sh
git clone https://github.com/hagency-org/gitfab-platform.git
cd gitfab-platform
cargo build --workspace --locked
```

### 在浏览器预览工坊

```sh
export GITFAB_HOME="$PWD/var/preview"
python3 -B scripts/setup.py --home "$GITFAB_HOME" --port 17966
./target/debug/gitfab-platform serve
```

打开 [工作台](http://127.0.0.1:17966/)、[监控大屏](http://127.0.0.1:17966/?view=monitor) 或 [验收清单](http://127.0.0.1:17966/?view=acceptance)。页面默认只读。要试填一项记录，可从本机 `$GITFAB_HOME/operator.token` 读取操作员令牌，在页面右上角登录。请勿把令牌写入 URL、截图、日志或代码。

初始化只执行一次。它在 `var/preview/` 下创建本地密钥、配置和五个示例 Git 仓库。按 Ctrl+C 停止服务。重新打开终端后，在仓库根目录执行以下命令即可继续使用原来的数据。

```sh
./target/debug/gitfab-platform --home "$PWD/var/preview" serve
```

预览实例没有接入 Matrix 或外部仓库。需要构建镜像、验证部署和回退时，请按[部署手册](docs/operations.md)新建完整演练环境。

### 离线验签与账本复算

用仓库附带的测试公钥验证四条示例事件，验签成功后再计算用量。

```sh
sample=acceptance/fixtures/DEMO-05
./target/debug/gitfab verify --keys "$sample/keys" "$sample/valid.jsonl" &&
  ./target/debug/gitfab ledger "$sample/valid.jsonl"
```

第一条命令应返回 `"ok": true` 和 `"signed": 4`。第二条命令应返回 `"unique_events": 4` 和 `"token_total": 13`。将验签输入换成 `tampered.jsonl` 可以观察篡改检测。测试公钥只用于这组样例，实际交付请从独立可信渠道取得公钥。详见[事件格式和签名规则](crates/gitfab-events/README.md)。

## 用 Hagency 已绑定的 Agent 派工

在 Hagency 创建 Agent 空间并指定工作目录。管理员将工坊专用 Matrix 账号接入 GitFab 后，选择这个 Space 和已有的两位 Agent，一位实现、一位审查。工作目录、执行设备和模型由 Hagency 管理。配置使用 Space 和关联的项目 ID。原会话用于核对权限、审批和回写。

在这个 Space 的可用会话中**只 @ 工坊账号**，例如 `@gitfab DEMO-01 UI 增加健康状态页`。请把示例账号替换为本团队的实际账号。直接 @ 执行 Agent 走 Hagency 普通流程，同时点名工坊和执行 Agent 时 GitFab 不接单。工作台的 **Agent 与派工** 提供五个模板，复制不会发送。

按[Space 接入指南](docs/hagency-agents.md)完成角色核对与预检。GitFab 只接收指定 Human 的任务，回读确认卡后分角色派工。两位 Agent 和 agent-spec 2.0.0 使用同一份 Spec，授权失效时停止派工。仅 UI 提案模式无需 Git 平台、模型或镜像仓库凭据，不会发布或部署。

需要把审查放在另一个房间时，请参考[双房间分工和实测步骤](docs/review-room.md)。工坊只在发起需求的房间接收确认和交付指令。独立审查房间使用同一个任务号，审查通过后仍须核对 PR 合入与发布记录。

## 一项需求如何交付

1. **立项**　协调账号接收 Space 内可用会话的请求，为同一条消息关联流程、讨论线程和看板卡片。
2. **确认**　工坊记录需求与 Spec 版本。指定人员确认后，执行节点才开始实现。
3. **验证**　实现者提交代码，执行节点运行单元测试和黑盒用例，审查者依据被测版本给出结论。退回、重试及人工恢复均保留记录。
4. **发布**　工坊关联 PR、Release、镜像摘要和 SPDX 软件物料清单。Runner 检查部署结果并签发回执，支持回退。
5. **复核**　结果回写原任务，由另一成员独立读回。审计页提供记录与证据，人工核验结论与自动测试结果分别保存。

| 场景 | 运行条件 | 使用入口 |
| --- | --- | --- |
| 本机预览 | Git、Rust、Python，使用本地测试身份 | [快速开始](#快速开始) |
| 完整演练 `rehearsal` | 隔离的 Hagency Server 和配套资源、Docker、Buildx、本地镜像仓库 | [部署与操作手册](docs/operations.md) |
| 真实联调 `live` | 授权的房间、仓库、模型、镜像仓库和 Linux x86_64 执行节点 | [配置样例](config/) · [验收流程](docs/acceptance.md) |

**真实联调会产生外部写入。** 请单独设置 `GITFAB_HOME`，先核对目标仓库、账号、分支和部署端口，再启用写入。演练使用参考实现和本地 Git，不代表真实模型评审或远端发布。

## 五个示例项目

每个示例都有独立的 Cargo 工程、需求说明和黑盒测试材料。表中的平台是[示例配置](config/targets.example.json)里的默认分配。

| 项目 | 建议平台 | 主要核验内容 |
| --- | --- | --- |
| [DEMO-01 健康与版本服务](demos/DEMO-01/) | GitCode | 配置校验、健康检查、版本号与回退 |
| [DEMO-02 任务清单 API](demos/DEMO-02/) | GitHub | 创建与删除、中文输入、幂等、重启 |
| [DEMO-03 Markdown 检查器](demos/DEMO-03/) | GitCode | 规则、行号、错误级别与退出码 |
| [DEMO-04 发布说明生成器](demos/DEMO-04/) | GitHub | 去重、分组、排序与可复现摘要 |
| [DEMO-05 账本校验器](demos/DEMO-05/) | GitHub | 验签、重复和冲突、整数校验与汇总 |

[示例清单](acceptance/worksheet.json)含 60 项检查和 10 个批次字段，可在 Web 中填写、查看历史并导出 JSON。它随程序编译。请为新的清单或[测试材料](acceptance/fixtures/README.md)建立独立运行目录，保留旧版本及其原始证据。

### 在工坊停机后复核历史报告

已有签名交付包和独立留存的公钥时，可用 [`gitfab-platform reports`](docs/operations.md#7-复核封存的报告) 在本机打开原任务的报告链接。启动时会核对归档、回写记录和测试报告。无需运行数据库、接入房间或提供操作凭据。

## agent-spec 与 AEL

在工坊的「验收清单」中打开「参考项目 AEL 保障」，也可直接查看[五项目看板](https://hagency-org.github.io/gitfab-platform/)和[AEL 保障视图](https://hagency-org.github.io/gitfab-platform/?view=ael&lang=zh)。公开看板按提交验证参考实现的 22 项里程碑测试和 42 个原生黑盒用例。容器检查、签名批次和人工签收分别记录。

[本地复验与发布指南](docs/agent-spec.md)说明如何验证真实交付包，在 GitHub Pages 发布看板，或通过 GitCode 流水线生成可下载的看板与回执。

## 构建与测试

```sh
cargo test --workspace --locked
python3 -B -m unittest discover -s tests -v
for project in demos/DEMO-*; do
  cargo test --locked --manifest-path "$project/Cargo.toml" || break
done
```

使用 `cargo build --release --workspace --locked` 生成发布版。前端资源随程序编译，运行时无需 Node 服务。额外的[浏览器回归测试](tests/browser.cjs)需要 Chrome、Node.js、`playwright-core` 和已有完成任务的演练实例。

| 可执行文件 | 主要职责 | 源码 |
| --- | --- | --- |
| `gitfab-platform` | Topcoat Web 服务、Matrix 同步、审批、编排和证据归档 | [src](src/) · [ui](ui/) |
| `gitfab` | 事件规范化、Ed25519 签名与验签、账本复算 | [gitfab-events](crates/gitfab-events/) |
| `gitfab-forge` | GitCode 和 GitHub 仓库、分支、PR 与 Release | [gitfab-forge](crates/gitfab-forge/) |
| `gitfab-delivery` | 私有交付看板、签名导入与当前应用操作 | [生产交付](docs/production.md) |
| `gitfab-runner` | 容器部署、探活、回执与回退 | [gitfab-runner](crates/gitfab-runner/) |

各程序均提供 `--help`。环境管理和导出工具位于 [scripts](scripts/)，模型接入位于 [adapters](adapters/)，验收命令位于 [acceptance](acceptance/)。

## 配置与授权

只提交脱敏的 `config/*.example.json`。个人配置、令牌、签名私钥、运行数据库、完整日志和交付归档应保存在受控目录中。[.gitignore](.gitignore) 已排除默认运行目录和常见敏感文件。上传前仍应检查暂存内容。

工作区采用 [Apache-2.0](LICENSE)。代码来源、示例与第三方授权说明见 [NOTICE](NOTICE)。
