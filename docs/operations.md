# 部署与操作手册

## 1. 选择运行方式

| 目的 | 需要准备什么 | 会发生什么 |
| --- | --- | --- |
| 离线复核 | 解压包、Python 3.9+、对应的 Mac ARM64 或 Linux x86_64 | 本地验签与一致性检查，不启动服务 |
| 隔离演练 | 上述环境、Git、Rust stable、Docker、Buildx、可执行的 Hagency Server 和匹配的 Pasion 资源 | 使用测试身份，创建私有数据库、Matrix 房间、项目、Git 示例仓库和本地镜像仓库 |
| [房间 UI 提案](hagency-agents.md) | 项目房间、协调与读回授权、两个已绑定 Agent、agent-spec 2.0.0、Git、Node、Rust | 确认后在房间内派工，输出代码提案。没有外部 Git、镜像、发布或部署操作 |
| 真实联调 | 获批的专用房间与账号、Linux Runner、模型、两个 Git 后端、Registry | 授权后才启动常驻服务。来自指定用户的有效审批可触发推送、PR、Release 和部署 |

交付包默认不携带其他系统的可执行文件、Hagency 管理员账号、私钥或个人会话。单独复核证据无需 Docker、Git 账号或模型服务。首次构建或起新环境需能下载固定基础镜像和 Cargo.lock 对应的依赖，或提前准备缓存。

### 使用离线包

从独立渠道取得 ZIP 的 SHA-256 和两把公钥，先验压缩包，再解压到新目录。在解压目录内执行以下命令。没有独立公钥时可以运行 `./verify.sh` 检查包内一致性，须另行确认签名人。

```sh
./verify.sh --keys /path/to/trusted-keys
```

请保留原始解压目录用于重复核验。在其中编译、新建配置文件或运行服务都会产生未列入签名清单的文件。需要运行工坊时，从解压目录复制一份工作副本，使用下面两段命令之一。预编译版仍需要示范项目的构建工具和运行依赖。

```sh
umask 077
package="$PWD"
work=$(mktemp -d "$HOME/gitfab-work.XXXXXXXX")
cp -R "$package/source/." "$work/"
# 外层工作目录保持 0700。只开放只读挂载给非 root 容器的公开测试夹具。
find "$work/acceptance/fixtures" -type d -exec chmod 755 {} +
find "$work/acceptance/fixtures" -type f -exec chmod 644 {} +
cd "$work"
export GITFAB_ROOT="$PWD" GITFAB_HOME="$PWD/var/room-lab"
export PYTHONDONTWRITEBYTECODE=1
export GITFAB_BIN_DIR="$package/bin/macos-arm64"    # Linux x86_64 用 "$package/bin/linux-amd64"
```

### 本地编译

使用源码时，在独立的项目工作目录执行以下命令。

```sh
umask 077
cargo build --locked --workspace --release
export GITFAB_ROOT="$PWD"
export GITFAB_BIN_DIR="$PWD/target/release"
export GITFAB_HOME="$PWD/var/room-lab"
export PYTHONDONTWRITEBYTECODE=1
```

统一显式设置 `GITFAB_HOME`。直接运行平台命令默认目录是 `var/lab`，验收脚本默认 `var/main`。不要将现用服务的数据目录交给演练初始化脚本。不要共用正式和演练的密钥、端口或目录。

### 重建演练包里的 Linux 程序

在独立的 Linux x86_64 构建机上，从干净的源码目录运行 `sh scripts/build_linux.sh`。脚本使用 Cargo 和 Docker，需要能取得锁定的依赖和脚本中指定的 Rust 镜像。镜像与依赖已经缓存时，可设置 `CARGO_NET_OFFLINE=true`。容器编译时关闭网络。

脚本从 `acceptance/` 取出 `worksheet.json`、`increments/http.inc`，以及 DEMO-01 至 DEMO-05 各自的 `.md` 和 `.inc`。它还读取 `tests/workshop.rs` 和 `tests/ledger-reimport.cjs`，后者用于固定[浏览器复测](ledger-browser.md)的脚本摘要。缺文件或链接到别处时，从同一提交恢复这些输入再重试。`dist/linux-amd64/bin/` 应含 `gitfab`、`gitfab-platform`、`gitfab-forge` 和 `gitfab-runner`。用 `--help` 逐个检查。需要运营大屏、交付看板或连接工具时，按上节编译整个工作区。

## 2. 新建隔离环境

使用匹配版本的 `hagency-server` 可执行文件，配套资源目录内需有 `public/`、`templates/` 和 `cedar/`。下例的两个路径替换成已准备的实际位置。保持 Docker 正在运行。Apple 芯片环境需具备 amd64 模拟能力。正式验收脚本的严格配置要求原生 Linux x86_64 节点。

```sh
python3 -B scripts/workshop.py init --home "$GITFAB_HOME" \
  --server /opt/hagency/bin/hagency-server \
  --resources /opt/hagency/resources/pasion \
  --bin-dir "$GITFAB_BIN_DIR" --platform linux/amd64 \
  --port 17869 --matrix 8102 --database 55440 \
  --registry 15101 --service-port 18300
python3 -B scripts/workshop.py status --home "$GITFAB_HOME"
./acceptance/preflight.sh
./acceptance/run-project.sh DEMO-01 --backend gitcode --lab
```

此示例使用工坊 `127.0.0.1:17869`、Hagency `8102`、PostgreSQL `55440`、Registry `15101` 以及示范服务 `18301–18305`。初始化绑定本机回环接口，检查端口占用，生成随机身份材料，创建协调账号、Human 测试账号和非成员测试账号，并设置私有非联邦房间。短时间连续登录可能触发限流，脚本会等待后重试。

```sh
python3 -B scripts/workshop.py stop --home "$GITFAB_HOME"
python3 -B scripts/workshop.py start --home "$GITFAB_HOME"
./acceptance/verify-release.sh DEMO-01
```

`init` 只接受新目录。初始化中断并已产生 `runtime.json` 时，核对相应运行日志，使用 `start` 继续。`stop` 只对这套脚本管理的进程和带有本实例标记的容器生效，保留数据。运行中或有待回写操作时不要强行终止。主展示实例沿用外部管理的数据库与 Registry，脚本仅提供启动和状态检查。

### Linux 普通用户运行

可将工坊连接到自己账户下的 Rootless Docker。启动工坊的终端和验收脚本要使用同一套 `DOCKER_HOST`、`DOCKER_CONFIG` 和 `PATH`。用 `docker info` 核对架构和运行模式，再用 `docker buildx inspect` 确认当前构建器可用。先在回环端口实测 Registry 的读写。仅看到端口映射不足以确认 Docker 守护进程也能访问该地址。

PostgreSQL 在容器内使用独立 UID 读取初始化文件。新建隔离实例时，`databases.sql` 只有两条建库语句，按 0644 只读挂载。上层运行目录和包含凭据的文件保持私有。若在严格的 umask 下解压了源码，按前面的步骤仅对工作副本中的公开夹具恢复可读权限，勿对运行目录或密钥递归修改权限。

使用 Docker 的 containerd 镜像存储时，报告可能包含 `registry_chain.index`。`matched` 指出受测镜像 ID 对应索引、平台清单还是配置。只有一个匹配的运行平台才能通过，重复或缺少匹配项均会中止。发生回退时，`restored_registry_chain` 单独记录还原版本。

## 3. 操作 Web

1. 使用 Chrome 访问配置中的 127.0.0.1 地址。软件工坊按配置列出所有项目及各自的任务数。选中项目后可以按状态筛选任务，也可用 `/?project=DEMO-01` 直接打开该项目。点击「全部项目」恢复完整列表。顶部统计始终汇总整个工坊。`/?view=monitor` 打开大屏，`/?view=audit` 查看证据，`/?view=acceptance` 打开工作表。链接附加 `&run=gf-…` 可指定任务。默认只读。
2. 操作员在本机私下读取 `$GITFAB_HOME/operator.token`，通过右上角登录。不要将其放进链接、屏幕共享或验收记录。登录状态只在当前浏览器标签页保留，结束即退出。工作台允许修订 Spec、按状态执行人工恢复或关闭。Matrix 任务的批准和拒绝由指定 Human 在原房间操作。
3. 在审计页按项目、任务选择记录，再按 module、spec 或 contributor 检索。对照 Git 变更、测试和镜像。下载整包前确认回写完成。在工作表填写证据引用、结果和缺陷说明，导出 JSON 并按批次保存。留空的结果需要双方实际确认。
4. 本地端口仅适合受控主机。同机其他进程可能读取只读页和项目工件。远程演示可在授权网络中用 SSH 同端口转发访问，不要转发数据库、管理员入口或 Registry。例如 `ssh -N -L 17870:127.0.0.1:17870 user@runner`。在本机浏览器访问 `http://127.0.0.1:17870`。其他开会成员需要各自获准的访问路径。公网反向代理和跨域登录未纳入本次演练。

### 在交付后测试运行中的项目

1. 在工坊选择项目，打开一条「已交付」或「已回退」的任务。点击「测试项目」。大屏的「部署回执」旁也有同一入口。在历史回放中请先点「回到最新」。
2. 工坊从执行机读取当前服务的 `/health` 和 `/version`。对照回执中的版本与提交。已回退任务按恢复到的版本校验。如果选择了不同版本的旧记录，面板会标明差异并关闭样例操作。服务断开时，先检查执行机和项目端口，再点「重新检查」。
3. 检查版本无需登录。原始接口链接指向浏览器所在电脑的同名回环端口。跨机器访问这些链接需单独转发相应项目的端口。工坊内的执行机检查不需要额外转发。DEMO-01 的根路径会返回 404。
4. 隔离演练中，操作员可在面板内点击「运行样例」。真实接入仅显示只读检查。样例不会提交新需求、审批、部署或回退。成功和失败均不修改原有回执、签署栏和任务状态。

| 项目 | 演示操作 | 预期结果 |
| --- | --- | --- |
| DEMO-01 | 运行健康、版本和错误路径用例 | 200、200、404、405。版本、提交与回执相符 |
| DEMO-02 | 填写标题并运行任务清单流程 | 回执镜像的临时副本中新建、查询、重复完成、删除，再查为 404。原服务数据不变 |
| DEMO-03 | 在文本框粘贴 Markdown，运行后修改再试 | 当前服务的 `POST /check` 返回错误、警告和行号。改为 `# 有效标题` 后均为 0 |
| DEMO-04 | 用回执镜像运行发布说明工具 | 10 个输入去重为 9 个条目，按固定示例日期生成正文，核对摘要 |
| DEMO-05 | 用回执镜像运行五组演示账本 | 重复事件不增加总量，冲突、签名变更及非整数被拒绝 |

验收清单在每个项目内分别保留最近的房间交付、房间回退、本机交付和本机回退。网页发起的本机演练没有房间回写，单独列出。签名索引、黑盒数与回退匹配只统计已核对房间签名索引的记录。当前服务可能已经更新，可在「测试项目」对照。

## 4. 正式联调前的只读准备

下文的模型文件和 `adapters/* --check` 适用于独立模型适配器。复用 Hagency 已绑定的 Agent 时，按[房间 Agent 接入指南](hagency-agents.md)替换模型配置与检查。完整服务仍需 Git、Linux Runner 和 Registry。仅 UI 提案走单独的预检，不执行服务交付脚本。

在受控的 Linux CPU 节点使用隔离工作账号。配置 GitCode 和 GitHub 的指定测试仓库。仅对所需组织及项目授予分支、PR、状态和 Release 权限。镜像仓库使用独立凭据。代理场景确保本机请求绕过 HTTP 代理。GitHub 可复用该执行用户已经登录的 gh，显式设置 `GITFAB_GITHUB_AUTH=gh` 即可。

| 材料 | 配置位置或配置项 |
| --- | --- |
| Git 访问 | `~/.config/gitfab/gitcode-token`、`~/.config/gitfab/github-token`，或环境变量 `GITFAB_GITCODE_TOKEN_FILE`、`GITFAB_GITHUB_TOKEN_FILE` 指向文件 |
| 模型 | `~/.config/gitfab/implementer.json` 和 `reviewer.json`，参考 `config/` 下同名示例，`GITFAB_MODEL_CONFIG` 可改目录 |
| Hagency 协调者 | `token_file` 对应协调账号的有效授权 |
| 读回成员 | `reader_token_file` 对应配置中 `owner` 的另一份授权，只用于独立读取。不要把桌面端现用的刷新凭据复制给服务 |
| 房间和项目 | 完整 MXID、项目 ID 和房间 ID，专用房间应未启用端到端加密 |
| Registry | `registry` 填主机、可选端口与命名空间，Docker 预先完成认证 |
| 固定输入 | `config/targets.example.json` 复制到私有目录后逐项填写。确认分支、测试环境、项目类别和端口 |

模型配置、授权文件和私钥设为 0600，所在目录设为 0700。使用普通访问凭据时，过期后由授权人重新签发。使用受管 OAuth grant 时，只让本服务轮换这一份凭据。服务会校验签发方与账号。外部模型仅接收已批准项目的输入，传输范围见提示词指南。

当模型端支持流式 chat completions 时，可分别在两份角色配置里开启 `"stream": true`。适配器请求用量统计，只接受单个完整文本结果。流中断、工具调用、模型标识切换、输出截断或 JSON 解析失败均停止该次调用。按服务端能力选择下列可选字段。先用隔离任务实测，再确认正式配置。

| 字段 | 约束 |
|---|---|
| `json_mode` | 默认关闭。设置为 `true` 时请求 `response_format={"type":"json_object"}`。只用于支持此参数的服务。两种模式都严格验证响应结构 |
| `max_tokens` | 整数，1 至 65536。需覆盖完整源码和单元测试 |
| `thinking_budget` | 必须小于显式设置的 `max_tokens`。0 表示禁用，正整数指定预算 |
| `reasoning_effort` | `low`、`medium` 或 `high`。禁用思考时省略 |
| `trace` | 默认关闭。开启前在本机模型配置目录新建 `calls/`，两个目录均归运行用户所有且权限为 0700 |

启用 `trace` 后，每次调用在 `calls/` 写入独立的 0600 JSON，记录角色、模型、时间、进度与摘要。服务返回用量时仅记录非负整数形式的输入、输出与总量。解析失败时只记录异常类型和阶段，避免记录响应正文。核对成功调用时，按请求和响应两个摘要匹配工作区外的测试或审查回执。未返回用量的调用应单独标明，不能作为零计费。任务事件的演示 Token 账本按签名事件独立复算。

```sh
export GITFAB_HOME="$PWD/var/live-01"
mkdir -p var
python3 -B scripts/preflight.py config/targets.local.json \
  --inspect-tree --out var/live-baseline.json --bin-dir "$GITFAB_BIN_DIR"
adapters/implementer --check
adapters/reviewer --check
python3 -B scripts/live_setup.py --home "$GITFAB_HOME" \
  --baseline var/live-baseline.json --config config/live.local.json \
  --bin-dir "$GITFAB_BIN_DIR"
./acceptance/preflight.sh --require-live
```

`preflight.py` 比较 API 分支、Git HEAD 与可选基线，`--inspect-tree` 在临时目录浅克隆且不检出，检查已跟踪 PRD、固定构建文件、异常文件模式等。默认 Git 和模型检查不会创建 PR，也不会请求推理。预检成功不能证明写入权限、外部 CI 状态或远端模型可用。先用批准的单个仓库完成 Beta 验证，再固定五个项目的真实输入和对应批次。

## 5. 启动真实运行

只有明确获准将代码、任务内容和工件发送到配置的服务后才执行以下命令。此开关会允许真实分支推送、PR、Release、镜像发布、部署及回写。仅在指定终端为这次进程启用。用新的终端运行验收脚本时保持相同的目录与二进制设置。

```sh
GITFAB_LIVE_WRITE=authorized "$GITFAB_BIN_DIR/gitfab-platform" --home "$GITFAB_HOME" serve
```

预检完成并已同步游标后，按[验收手册](acceptance.md)发起新的房间需求。正式模式禁止测试身份入口。若只验证某个已有结果，传入明确的 `--run`。执行真实回退命令时也需在该命令所在进程显式启用同一开关。

## 6. 运行维护和恢复

- 等待 `pending` 清空。停工坊、保留数据库和 Git 记录，停机后一起备份整个运行目录、Hagency 数据目录与 PostgreSQL，一并记录 Registry 镜像清单。备份需加密、限制访问、单独托管两套密钥。恢复到隔离环境后先验证签名和提交，再重新接入网络。恢复旧任务时沿用原公钥。
- 并发版本冲突时先刷新当前记录。外部调用被中断时，核对分支真实 HEAD、已存在的 PR / 标签、运行容器、镜像摘要及回执。确认无重复风险后带说明恢复。重试上限用尽则保留终态并另建需求。
- `bootstrap.log`、`workshop-app.log`、`logs/` 和数据库仅供受权排查。不要直接外发运行目录。常见阻塞有令牌失效、项目权限不足、房间加密、镜像下载失败、构建环境网络限制、旧任务仍在执行以及已占用的端口。
- 由项目维护者记录日志和签名材料的授权访问范围、保留期限与销毁流程。不得将未授权个人信息、隐式推理、私钥或访问凭据加入项目记录。

## 7. 复核封存的报告

原任务中的报告和审计链接指向执行时的工坊地址。工坊停止后，在需要打开这些链接的机器上启动只读报告服务。它使用原端口，只监听 `127.0.0.1`。若端口已被占用，先核实正在运行的进程，避免中断其他工坊。

用另一条可信渠道核对工坊和 Runner 的公钥指纹，再将 `workshop.pub` 和 `runner.pub` 放在独立的公钥目录。每个任务目录内需要 `delivery.tar.gz`、`handoff.json`、`matrix-anchors.json` 和 `test-report.json`。显式列出要看的任务。只有需要复核回退时才加入对应的 `rollback` 子目录。

```sh
KEYS=/path/to/trusted-public-keys
CASE=/path/to/evidence/ac-example
./target/debug/gitfab-platform reports --keys "$KEYS" "$CASE" "$CASE/rollback"
```

浏览器打开终端显示的地址，或从原看板评论打开测试报告和审计链接。服务会先校验签名、归档摘要、房间回写记录和报告原文，拒绝重复任务或混用不同端口。启动后只从内存返回已核验的版本，修改目录中的文件不会改变已加载的内容。页面中的 PR 和 Release 链接仍需相应平台的访问权限。封存的回写记录只能说明当时的数据，当前房间状态请另行在线回读。

默认不开放交付包下载。若本机其他用户也有权访问交付内容，可在 `reports` 后加 `--with-bundles` 开放所选任务的版本化下载链接。不要通过公网反向代理或端口共享暴露服务。按 Ctrl+C 退出。此命令不打开运行数据库、不登录 Matrix，也没有审批、执行或发布接口。

在原端口空闲时，可以复验两种下载模式、报告完整性和错误请求。测试只在临时目录改动副本。

```sh
python3 -B tests/report_reader.py --bin ./target/debug/gitfab-platform \
  --keys "$KEYS" "$CASE" "$CASE/rollback"
```
