# 架构与接入边界

## 系统边界

Robrix2 / Matrix 对应现在的 Hagency。原 agent-chat 改名 HAFleet 后已集成到 Hagency。本文在“回写 HAFleet 原任务”位置使用同一 Hagency 项目下的一张看板卡、一条 Matrix 根消息及其线程。验收双方可用任务 ID、根事件 ID、看板卡片 ID、结果附件和独立读回记录验证此映射。名称和演示步骤应当写入验收记录。

当前接入基于拉取时的 desktop `7c7eb02c11e5f027fc10dd904e75f4de1e222157` 与 server `08135712986555ee380c0e89060826512b6e15de`。独立工程不在以上仓库中构建，未直接写 Hagency 数据库，不需要启动旧版 agent-chat、tmux 桥或合并额外 PR。验收实例使用从上述 server 快照独立构建的进程。原生桌面端的审批交互仍需现场实测。

```text
指定 Human ── 项目房间 @协调账号 ── Hagency / Matrix
                             │      │
                         同一线程    原任务看板、附件
                             │      │
                  Matrix 同步与看板读写适配器
                             │
   Chrome ── Topcoat ── Supervisor ── SQLite / Git 记忆
         HTTP + WS           │                 │
                      串行工作进程        事件签名、验签
                       ┌─────┴─────┐           │
               Implementer      Reviewer       │
                    │             │            │
                独立 Git 目录 ── 同一提交与报告 ─┘
                    │
              GitCode / GitHub ── Release
                    │
             Linux Docker / Buildx ── OCI digest
                    │
              健康、版本、SBOM、部署与回退签名
```

Web 与编排属于同一 Rust 服务。Topcoat 提供页面、路由、资源与 WebSocket。Tokio 驱动服务，后台处理与浏览器生命周期独立。Python 进程调用 Git、Docker、独立模型适配器和 Rust CLI。当前单机模式将服务和 Runner 放在同一台受控主机上。每次执行克隆独立目录并新建 `gitfab/<任务号>` 分支，串行操作。它不依赖动态调度、共享工作区或跨主机任务迁移。

## 任务从哪里来

1. 使用专用的非加密、受限成员项目房间。协调账号只接收当前配置中的房间、指定 Human 的 `m.room.message` 文本。启用前确认 `/hagency/api/v1/discovery` 支持 `project-board-v5`、授权会话和看板写入条件。开启端到端加密的房间会拒绝接入，不能为演示关闭现用房间的加密。
2. 首次同步记录游标。新消息首段为协调账号的 @ 名称，其后依次是项目 ID 和需求。带 Matrix 提及时只允许一个目标。普通回复、编辑、撤回内容、全体提及、非授权用户或其他项目不建单。避免同时 @ 可直接执行的 Hagency Agent。
3. 房间和根事件确定任务 ID。事务保存状态、事件、待发记录和幂等键。建卡、评论和线程消息复用稳定键。连接中断后先查现有结果。外部状态未确认时留在待回写或人工复核状态。
4. 由协调者写入看板与线程。读取使用另一份属于指定 Human 的独立授权。程序核对完整 MXID、房间、作者、任务正文、评论、线程关联和附件摘要。Human 负责 Spec 的最终决定，实现和审查角色单独保存在任务事件中。

## 确认、重试和恢复

| 状态 | 允许的下一步 | 主要证据 |
| --- | --- | --- |
| awaiting_spec / needs_revision | 确认、退回、修改后重新确认、关闭 | 版本、正文摘要、请求 ID、过期时间、确认人 |
| queued / executing | 固定模块派工、隔离实现、冻结测试、分支与 PR | SHA、差异、命令、退出码、镜像 ID 和报告摘要 |
| review_ready / reviewing | 同一版本审查，approve / reject / blocked | Spec、SHA、报告摘要、角色、原因、轮次 |
| release_ready / releasing | 验证通过后生成源码归档、说明、安装脚本及固定标签 | PR 头、远端检查、标签、文件摘要 |
| deploy_ready / deploying | 将受测镜像发布至 Registry，检查健康与版本 | 不可变镜像引用、SPDX、签名回执 |
| reporting / complete | 读回原卡结果，完成证据归档 | 看板 ID、线程消息、评论与附件 |
| rollback_ready / rolling_back / rolled_back | 还原同项目上个健康版本，再验证 | 两份回执、版本、提交和 SBOM 摘要 |
| manual / failed | 对账后人工恢复可重试步骤或关闭 | 失败原因、原始阶段、恢复说明 |

确认请求使用 `org.octos.approval_request`，答复检查 `org.octos.approval_response`、源事件 ID、原生回复关系、目标、请求编号、摘要与时效。默认有效期为 24 小时。内容变化增加 Spec 版本。已消费、超时和旧版答复均不能触发派工。Web 操作员无法替代 Matrix Human 确认。演练脚本在单独的回环实例中扮演该身份。

首次执行后最多自动返工两次。拒绝第三次后转人工且关闭继续重试入口。证据不全或 CI 未完成可进入人工复核。测试失败或提交漂移不能发布。平台无检查时保留 `none`。进程锁、任务版本和工作进程锁防止双重执行。重启将执行中的外部操作转入人工复核，先对照分支、PR、标签、容器和回执，再决定恢复或关闭。已持久化的记录可回放，中途命令不保证从断点继续。

## 证据和信任关系

- `workshop.sqlite` 使用 WAL。每次变更附带任务版本。`memory/<任务号>/` 的 JSONL 追加到私有 Git 存储。检索时校验 Git 与数据库记录一致，可按 module、spec、contributor 筛选。
- 工坊用 Ed25519 签名任务、记忆、索引、读回观察及清单。任务创建、执行结果、Reviewer 结论和 Release 均能找到匹配身份记录。Runner 使用另一把密钥签署 SBOM 证明、部署与回退回执。身份字段是系统对动作与账号的归属记录，签名人是相应服务。
- 同一 event_id 的相同记录只计一次，冲突失败。Token 使用有符号整数按项目、模块、Spec、贡献者复算。演练单位仅供演示工作量。账本遵守事件追加规则，网页不允许编辑余额。
- Docker 可能用配置、镜像清单或 OCI 索引的摘要作为镜像 ID。工坊按发布回执中的摘要读取 Registry。遇到多平台索引时，按实际操作系统和架构选出唯一的运行镜像，排除构建证明，再检查子清单的大小、类型和摘要。报告中的 `registry_chain` 记录本地受测镜像匹配了哪一层。回退时还要核对旧镜像的摘要、版本接口和提交。SBOM 结合 Syft 及 Cargo.lock 依赖图，未知许可证在交付物中列为 NOASSERTION。
- 独立读回以签名观察记录保存事件 ID、发送者、服务器时间和评论引用。离线核验能确认签名内容和交付物一致。服务器的实时留存情况需在授权项目中再次读回。
- 操作凭据只由本机操作员使用。验收工作表按条目版本追加修改历史。程序验证结果与双方填写的验收结论分别保存。
