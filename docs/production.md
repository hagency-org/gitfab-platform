# 从 Hagency 需求到五个项目的正式发布

在 GitFab 使用 agent-spec 2.0。把本文件当作操作手册。实际进度以独立签名记录和 [线上复核单](../milestones/rollout.md) 为准。浏览器预览、演练和人工验收分别留档。

在同一台协调机上，运维人员可使用 [Matrix 只读 MCP 查询](matrix-mcp.md) 复查工作空间和一条已确认任务。没有配置 MCP 的工坊仍然沿用原来的审批方式。

协调服务与 Linux 分机运行时，在执行机使用[现场复验命令](field-check.md)逐项重跑已经部署的版本。保留一次完整现场执行与其他项目的当次脚本输出。

## 1. 确认操作边界

| 位置 | 职责 | 留在本机的权限 |
| --- | --- | --- |
| 原生协调服务 | 在指定 Hagency Space 发现已授权项目房间，收发任务及确认卡片，保存流程数据库与附件 | 独立协调账号、第二成员读回凭据、工坊签名私钥 |
| 代码工作站 | 绑定五个仓库，检查合入记录，执行受控 Git 操作，组装操作输入 | GitCode 与 GitHub 访问凭据、独立看板签名私钥 |
| Linux x86_64 执行机 | 按固定镜像离线检查源代码，构建部署、探活及回退，提供五种受限操作 | Runner 签名私钥、容器引擎和本地镜像仓库 |
| 私有交付页面 | 只读核对证据和调用当前版本允许的操作 | 独立公钥和 mTLS 客户端证书 |

协调服务与交付页面可在同一台 Mac mini 以不同目录、进程运行。容器只在 Linux 启用。保留 Hagency 的身份和授权机制。项目不指定大模型、个人工作目录、操作系统品牌或第三方技能。

准备四个不同的 Matrix 身份。项目确认人持有需求决策权，协调账号负责路由，另两个身份负责实现、审查。角色必须在当前项目的实际授权范围内，本地或资源池 Agent 都需要通过 Hagency 的可用性和权限检查。直接提及实现者可能在工坊之外单独启动一次执行。提交需求时只提及协调账号。给不同的团队或权限范围配置独立的目录、角色、公钥和访问控制。

## 2. 固定业务基线

先用代码平台逐仓核实已发布来源、基线 PR、审核和默认分支。保留首版发布标签的祖先关系，合入后核对 PR 头、合入树和 main 的提交，避免使用截断历史的压缩合并。恢复标签、当期需求和上线版本分别可追溯。

1. 取得原始签名交付中的 PRD 摘要，保留 `PRD.md` 与已发布版本。核对 `specs/next.md` 和 `milestones/delivery.md`。
2. 使用下列命令为每个项目产生一行固定的项目输入。`COMMIT` 是已核实的默认分支完整提交。`PORT` 沿用同一项目在执行机上的回退基线端口。由管理员从受信来源提供这些变量。命令示例中的所有路径均使用绝对路径，输出放在仓库之外。
3. 在同一版本的工坊和 Linux 执行机上核对原始兼容性测试、可复现的开发前失败及受保护用例指纹。未合入 PR 只允许执行准备性检查。

```sh
umask 077
python3 -B scripts/production.py "$CODE" --project "$ID" --backend "$BACKEND" \
  --repo "$SLUG" --commit "$COMMIT" --prd-digest "$APPROVED_PRD" \
  | jq --argjson port "$PORT" '.[0].port = $port' > "$WORK/$ID.json"
```

对没有开通平台流水线的 GitCode 仓库，在生成项目输入时显式选择独立 Linux 节点。项目策略、受保护的验证用例及源码摘要都会随 Spec 一同确认。示例沿用上面的变量。

```sh
python3 -B scripts/production.py "$CODE" --project "$ID" --backend gitcode --gitcode-linux \
  --repo "$SLUG" --commit "$COMMIT" --prd-digest "$APPROVED_PRD" \
  | jq --argjson port "$PORT" '.[0].port = $port' > "$WORK/$ID.json"
```

将五个已核对的项目按 01 至 05 合并为目标清单，在持有仓库访问凭据的代码工作站执行。

```sh
jq -s 'add' "$WORK"/DEMO-0[1-5].json > "$WORK/targets.json"
python3 -B scripts/preflight.py "$WORK/targets.json" --inspect-tree \
  --bin-dir "$BIN" --out "$WORK/baseline.json"
```

任何新的基线、用例、受保护文件或工具镜像都需要重新核对。不要编辑证据使预检通过。

### 复装 Linux 项目检查镜像

在 Linux x86_64 执行机上准备[固定版本的工具和 Rust 组件原包](agent-spec.md)。下面的 `ARCHIVES` 指向受信目录，`WORK` 用于存放新的复核结果。只将这四份原包、Dockerfile 和工具检查脚本放进构建目录。应用源码、工作站配置和凭据留在目录外。

```sh
set -eu
umask 077
context=$(mktemp -d "$WORK/project-runner.XXXXXXXX")
cp ci/project-runner/Dockerfile ci/project-runner/verify-tools.sh "$context/"
cp "$ARCHIVES/gitfab-assurance-linux-x86_64.tar.xz" "$context/"
for component in cargo rustc rust-std
do
  cp "$ARCHIVES/$component-1.100.0-x86_64-unknown-linux-gnu.tar.xz" "$context/"
done
docker buildx build --network=none --platform=linux/amd64 --load \
  --provenance=false --sbom=false --iidfile "$context.id" "$context"
candidate=$(cat "$context.id")
docker run --rm --network=none --pull=never --read-only --cap-drop=ALL \
  --security-opt=no-new-privileges --user=65534:65534 \
  --entrypoint=/usr/local/bin/gitfab-check-tools "$candidate"
```

基础镜像首次使用时需要取得 Dockerfile 指定的摘要。构建步骤和工具检查均关闭网络。工具包的 `BUILD` 声明要求 glibc 2.39 或更高版本。旧版 Bookworm 镜像中 agent-spec 可能打印版本，但 AEL 无法启动。新镜像在最终运行用户下核对 glibc、Rust、agent-spec，并实际执行 `ael assurance --evidence-schema` 核对固定输出的 SHA-256。工具更新时复查来源、锁文件和格式差异。

将候选镜像 ID 和各仓库的基线提交传给 `scripts/project_ci.py`，在新目录保留每项的回执与日志。逐项复核后，在新批次的工作站和执行机配置中使用同一 ID。进行中的任务继续使用原有配置。不得把新回执配到旧镜像上，或将本地复验等同于平台 PR 状态。这里构建的是验证环境，应用发布时仍单独生成 SBOM 和签名。

### 复核基线 PR 的外部检查

每个候选项目分别准备基线配置、Git 工作目录、受信任的 Linux 测试镜像摘要和原始项目回执。工作站使用 `GITFAB_GITHUB_TOKEN_FILE` 或 `GITFAB_GITCODE_TOKEN_FILE` 指向本用户可读的私有令牌文件。凭据留在工作站。在对应项目的 PR 号和来源分支上运行以下只读命令。

```sh
python3 -B scripts/check_observation.py "$CODE" --project "$PIN" \
  --receipt "$CI" --image "$IMAGE_DIGEST" --pr "$PR_NUMBER" --head "$HEAD_BRANCH"
```

命令复算源码指纹、核对测试结果，在读取检查前后确认同一个 PR 和候选提交。成功返回的 JSON 对应私有交付索引中该项目的 `observation`。审阅后将原始回执作为同一项目的 `ci.json`，更新整份索引的观测时间，签署并复验完整清单。读取不完整或项目变化时应重新取数。命令成功只表示取得了观测记录，仍要核对实际检查状态。

- GitHub 的原生流水线和 `gitfab/linux-project` 分栏显示。外部检查取该提交最新的同名状态，核对 PR、仓库、结果与完整回执摘要。重跑时即使源码相同，日志耗时也可能改变摘要。收到“尚未匹配”时先查清对应批次，复核不会修改平台状态。正式任务在请求独立审查之前和发布之前各复查一次。合入记录的 `github_check` 保留状态号和回执摘要供离线复算。
- GitCode 原生策略同时读取 [PR 汇总状态](https://docs.gitcode.com/docs/apis/get-api-v-5-repos-owner-repo-pulls/)和[逐次运行记录](https://docs.gitcode.com/docs/apis/get-api-v-8-repos-owner-repo-actions-runs/)。PR 允许合并、工作流语法正确和 Linux 测试通过分别记录，任何一项都无法单独证明平台 CI 通过。

### GitCode 与独立 Linux 节点

没有开通 Actions 的项目使用 `gitfab.project.gitcode-linux.v1`。使用同一份项目输入更新协调端、工作站与 Linux 节点。操作者在需求卡核对“由独立 Linux 节点执行测试”后再确认。原生策略的仓库查不到运行记录时会按原约束暂停，无法自动切换。

1. 工作站核对锁定的分支和 GitCode PR，Linux 节点在隔离环境运行 agent-spec 2.0、原有业务测试、增量前后对照及黑盒用例。检查源码、报告和固定测试镜像的摘要。
2. 工坊在请求独立审查前两次读取 PR 详情，核对仓库、编号、分支、提交、合入条件和当前审查。缺少记录、审查待处理、明确退回或冲突会阻止通过。未分配平台审查人的状态为 `none`，仍须由工坊指定的另一位 Reviewer 对实际差异和同一份测试报告作出结论。
3. 按仓库权限正常合入。工坊在发布前再次读回合入结果，核对 Git 与 API、合入历史、源码树及对应的 Linux 回执。交付包保留两次核对的 `gitfab.gitcode-linux.v1` 记录。检查结果来自受信执行端，经工坊签名归档，`checks` 保持 `none`。看板分别列出测试、审查和合入状态。
4. 复核基线时按下方命令读取候选分支和固定回执，去掉 `--diagnose-gitcode`。输入项目使用同一独立验证策略。命令只查询 PR，不触发工作流或回写状态。合并条件、回执和源码不一致时不得发布。

[独立验证的里程碑](../milestones/gitcode-linux.md)保留真实现场核对项。

### GitCode 原生流水线的上线依据

基线 PR 一直显示「未回报」时，用同一份已固定的源码、项目和 Linux 回执运行只读诊断。该模式会额外读取[仓库工作流列表](https://docs.atomgit.com/docs/apis/get-api-v-8-repos-owner-repo-actions-workflows/)，在读取前后核对 PR。保留输出供排查，不把它放进交付索引。

```sh
python3 -B scripts/check_observation.py "$CODE" --project "$PIN" \
  --receipt "$CI" --image "$IMAGE_DIGEST" --pr "$PR_NUMBER" --head "$HEAD_BRANCH" \
  --diagnose-gitcode
```

| 诊断字段 `reason` | 下一步 |
|---|---|
| `no_workflows` | 仓库列表为空。按[快速开始](https://docs.atomgit.com/docs/help/home/org_project/pipeline/quick-start/)和[项目设置说明](https://docs.atomgit.com/docs/help/home/org_project/pipeline/writing-pipelines/workflow-file-location-structure/)核对使用资格、项目开关、默认分支和 Runner。无法仅凭列表推断权限。 |
| `alternate_path`、`delivery_not_listed` | 核对平台识别的目录和受保护的 `delivery.yml`。项目使用 `.gitcode/workflows/`，诊断另列 `.atomgit/workflows/` 的发现结果，不自动切换目录。 |
| `no_pr_runs`、`different_commit`、`different_trigger` | 对照 PR 编号、当前完整提交、源分支、目标分支和事件类型。 |
| `ambiguous_runs`、`running`、`not_completed` | 检查最新运行是否唯一、是否已结束及失败原因。 |
| `aggregate_pending`、`aggregate_failed` | 交付工作流结束后另查 PR 汇总结果和其他必需检查。 |
| `matched` | 本次读取与正式判定一致。移除 `--diagnose-gitcode` 重新读取正式观测，仍要经过审查和合入复核。 |

命令成功退出表示诊断已完成。响应不完整、来源提交改变或回执错误时会停止，不返回诊断。大于 100 条工作流的仓库可使用原始核对命令，不受诊断模式列表长度限制。

在等待工作流被发现时，可离线排查后续的工具下载和测试准备。将 `CODE` 指向本次 PR 的干净检出目录，`ID` 和 `SLUG` 取自该项目配置，`ARCHIVES` 指向前述四份原包的目录。

```sh
python3 -B scripts/gitcode_assets.py "$CODE" --project "$ID" --repo "$SLUG" --archives "$ARCHIVES"
```

[预检脚本](../scripts/gitcode_assets.py)读取当前模板的工具步骤和 CI 脚本声明，按执行机 Dockerfile 核对四份原包的 SHA-256，再比对工具包清单与项目 `Cargo.lock`，检查 `delivery` 里程碑和测试标记的对应关系。它不执行项目代码，不校验通用 YAML 语法，也不产生验收回执。

工作流开始运行后，若 `ci/linux-tools.sh` 下载失败，按输出标签核对**该项目**的 Release 是否具备全部四份附件，以及作业令牌能否读取。预检通过不能证明平台已经发现工作流或允许下载。

交付页和正式任务按同一规则检查。用 PR 编号查询运行记录，核对当前仓库、目标分支、源分支和完整提交号，只认本项目受保护的 `.gitcode/workflows/delivery.yml` 产生的 `MR` 事件。手动运行和推送记录可以排障，不能证明 PR 检查已完成。

同一提交重新执行后，按同一工作流的 `run_number` 取最新一次。只有运行状态为 `COMPLETED`、PR 的 `pipeline_status` 明确成功且数据完整时才能通过。编号重复、工作流身份不唯一、记录不完整或读取时分支变动都会中止复核。单个 PR 返回超过 100 条运行记录时当前版本也会停止，避免只读第一页就放行。

1. 在「核验证据」查看平台状态和记录时间。若未回报，在仓库的流水线页核对服务权限、默认分支文件、PR 触发规则及目标分支。若平台只显示其他任务或旧提交，保留其原始记录并检查本次 PR。待平台补全记录后重新取数。
2. 正式审查前，工坊把查到的工作流、运行 ID 和本地回执摘要写入 `review-<轮次>.json`。缺少当前检查会等待人工恢复，确认检查通过后在原线程恢复审查。无需为了重试读取而重新派发开发。
3. PR 合入后，工坊在创建发布前再次读取。仅允许同一次合格运行或同一工作流针对同一提交的较新合格运行。把本次证据写入 `integration.json`。两份记录中的 `gitcode_check` 均由工坊生成，Linux 回执摘要由工坊独立计算。归档验签时重新核对它们与 PR、源码和回执的对应关系。

可运行 `agent-spec verify check-binding` 复测读取、等待、发布拦截和归档规则。该命令使用隔离测试数据，线上核对仍需保留原始 PR 与流水线记录。

## 3. 连接项目和角色

以 [Space 配置示例](../config/space.example.json) 为起点。正式服务使用 `ui_only=false`，实际空间、项目、两名授权 Agent、隔离的工作目录和与 Linux 一致的仓库配置。凭据文件仅授予服务用户读写权限。令牌、内网地址、SSH 私钥及个人路径均不进入业务仓库。复制经过验证的基线摘要和 Runner 公钥到协调主机。选择新的 `COORD`，不要复用历史演练数据库。

```sh
python3 -B scripts/live_setup.py --home "$COORD" --config "$PROFILE" \
  --baseline "$WORK/baseline.json" --runner-public-key "$RUNNER_PUB" --bin-dir "$BIN"
"$BIN/gitfab-platform" --home "$COORD" preflight
"$BIN/gitfab-platform" --home "$COORD" roster
python3 -B scripts/courier.py export --home "$COORD" --bin-dir "$BIN" > "$WORK/worker.json"
```

导出与运行时均设置 `GITFAB_PROJECT_CI_IMAGE` 为已复核的 Linux 工具镜像 ID。导出的 `worker.json` 只含配置和公钥指纹。工作站需要该文件和独立核实的两个公钥。Linux 的 `runner.json` 绑定相同项目和镜像，执行机保留原来的部署实例标识、端口和历史回执。各节点使用同一份发布代码。

- 协调主机的固定 SSH 命令运行 `scripts/courier.py endpoint`。工作站通过私有可执行文件 `GITFAB_OFFICE_TRANSPORT` 连接这个命令。
- 工作站的另一个固定命令 `GITFAB_RUNNER_TRANSPORT` 仅连接 `scripts/linux_worker.py`。使用严格主机密钥核对，按主机单独选择密钥。交付网页无权选择 SSH 主机或命令。
- 先在工作站执行 `python3 -B scripts/courier.py probe --home "$WORKER" --bin-dir "$BIN"`，比对主机、项目和签名指纹。探测成功不代表角色有授权。
- 确认身份、凭据、默认分支、模型与费用授权后，协调进程使用 `GITFAB_DISPATCH=private` 和 `GITFAB_LIVE_WRITE=authorized` 运行 `gitfab-platform --home "$COORD" serve`。代码工作站使用同样的显式写权限运行 `python3 -B scripts/courier.py serve --home "$WORKER" --bin-dir "$BIN"`。工作站不设置 `GITFAB_DISPATCH=private`。监控两端错误和访问范围。首次同步建立游标，收到就绪信号后再发新消息。

### 核对协调账号和分工

同一 Space 需要分房间审查时，在初始化前指定 `hagency.review_room`，然后重新核对执行节点配置。详见[双房间分工和实测步骤](review-room.md)。

DEMO-02 可以把签名的 [Chromium 复验](task-browser.md)作为独立审查的前置条件。先在工作站固定观察公钥，并在测试结束与领取审查任务之间留出采集时间。

DEMO-05 合入前，使用[签名账本输入](ledger-input.md)执行[「再次导入」浏览器复验](ledger-browser.md)。已登记的浏览器故障须经新提交、新镜像、独立审查和同条件复测解除。合入和发布仍须分别核对。

协调账号接收工作空间内的项目请求、同步看板并协调角色。项目确认人用自己的账号决定 Spec 是否生效，两者分别核对关键记录。工作空间关联一个 Hagency 项目。服务发现这个 Space 中符合条件的频道，按原频道、原讨论串返回结果，无需为每个频道建立一套配置。

使用 `gitfab-platform --home "$COORD" access` 读取当前配置的接入情况。也可将 `--access` 加到上面的 `live_setup.py` 命令，用尚未创建的临时目录做同样的核对。两个命令均不下发任务。`roster --all` 用于本机选择候选，其输出包含成员信息，勿放入交付目录。

| 读数 | 如何理解 |
| --- | --- |
| `common` 和 `eligible` | 双方已加入的项目频道数，以及其中符合私密策略和服务状态要求的频道数 |
| `candidates` 和 `pairRooms` | 在单个合格频道中去重后最多有几位候选，以及有几个频道至少具备两位候选 |
| `assigned` | 两个指定的不同角色同时满足条件的频道数。控制台仍应在实际下发前重新检查 |
| `reviewRoute.ready` | 仅在指定独立审查房间时返回。至少一个有效来源房间可向选定的审查房间派工。此时同房间的 `assigned` 为 0 |
| `production` | 本次检查所用的配置有五个生产项目。实际运行进程、费用、用户授权需要另行核对 |

如需在私有交付页展示，将 `access` 的 JSON 输出保存为 `board/access.json`。从独立核对的配置计算 `accessScope`，值为 `sha256:` 加上 `[去除尾斜线的服务地址, Space ID, 项目 ID]` 的 UTF-8 规范 JSON 摘要。核对成员及范围后，将该指纹放在 `board/index.json` 的 `accessScope`，更新时间 `observed`，重新签署整个清单，再执行 `gitfab check-manifest`。两项均可省略。页面对未取得和已过期的快照分别提示。应用的“重新探测”只更新运行状态。首次激活及更换身份时应重新核对签署的范围。

### 更新频道角色复核

原始清单保留采集当时的 `access.json`。需要在交付服务运行中更新人数时，运营人员可在受信主机单独签发角色复核回执。复核密钥只证明观察来源，不可授权、派工或审批。交付服务启动前在 `config/access.pub` 独立固定公钥，服务不读取观察私钥。示例假定 `$OBSERVER` 位于交付目录之外，`$SOURCE` 为已核对的工作空间配置，`$PORTAL` 为私有交付目录。

```sh
umask 077
"$BIN/gitfab" keygen --key-id access --dir "$OBSERVER"
cp "$OBSERVER/access.pub" "$PORTAL/config/access.pub"
```

首次配置或换钥时重启交付进程。建议在同一主机读取和签发，来源比签发主机快一分钟以上会触发校验错误。要更新人数，使用相同 Space 和成员身份，从受信配置直接传入最新的命令输出。每次重新读取都要保留上游失败状态。

```sh
set -o pipefail
"$BIN/gitfab-platform" --home "$SOURCE" access |
  "$BIN/gitfab-delivery" --home "$PORTAL" --record-access "$OBSERVER/access.key"
```

复核读取与正式派工使用不同的权限边界。核对程序只接受五分钟内、符合身份与范围的聚合计数，绑定当前看板摘要，拒绝旧时间、同一时间不同内容和密钥复用。它不会改写原始清单或给监控添加任务。签名文件保存在 `$PORTAL/access-<看板摘要>.json`。切换看板后重新复核。

交付页每次探测时只读取本机回执。已配置观察公钥且回执缺失、损坏或范围不符时显示无法核实。超过一小时提示重新核对。没有配置独立观察公钥的工坊继续使用原清单。复核成功不代表具备资源使用权，发起任务时仍要重新核验成员与角色。

### 在私有工作台查看正式任务

[项目交付与工坊监控](product-scope.md)共用一个私有端口。应用状态来自受限的 Linux 探测，归档来自签名清单，两者都可以在任务库未接入时独立核对。单独安装的运营编辑器不提供这些入口。

要显示实际派工，先在同一台协调主机配置正式工作空间，核对清单的 `accessScope`、协调与确认身份、五项仓库和两个角色。在首次归档前，将经过独立核验的 `worker.json`、`workshop.pub` 和 `runner.pub` 放入 `$PORTAL/config/monitor/`。工坊公钥必须与看板签名公钥不同。完成第 5 节的首次归档后，监控自动采用 `config/online/` 的正式信任配置。该目录已配置却缺少归档时仍然拒绝启动。

**历史演练和正式节点使用不同身份时**，保留 `config/runner.pub` 原值以复验历史签名。由运维通过独立渠道核对正式节点公钥，保存到 `config/live-runner.pub`。看板签名人在正式 Space 的 `index.json` 中写入 `liveWorker`，值为 `sha256:` 加上经复核的 `worker.json` 文件原始字节的 SHA-256 小写十六进制摘要，再签署完整清单。四个签名身份必须相互独立。监控和首次归档必须使用同一份文件，含末尾换行。更换配置时重新核对并签署，已打开的监控会拒绝读取变更后的配置。

共用执行机身份时保持原先的看板配置，同时省略 `liveWorker` 和 `config/live-runner.pub`。只增加其中一项会导致监控和导入失败。

「工坊已交付」按当前工作空间每个项目的最新正式任务计数，要求已经确认、部署健康且回写完成。「实例版本一致」核对交付页当前可操作的签名版本。归档前可操作的是历史版本。「基线已合入」核对五份基础 PR。「新回执已归档」只统计已按顺序导入的正式证据。点击项目的任务状态可跳转到该项目的监控页。历史回放隐藏当前汇总。

```sh
"$BIN/gitfab-delivery" --home "$PORTAL" --worker "$WORKER_ADDR" \
  --coordinator-home "$COORD" --port 17912
```

这里的 `WORKER_ADDR` 是安装了受限应用接口的执行机私有 IPv4 地址与端口。`COORD` 指向已有的正式配置、SQLite 任务库和公钥。启动时拒绝工作空间、项目、运行环境、角色和公钥不匹配的配置。监控用只读连接，无需签名私钥和登录凭据。浏览器不能指定文件路径、替换角色、发消息或批准任务。仅向本来就有权查看该工作空间的成员开放受控隧道。未带 `--coordinator-home` 时明确显示「尚未接入正式任务」，不会使用演练数据库。

从 `/monitor#DEMO-01` 切到任一项目。任务页只选该项目最近变更的一项任务，核验签名和计量后显示。超过 45 秒的任务数据和节点回报停止显示实时结论，应用探测 60 秒后失效。点击事件时服务端重算同一任务的历史版本，暂停实时刷新。切换项目或点击「返回实时」重新读取。若已有更新的任务取代所选任务，原回放请求会被拒绝。

### 验证节点与回放

在工作站将复核后的导出文件保存为 `$WORKER/worker.json`，两个公钥保存为 `$WORKER/keys/workshop.pub` 和 `$WORKER/keys/runner.pub`。Linux 上的 `runner.json` 可以从同一个已核实文件生成。下列命令在私有目录中新建文件，此时只准备公开配置，不复制密钥、令牌或 SSH 配置。

```sh
umask 077
jq -e '.mode == "live" and .platform == "linux/amd64" and (.registry | length > 0) and (.projects | length == 5) and (.nodes.image | test("^sha256:[0-9a-f]{64}$"))' "$WORKER/worker.json" &&
  (set -C; jq '{mode, platform, registry, projects, public_url, image: .nodes.image}' "$WORKER/worker.json" > "$WORKER/runner.json")
```

独立核对五个仓库、分支、提交、执行端口、发布仓库和镜像 ID，再用经过认证的连接传送至执行机的私有主目录。不要覆盖执行中的任务配置。同步原有固定测试和部署状态，在 Linux 的固定入口运行 `python3 -B scripts/linux_worker.py "$RUNNER_HOME" "$BIN"`。协调主机、工作站和执行机各自使用本机的程序目录。

工作站可调用 `python3 -B scripts/courier.py measure --home "$WORKER" --bin-dir "$BIN"` 单次测量完整路径。常驻 `serve` 在工作时也会探测，每轮结束后等 15 秒。协调主机用本机时钟计时，一次性随机数只供当次上报。超过 45 秒、项目或公钥变更、计时异常都会取消在线标识。Linux 仅核对固定镜像是否存在。若测量进程自身位于 tmux，只记录对应会话和窗格编号，无法据此判断其他 Agent 的运行状态。

打开协调服务 `/?view=monitor`，查看已核验的签名事件、任务耗时、工坊计量及部署回执。Hagency 的结构化等待、处理、投递、异常通知需要与原派工、线程、角色和第二身份读回一致。它们不能替代实现结果、审查或 Human 的决定。执行失败或结果不确定时先核对原任务，禁止依据单次离线提示重新派工。选择历史事件可以核对截至该版本的证据。此时隐藏实时节点、后续事件、当前投递错误与其他任务，点击“回到最新”恢复监控。交付页面和公开汇总页不提供审批入口。

## 4. 在 Hagency 逐项执行

确认人在工作空间的已授权项目频道中发送新消息，使用客户端实际的账号提及。以 `@协调账号 DEMO-01 核对当前运行版本和上一次签名发布的差异` 为例。查看原线程与项目卡片，确认实现者、审查者、需求版本、行为边界、用例、基线和摘要。在原审批卡确认当前 Spec。修改需求后重新确认新版本。不要把下载的预览文件、普通文本或旧审批用作授权。

新需求正文最多 3000 个 UTF-8 字节，大约可放 1000 个常用汉字。账号、项目编号和正文前后空白不计入。交付页的草稿旁显示字节数。合成提案、验收条件和角色后，正式 Spec 上限是 9000 个 UTF-8 字节。已授权的确认人在工坊就绪的项目频道发起新需求时，如果正文为空、含已知凭据标记或正文与规格任一超限，协调账号会在原讨论串提示「未创建任务」。不要把密码或令牌发到频道。修改后另发一条新消息，回复提醒不会启动任务。

| 顺序 | 正式业务动作 | 对照和回退 |
| --- | --- | --- |
| 01 | 期望提交只取自当前与前版回执，执行两个版本比较 | 正确区分相等和不同，回退后保留四项兼容检查 |
| 02 | 用两个标签页打开独立清单，输入中文任务，完成、筛选、再删除 | 服务端保留顺序，计数覆盖全量，筛选保留未提交的输入 |
| 03 | 从同一已发布的 PR 读取文档，检查错误和行号，修订重验 | CLI 与 HTTP 报告逐项一致，本地修订不冒充已提交文件 |
| 04 | 选 01 或 02 的前后发布标签，生成可下载的 Markdown | 核对完整祖先关系、变更与贡献者，重复生成正文和摘要一致 |
| 05 | 以 05 首次发布时已核验的 01 至 04 的计量记录做四维复算 | 重复输入只增加重复数，冲突、篡改、非整数各自拒绝，保留原始签名 |

实现、受保护测试、独立审查、合入和发布都要对应同一个受审提交。人工核对 PR 后按代码平台权限合入。明确区分原生 CI、外部 Linux 项目检查和实际测试报告。检查未回报时不宣称通过。用原线程支持的恢复操作推进等待合入的任务。各项目在继续下一项前完成一次实际回退和恢复，分别保存三个阶段的证据。

### 模块任务与重新投递

在交付页的项目链接末尾加 `/spec` 可直接查看草稿和分工，例如 `#DEMO-01/spec`。只读预览根据已核对的草稿与受保护用例生成。它没有工单编号、权限或审批状态。访问 `#DEMO-01/proof` 可核对同一项目的检查记录。

收到原确认人的有效授权后，工坊将本版 Spec、项目、实现者、审查者和验收用例固定到一个计划。主卡的五个一级子任务写入同一个 Hagency 项目，不要求在五个房间分别派工。能力由已绑定的固定分工提供，不按模型、设备或用户昵称猜测技能。

| 子任务 | 前置 | 执行和核对 |
| --- | --- | --- |
| 01 业务行为 | 本版确认 | 实现者完成新增行为，核对 `increment/behavior` |
| 02 边界与兼容 | 本版确认 | 同一实现者在同一个 PR 处理异常输入，核对 `increment/limits` |
| 03 基线与增量对照 | 01、02 | Linux 隔离执行原用例和增量对照。整组未过时不单列成功 |
| 04 独立审查 | 03 | 另一位 Agent 核对当前轮的提交、报告与 Spec。检查失败可先拦截或记录退回 |
| 05 发布与部署 | 04 | 等待人工合入。核对合入内容、发布、签名、部署和探活，回退后明确标记旧版 |

两个业务模块共用同一轮实现与测试。子任务标题、说明和状态由工坊同步，Hagency 的人工负责人字段沿用原有规则。人工拖动子卡不能触发执行或审批。超过看板评论容量时，主卡显示摘要与来源，原讨论串和审批卡保留完整原文。

正式任务在启动实现、审查、发布和部署前核对上一轮已回写的状态。工坊读取原频道的成员、批准事件、主卡及五个子任务。调用 Agent 前还要确认两个角色仍在场可用。核对未通过时会在模块区显示暂停提示，暂不启动该步骤，其他项目可以继续。恢复原有权限和卡片后，工坊会按原版本重新核对。更换角色需重新确认。临时暂停提示只用于当前运行，不写入签名历史，也不会增加调用次数。

协调账号提交，独立成员读回。创建响应丢失时沿用原幂等键，返工时复用原子卡。原关联、创建者、标题、标签、说明、状态或并发版本不一致时停止写入，排查项目权限、列容量和子卡后重试原投递。避免另建同名卡及修改本地绑定。签名证据包与回读记录共同核对子卡编号及计划摘要。

在工坊的“证据与账本”中可按子任务、Spec 与贡献者联合检索。也可使用 `module=card/behavior`、`card/limits`、`card/checks`、`card/review` 或 `card/delivery`。前三个筛选复用执行流水，跨查询应按事件编号去重。账本保持按原事件计量，不据此推算模型费用。旧演练任务没有生产模块，保留原显示。

[模块验收条件](../milestones/modules.md)覆盖本地状态、离线签名和故障注入。现场仍须独立见证真实投递、Agent 回复和回读。

### 仓库中可以看到哪些记录

基线与新代码按目标仓库的可见性对外提供。首次提交和返工的 PR 使用项目编号、轮次、被测提交、Spec 摘要和测试报告摘要。状态与结论仍需独立读取。发布时使用固定模板生成 Release 说明，从同一提交导出源码并在 Linux x86_64 上本地构建。模板不复制房间原文、审查理由、成员信息或工坊内的文件地址。已有远端发布不会随本次升级自动重写。合入前仍要审查将要推送的源码和其他仓库文件是否适合共享。

授权接收人在签名包中核对 `release.md` 的“我做了什么”、需求和审查意见，以及相应轮次的 `changes-N.diff`、`comparison-N.json`、`tests-N.json` 与 `review-N.json`。轮次文件从 0 开始编号。不要直接发布这个目录。工坊中记录的报告链接只用于权限范围内的成员复核。

在可信目录先验证公钥、签名及归档摘要，再将同一交付的 `install.sh` 和 `release.tar.gz` 放在一起。以普通用户在准备好 Docker 和两个基础镜像的 Linux x86_64 执行机上运行 `PORT=18080 sh install.sh`。脚本校验源码包后构建应用并绑定本机回环。监听端口默认为 8080，可用 1 至 65535 的十进制数指定其他可用端口，不加前导零。首次构建需要能获取固定的基础镜像。02 至 05 在复制项目源文件前，会按 `Cargo.lock` 获取缺失依赖。在受限现场提前准备构建缓存和镜像。正式编译在断网环境中执行。

在另一终端访问 `http://127.0.0.1:18080/health` 与 `http://127.0.0.1:18080/version`，逐项比对健康状态、版本和完整提交。按 Ctrl+C 停止前台临时容器。现场另需核对经过签名的运行环境探测、SBOM、回退和恢复，不能将本地重建的镜像当作已部署镜像。详见[仓库发布验收项](../milestones/publication.md)。

## 5. 导入正式结果

以下命令每个阶段重复一次。使用新的私有 `CASE`、`EXPORT` 和 `PACKAGE` 目录名。它们由命令创建。首先由协调服务通过另一位成员重新读回任务。导出的是原先附到看板的签名归档和本次独立读回，不再打包工作目录。

```sh
"$BIN/gitfab-platform" --home "$COORD" capture "$RUN" --out "$CASE"
"$BIN/gitfab-platform" check "$CASE/delivery.tar.gz" --keys "$COORD/keys" \
  --index "$CASE/handoff.json" --anchors "$CASE/matrix-anchors.json"
```

在私有交付页面目录 `PORTAL` 保留由独立看板密钥签署的 `board/`、`config/workshop.pub` 和 `config/runner.pub`。首次导入时将独立复核的 `worker.json`、正式 `workshop.pub`、`runner.pub` 安装到 `config/online/`。在受控副本中准备首次切换，以免服务重启时遇到已配置信任但尚无记录的状态。若验证失败，保留上次有效配置继续排查。

```sh
"$BIN/gitfab-delivery" --home "$PORTAL" --accept "$CASE"
"$BIN/gitfab-delivery" --home "$PORTAL" --plan
"$BIN/gitfab-delivery" --home "$PORTAL" --materialize "$EXPORT"
```

服务启动时逐笔验证 `delivery.sqlite`。完整备份数据库、原始导入目录和公钥。停止写入后备份或使用 SQLite 一致性备份。相同阶段和归档重复导入不会增加进度。尝试跳过项目、跳过回退直接恢复、用其它任务替换、混用团队密钥或缺少真实读回都会被拒绝。

### 组装输入和切换

在独立管理通道中核对上一步的 `expected` 摘要。在工作站准备所有仓库的完整、最新标签和授权快照。`REPOS` 下的子目录命名为 `DEMO-01` 至 `DEMO-05`。第四项可显式选择第二项为来源，首选项目在后续回退与恢复中保持一致。`BOARD_KEY` 是与已部署看板公钥对应的私钥文件，放在受控目录中，同目录提供 `workshop.pub`。

```sh
python3 -B scripts/release_inputs.py --materialized "$EXPORT" --expected "$EXPECTED" \
  --repos "$REPOS" --source DEMO-01 --output "$PACKAGE" \
  --board-key "$BOARD_KEY" --gitfab "$BIN/gitfab"
```

单独核对返回的 `manifest` 摘要。通过认证的私有连接传输签名包到 Linux。`OPS` 是已有的受限服务目录，`RUNNER` 是保存部署回执和 Runner 公钥的执行目录。Linux 在 `$OPS/approval/workshop.pub` 固定看板公钥，在 `$OPS/approval/online.pub` 固定正式工坊公钥。拒绝从待验包自取信任根。先只读核对计划，操作员确认无误后再切换。

```sh
python3 -B scripts/activate.py --home "$OPS" --runner "$RUNNER" --gitfab "$BIN/gitfab" \
  --package "$PACKAGE" --manifest "$MANIFEST" --dry-run
python3 -B scripts/activate.py --home "$OPS" --runner "$RUNNER" --gitfab "$BIN/gitfab" \
  --package "$PACKAGE" --manifest "$MANIFEST"
```

切换只更新受限操作服务的选中版本，不启动容器，不修改 Hagency。执行机核对已验签的健康回执、回退前后关系、SBOM、容器标识、端口、镜像和 HTTP 返回。随后原子切换 `selection.json`。无法匹配时关闭业务操作，切勿手改版本号或删除历史文件。回退与恢复应先由正式任务执行并取得新签名，再按此节顺序导入新状态。

mini 只重载独立的 `gitfab-delivery`，用 `--home "$PORTAL" --worker "$PRIVATE_IP:$PORT"` 指向私有 mTLS 服务，浏览器用本机回环地址或经批准的私有转发。核对「实例版本一致」和「核验证据」，逐项操作业务。切换后重新载入页面、重新创建短期清单。

### 复算交付时延

在私有交付页展开「交付计时」并下载 JSON。在相同版本的私有快照和正式交付记录上，可用以下命令独立复算。该命令只读本地文件，使用导入时的签名校验规则，无需启动网页或连接执行机。

```sh
"$BIN/gitfab-delivery" --home "$PORTAL" --timings > timings.json
agent-spec verify timing
```

- **需求与拆分**（规格书 P43）。核对同一需求、实际确认的 Spec 版本和事件顺序。使用同一 Matrix 服务记录的时间，分别计算从用户需求到首版 Spec 卡片、从 Human 确认到包含模块分工的卡片回写。后者不计入人工等待。历史任务缺少分工或时间不一致时显示不可用。
- **发布与探活**（P42）。Linux 执行机在发布前后检查目标仓库的精确标签，签名证据包含标签、提交以及两次查验结果。仅发布前不存在、发布后与受检提交一致时，才用协调端首次开始发布到收到首次健康部署回执的全程作为保守上界。该区间包含建标签之前的准备时间和探活后的回传，不能直接当成平台记录的标签创建时间。另列签发后耗时，便于排查慢在哪里。既有标签、缺失证据、顺序或时钟异常均不计入上界。不同机器的绝对时间不做减法。
- **统计范围**。五个项目各取首次正式交付一次。回退和恢复沿用首次记录。五条有效上界齐备后按最近秩计算 P95（五条中的最大值），样本不足时返回 `null`。五分钟是规划目标。上界超过五分钟时还需核对实际标签创建与运行时刻。此处无法证明长期性能，也不能代替独立的故障诊断和回退判定测试。

## 6. 验证与移交

- 如需移交本地模型资料，使用[独立参考配置](../local-model/README.md)。先运行 `python3 -B local-model/validate.py config` 和 `agent-spec verify local-model`，再在目标 CPU 上实测加载和固定输入。检查结果不代表工作空间已选择该模型。

- 准备 Rust、Python 3、Node.js 和 agent-spec 2.0。运行 `agent-spec verify monitoring`、`cargo test --workspace --locked`、`python3 -B -m unittest discover -s tests`、`agent-spec verify promotion`。自动测试覆盖 [六项发布规则](../milestones/promotion.md)。
- 安装 Chrome 和 Playwright Core 后，`node tests/promotion.cjs` 在离线环境验证新版视图。`node tests/readiness.cjs http://127.0.0.1:17912/ --prepared` 针对仍使用历史版本且已生成草稿的准备环境，会在 Linux 建立两个隔离的短期清单。两种测试均无法代替业务签收。
- 保留真实任务链接、签名、PR、合入结果、部署和回退观察。签收记录按项目分开归档，记录复核人、时间和未决差异。完整证据包仅通过授权渠道交付。公开大屏只使用允许发布的汇总数据。

## 同时处理多个项目

默认单个工作线程。只有确认独立项目的代码仓库、端口和资源可并行使用时，才在协调服务启动环境设置 `GITFAB_PARALLELISM=4`。有效范围 1 至 5，实际线程数不超过项目数。不同任务若使用同一项目、同一后端和仓库或同一端口，调度器只选其中一个。每一步领取后再次核对当前版本和权限。共享 Git 记忆在独立文件锁内串行提交，各项目的测试与派工可以重叠。

若通过私有工作站执行，先停止旧的单进程接单服务，确认当前没有未完成的派工，再按每个项目启动一个 `courier.py serve` 进程。在原命令后分别加 `--project DEMO-01` 到 `--project DEMO-05`。每个进程只读本项目的派工文件，返回的票据仍要与任务、版本和随机编号逐项匹配。在 Linux 受限入口同样设置 `GITFAB_PARALLELISM` 才会启用按项目加锁。旧版独占锁仍会阻止新进程重入。停机切换时先核对未结束的外部操作，不能把旧的派工文件复制给新进程。

恢复单线程时先排空任务，再同时移除协调端、工作站和 Linux 入口的并发选项。并发度只限制活动步骤。真实 Agent 由 Hagency 授权，硬件类型、可用性和并发能力需要另行验证。

## 目标分支在审查前变更

工坊在生产候选通过测试和平台检查后再次读取目标分支。分支有新提交时，从隔离检出目录核对 API 和 Git 给出的提交、共同祖先、原测试段及冻结文件。对同一文件采用三方合并。不能自动整合的内容以冲突标记交给已指定的实现者。任务历史保留原候选、目标、共同祖先、Spec 摘要、自动合并路径和冲突路径。此次退回来自协调服务，不能作为独立审查意见。

解决时只允许编辑冲突清单中的文件，禁止残留标记或替换原测试。工坊在原 PR 分支生成有两个父提交的新候选，Linux 重新验证 Git 对象和上一轮记录。新候选仍须跑完测试、平台检查和独立审查。该步骤消耗一次返工机会。达到两次上限时转人工处理。若目标再次漂移、冻结文件变化、历史分叉不唯一或合入后的目录树与所测不一致，停止推进，复核后按需要另开任务并确认新基线。

此路径不会向目标分支推送，不会替仓库维护者批准或合并 PR。可用 `agent-spec verify coordination` 和 `python3 -B tests/test_production.py Integration` 对照隔离用例。

## 私有团队记忆与提交原因

在受控的核验主机上，`gitfab-platform --home "$COPY" verify "$TASK"` 和 `gitfab-platform --home "$COPY" search "$TASK" --module "$MODULE"` 可直接读取已绑定的数据库副本、工作空间配置和 `keys/workshop.pub`。检索还需要同一时点的 `memory/` Git 历史与工作树。可分别换用 `--spec` 和 `--contributor`。二者不需要私钥，不创建数据库、索引或服务锁。导出前应使用 SQLite 一致性备份，对照 Git 版本。接收者必须有权阅读这些任务的全部上下文，不能把原始数据库放入公共报告。

每个任务在私有 Git 目录保存事件、上下文和 `decisions.jsonl`。首次交付、Spec 批改、人工确认、派工、实现、返工、复审、发布、回退都能按发生顺序读取。工坊签署每条记录，关联上一条摘要和已核实的原事件。工坊只记录实际观察到的工具步骤、输入输出摘要和房间回执，不收集模型内部过程。新任务的实现者须提供一句可对团队公开的方案说明。历史提交只有当时实际留下的依据。

在运行环境检索一次提交。`--through` 采用任务版本号，`--module` 也接受 `card/behavior` 或 `card/checks`。查询结果中的 `pin` 将任务、项目、工作空间和选定版本的末条摘要固定下来。旧任务需要在维护窗口停止工作进程后使用 `memory "$RUN" --index` 首次生成索引，正式环境沿用原写入授权。索引不会修改原始事件。

```sh
gitfab-platform --home "$HOME_DIR" memory "$RUN" --commit "$SHA" --module execute
gitfab-platform --home "$HOME_DIR" memory "$RUN" --through 4 --spec "$SPEC" --contributor "$ACTOR"
```

交接前复核内容。记录可能含需求、参与者身份和组织内部信息。不要推往公共仓库或放入公开大屏。只将授权任务的决策文件交给已获权成员。若仅授权前 N 版，则传递前 N 行和对应版本的 pin。另经可信渠道传递工坊公钥及 pin 的四个值，不能依赖文件自己声明的可信范围。接收端无需原数据库、私钥或网络连接。

```sh
gitfab-platform memory-check ./decisions.jsonl --key ./trusted/workshop.pub \
  --scope "$SCOPE" --task "$RUN" --project "$PROJECT" --tip "$TIP" --commit "$SHA"
```

文件必须从第一条开始，校验完整历史后才会按条件筛选。替换项目、变更顺序、截短尾部、冒用密钥、请求不存在的版本都会失败。移交选定版本时可用 `head -n "$N"` 从私有文件生成副本，保留完整的本机原件。

## 独立签名与算力结算

启用前按[独立身份签名、资源授权与项目额度](actor-assurance.md)核对信任来源和真实计量凭证。当前配置没有启用时，大屏只显示原有动作账本。启用后按项目另列算力、贡献、预留、返还和模型用量。两类数值分开核算。

## 把同一次正式发布部署到其他目标

先完成原 Linux 流程并取回含签名和同频道回执的交付包。按[部署目标与现场复验](targets.md)选择一台已获授权的设备。节点探针、资格测试和正式交付分别保存，不能用探针的首次响应时间填正式部署时延。
