# 验收手册

## 验收范围与结论

这份手册说明如何从一次工坊运行中收集可独立复核的结果。仓库提供[通用工作表](../acceptance/worksheet.json)和[五组示例输入](../acceptance/fixtures/README.md)。实际使用前，先约定复核范围、身份、输入版本和摘要。演练和真实联调分开记录，自动检查通过后仍需人工确认。

| 范围 | 工坊与 Hagency 的对应能力 | 现场证据 |
| --- | --- | --- |
| 1. 协作入口与任务 | Space 内频道单入口、线程、看板原卡、固定 Supervisor | 根事件 ID、任务 ID、看板 ID、评论和结果附件 |
| 2. 两个 Git 后端 | 只读基线、任务分支、提交、PR、平台状态、Release | 两个平台上可独立打开的真实链接，保留 PR 头、合入树和发布提交之间的核验记录 |
| 3. 软件工坊流程 | PRD、Spec 审批、模块、受限并发、冲突处理、测试、独立审查、重试限制与人工恢复 | 审批请求及答复、执行日志摘要、报告、审查结论、异常测试 |
| 4. Linux CPU | 受控执行节点、固定实现者和审查者、Docker / Buildx | 机器和运行时信息、模型配置标识、工具版本、实际执行记录 |
| 5. 身份、记忆、Token | 关键事件签名、Git JSONL 检索、按 ID 去重和四维复算 | 受信公钥、原始事件、身份引用、错误样例、复算输出 |
| 6. 部署与大屏 | 受测镜像、安装脚本、SPDX、签名回执、回退、Chrome 实时大屏 | 版本与健康接口、不可变镜像引用、回退前后回执、屏幕记录 |
| 7. 五个示范项目 | [项目指南](demos.md) 中的五类项目 | 五个不同的验收编号、独立黑盒结果及同一批次的清单 |
| 8. 演示环境与文档 | Hagency 桌面、独立工坊与 Chrome、源码、操作及 AIGC 指南 | 现场桌面操作、使用版本、可复验压缩包、交付记录 |

### 三个检查点

1. 准备阶段登记仓库权限、Linux 硬件与网络、镜像来源、密钥负责人、回退目标、模型、客户端和测试材料版本。时钟同步状态为 `unverified` 时需要单独核实。
2. 选择一个已授权的后端跑通完整流程。复查测试、审查、部署、原任务读回及问题清单。需要单独归档时，按下文导出单项目 Beta 包。
3. 做跨平台验证时，分别在 GitCode 和 GitHub 检查真实记录。工作表提供 60 个示例检查项和 10 个批次字段，适合逐个记录五个项目的结果、待处理问题和复验依据。

## 生产任务的验收顺序

先按[生产接入手册](production.md)核对仓库基线、独立身份、当前工作空间与任务库，按[五项业务需求](product-scope.md#软件工坊)从第一个项目开始。每次批准只对当前 Spec 有效。保留原线程与任务卡、测试报告、审查结论、发布材料、实际业务操作、部署、回退和恢复凭证。后续项目引用前面项目的真实标签和事件。逐条填写[现场复核单](../milestones/rollout.md)。

| 屏幕或记录 | 可以核对 | 还须另查 |
| --- | --- | --- |
| 运营发布页 | 已发布版本、来源状态、最新有效采样和趋势 | 操作员从文字需求生成、修改和发布，连续刷新及指定设备上的渲染 |
| 项目交付页 | 历史版本探活、基线审阅和归档证据 | 当前任务的确认、分工、角色签名与新版本 |
| 工坊监控 | 正式任务绑定、执行与回放 | 未接入时先核对协调端、授权和任务库。无真实任务时保留空状态 |
| 静态检查、AEL 与部署资格测试 | 对应提交、声明、设备或样例的结果 | 对原需求完整流程的独立读回、业务验收和现场签收 |

## 隔离环境的完整重演

先按[部署手册](operations.md)建立专用的 `workshop.py init` 实例，执行前核对当前环境和磁盘。完整重演会在该实例里创建任务、发布到本机 Registry 和更新示范容器，不能指向共享展示实例。普通验签用户只需根目录 `./verify.sh`。

```sh
python3 -B scripts/rehearse.py --home "$GITFAB_HOME" --output var/drill-01
```

脚本依次做预检、五次主任务、独立安装检查、测试身份审批异常、第二次部署及回退。执行完再做事件篡改、账本、黑盒、看板幂等和越权拒绝检查。最终生成 `suite/`、`evidence/`、`board.json`、`reports/` 与执行检查点。失败返回非零。先核对现场状态，修复可重试问题后用相同参数附加 `--resume`。无法判定外部操作是否已生效时会停止等待对账。不要手改事件、检查点或预期结果来获得通过。

只复测已部署的结果，使用下列命令。它需要同一套正在运行的服务和原目录，不会新建项目或请求回退。

```sh
python3 -B scripts/recheck.py --home "$GITFAB_HOME" \
   --suite var/drill-01/suite --reports var/rechecks-01 \
   --bin-dir "$GITFAB_BIN_DIR"
```

## 演示主线

1. 在私有项目中预先展示批准的输入、服务端与客户端版本、预检、上个可用版本和回退目标。选 DEMO-01 演示完整路径。桌面端打开项目房间和看板，Chrome 打开工作台和大屏。现场讲解前确认两个窗口能看到同一个项目。
2. 正式运行先启动监听命令，再由指定 Human 发起新消息，例如 `@gitfab_coordinator DEMO-01 按本次冻结 PRD 实现健康与版本接口，校验错误配置并交付可回退镜像。` 只提及协调者。检查一条根消息只建一张卡。打开 Spec，确认版本、摘要、仓库、用例和批准人。
3. Human 在原审批卡执行确认。检查执行者、审查者、模块、分支与状态。浏览 PR 的差异、对应提交和测试报告。核对 Reviewer 所见 SHA、报告摘要和已批准 Spec 三项一致。无平台 CI 时展示真实的 none。
4. 查看签名、Token、Release、安装脚本、SBOM、部署回执。在原看板卡由第二个成员读回链接并下载索引。打开 Chrome 大屏观察当前任务，检查 `/health` 和 `/version`。指定项目另跑新版本并回退，确认旧服务和版本恢复。
5. 在工作表逐行填写结果和证据。导出本批次 JSON、缺陷清单、审计材料与交付版本。协商确认后放入受控归档。要保留旧表副本，避免将测试输入当成签收意见。

### 已用尽返工次数的演练任务

若隔离演练的实现连续三次被拒，任务在两次返工后转人工，当前批次命令返回非零。先复核原任务、测试、审查及未发布状态，再修复已确定的问题。不得篡改数据库、删掉失败记录或再次自动放行该任务。

若确需替换这一条已停止的演练主任务，可运行 `python3 -B scripts/rehearse.py --home "$GITFAB_HOME" --output var/drill-01 --resume --replace-rejected "$STOPPED_ID"`。此入口只接受执行记录、指定 ID、原签名、房间和终态均通过核对的专用隔离实例。将使用同一组冻结 PRD、夹具和基线另建新任务，保留原任务的告警、三次测试、三次拒绝及不成功报告。已发布的任务、来源不明的请求、待回写状态和正式环境均不能使用这个入口。

交付包若含 `repeat/observations/rejected.json`，可按任务 ID 在 `repeat/observations/rejected/` 查看独立事件、失败报告和审查记录。`verify.sh` 同时验证签名、三轮提交和判定、两次返工及停止后未出现发布事件。失败任务不计入五个主版本、回退和交付账本的汇总。

## 脚本入口

```sh
./acceptance/preflight.sh --require-live
./acceptance/run-project.sh DEMO-01 --backend gitcode --require-live
./acceptance/run-project.sh DEMO-02 --backend github --require-live
./acceptance/run-project.sh DEMO-03 --backend gitcode --require-live
./acceptance/run-project.sh DEMO-04 --backend github --require-live
./acceptance/run-project.sh DEMO-05 --backend github --require-live
./acceptance/verify-events.sh --negative
./acceptance/verify-ledger.sh DEMO-05
./acceptance/verify-release.sh DEMO-01
./acceptance/verify-blackbox.sh DEMO-02
```

- 以上是正式配置示例，逐条运行。DEMO-05 暂按 GitHub 分配，以确认的仓库为准。`run-project` 等待此命令启动以后的新任务。使用已有任务时追加 `--run gf-…` 并保留事后复核标记。仅在隔离环境中，可将 `--require-live` 替换为 `--lab` 来创建测试请求和审批。
- `--timeout` 指定等待秒数，默认 1800。`--reports` 可选择新的报告目录，默认 `$GITFAB_HOME/acceptance`。每条命令使用独立的 `ac-…` 编号。查看开始/结束时间、环境、脚本和二进制摘要、commit、failure_stage 与退出码。预检不会宣称已获得写入权限。
- 真实回退涉及运行中的服务，先确认上一健康版本和目标。用 `GITFAB_LIVE_WRITE=authorized ./acceptance/rollback.sh DEMO-01 --run "$NEW_RUN"` 请求回退。`NEW_RUN` 为最新可回退版本的任务号。无历史记录时先建立已确认可运行的基线并记录回执。

## 必测异常

| 用例 | 操作及期望 |
| --- | --- |
| 重复建单、成员权限 | 重发相同操作只返回原 ID，同键不同正文被拒。非项目成员读写均失败 |
| 批准前停住 | 未确认、来源不匹配、摘要被改或操作员试图越权时不得开始执行 |
| 拒绝与修订 | 退回并生成新版本，提交旧响应无效，确认新版本后只派工一次 |
| 独立审查 | 首次拒绝后允许最多两次自动返工。再次拒绝转人工。blocked 不直接发布 |
| 进程中断 | 未决外部动作需复核。重复启动第二个写进程会被拒，已完成记录可读回 |
| 标签 / 证据漂移 | PR 头、提交、报告或已批 Spec 变化时不能直接发布。修改包、事件正文、签名或替换公钥均应失败 |
| 账本 | 重复事件去重、同 ID 不同内容报冲突、非法数字失败、错误签名无有效总额 |
| 回退 | 新镜像部署后还原上个已确认版本，核对 commit、镜像、SBOM、健康和签名回执 |
| 环境串用 | 演练配置加 `--require-live` 必须失败。真实配置不能使用测试身份自动批准 |

## 单个项目的 Beta 阶段复核

第一次正式联调可以只选一个已经获准的后端。执行 `preflight.sh --require-live` 后用 `run-project.sh DEMO-01 --backend gitcode --require-live` 等待新请求。把两次命令的报告写入同一个目录。用 run-project 返回的 `ac-…` 验收编号进行归档，区别于 `gf-…` 任务号。

```sh
# 从报告读取验收编号，替换为本次 run-project 报告的实际文件名
REPORT="$GITFAB_HOME/acceptance/ac-xxxx.json"
CASE_ID=$(python3 -c 'import json,sys;print(json.load(open(sys.argv[1]))["acceptance_run_id"])' "$REPORT")
python3 -B scripts/export_case.py --id "$CASE_ID" --reports "$GITFAB_HOME/acceptance" \
  --out var/beta --require-live
# 将 ac-… 目录复制到授权的复核环境，保留原目录名，受信公钥通过独立渠道取得
python3 -B scripts/export_case.py --offline "var/beta/$CASE_ID" --keys /path/to/trusted-keys --require-live
```

该命令读取成功的 run-project 报告和对应的较早预检，再次核对房间与看板，生成带签名清单、证据和摘要的独立阶段包。不会发起实现、创建 PR、发布或回退。在本机提前演练可省去 `--require-live`，结果保留演练标识。开启该参数会拒绝测试身份、历史任务的事后复核和非原生 Linux x86_64 记录。

`beta.json` 记录任务来源及两次观察的摘要。`beta_acceptance` 保持待确认。人审 Spec 与双方确认阶段成果是两个独立动作。阶段包不替代回退测试、五项目总验收和送达记录。

## 真实仓库与隔离房间联调

外部联调可以在独立的 Hagency 房间逐项确认 Spec，让 Linux Runner 连接真实仓库和模型。开工前记录仓库可见性、分支、基线和测试身份。不要复用生产房间、个人任务或签收人凭据。执行时由测试人员逐张核对并回应审批卡，拒绝后只接受新版本。禁止把自动代批接入产品的正式流程。

`--require-live` 在执行命令中检查运行模式、Matrix 回写和原生平台，不能独立证明操作人的真实身份。单项目 Beta 导出额外检查已签名任务里的发起人和确认人，拒绝随包内置的实验账号。其余账号的归属仍须双方核实。使用测试身份生成的五项目证据按外部联调留档，保留初次失败、人工恢复、既有任务复核和最终回退各自的报告。

## 证据归档

```sh
python3 -B scripts/verify_suite.py --home "$GITFAB_HOME" --bin-dir "$GITFAB_BIN_DIR" \
  --output var/suite-01 --runs "$A1" "$A2" "$A3" "$A4" "$A5" \
  --rollback "$B1" --rollback "$B2" --rollback "$B3" --rollback "$B4" --rollback "$B5"
python3 -B scripts/evidence.py --suite var/suite-01 --out var/evidence-01 \
  --home "$GITFAB_HOME" --reports "$GITFAB_HOME/acceptance" --bin-dir "$GITFAB_BIN_DIR"
```

A1 至 A5 为验收主版本任务，B1 至 B5 为部署另一个版本后回退到对应 A 版本的任务。示例展示加强核验的完整归档，要求五个回退结果。单个项目的 Beta 检查可直接从 Web 导出独立任务包及索引。环境差异、PRD 状态、外部服务阻塞和异常复测需单独记录。

`evidence/index.json` 将项目映射到 `ac-…` 目录。先看 `summary.md`，再看 `preflight.json`、`acceptance.json`、`matrix-anchors.json` 和 `handoff.json`。`delivery.tar.gz` 是原始签名包，`rollback/` 是关联的第二个任务。`events.jsonl` 为完整事件流，拆分视图保留原签名。`token-events.jsonl` 复用已签名的记忆事件，同一事件只能计一次。

```sh
# 在交付包根目录执行，BIN 设为 bin/macos-arm64 或 bin/linux-amd64
"$BIN/gitfab" check-manifest evidence --keys trusted-keys
"$BIN/gitfab-platform" check "$CASE/delivery.tar.gz" --keys trusted-keys \
  --index "$CASE/handoff.json" --anchors "$CASE/matrix-anchors.json"
"$BIN/gitfab" verify --keys trusted-keys "$CASE/events.jsonl"
"$BIN/gitfab" ledger "$CASE/token-events.jsonl"
"$BIN/gitfab" verify-sbom --keys trusted-keys "$CASE/sbom.spdx.json"
```

`CASE` 是所选 `evidence/ac-…` 子目录。请从另一可信渠道取得公钥或指纹。随包公钥仅提供复核便利，单独使用无法证明发件人身份。演练包的 `observations/journal.json` 保存每次已观察到的 Git 提交号及两个 JSONL 文件的对象 ID、长度、SHA-256。复核程序按所记录的边界从最终内容逐段重算对象 ID 和摘要，拒绝历史段落被更改或丢失。这里保存的是工坊签名的观察结果，完整提交历史由原实例的私有 Git 仓库持有。若多个状态在一次 Git 写入中落盘，提交数会少于事件版本数。

同时传入 `--index` 和 `--anchors` 才会检查完整的 Matrix 读回。程序按归档时的任务版本核对 Spec、PR、测试与发布链接，接着核对房间、需求人、批准的卡片和确认事件。每次已发布变更的版本、动作、话题消息与任务评论也必须一致。若只验证归档或索引，结果不包含第二位成员的读回验证。

### 批次版本与复验

离线包中的 `materials.md` 汇总五份 PRD、脚本包、夹具、事件数据规则和样例、公钥、开源软件六组材料。`materials.json` 列出每个文件的路径和 SHA-256，并按验收编号记录各次命令对应的启动脚本、执行脚本和四件程序的摘要。`verify.sh` 会从头重算，核对两套目录中的签名包和工作报告，并按任务重新生成事件、测试、代码差异、SBOM 及部署记录，检查逐字节一致性。

重点核对以下三项。

1. 主目录是运行中工坊的展示批次。`existing_request` 表示使用指定任务号做的事后复查。复查沿用原执行的结果、回退回执和时间。表中标注历史版本的命令保留了当时程序的摘要。
2. 交付包若包含 `repeat/`，其中是另一套本机房间和密钥下由 `run-project.sh --lab` 新建任务的记录。`loopback_fixture` 表示审批来自测试身份。离线校验会要求两批任务、命令编号和公钥互不复用，五组冻结输入和测试规模相同，并核对独立重演使用随附的验收入口、执行脚本与二进制文件。双方人工签收仍待进行。
3. `repeat/suite/public` 只含另一实例的公钥。可用 `./verify.sh --keys /path/to/main-keys --repeat-keys /path/to/repeat-keys` 指定从可信渠道取得的两组公钥。旧回退报告供追溯，正式验收以当次冻结的版本执行并独立保留。

签名清单不覆盖后续人工填写内容，导出工作表后应另行受控归档。
