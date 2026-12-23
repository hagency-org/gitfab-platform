# 用 agent-spec 复验 GitFab

在 GitFab 工坊打开**验收清单 → 参考项目 AEL 保障**，或直接访问[五项目看板](https://hagency-org.github.io/gitfab-platform/)和[AEL 保障视图](https://hagency-org.github.io/gitfab-platform/?view=ael&lang=zh)。先核对页面顶部的批次和工坊提交号，再从侧栏选择项目。列表展示里程碑或历史签名记录，AEL 视图单独展示本次黑盒验证、适用范围和关键缺口。

公开站点只测试本仓库的五个参考实现。私有交付物使用下文的签名批次复验，页面只保存在本地。两种方式都不写入 Hagency，不更新 GitFab 的 60 项人工验收清单。

## 工单里的 Spec

[房间派工](hagency-agents.md)为每次需求产生独立的 `delivery` 里程碑。原文、确认事件、版本摘要、实现与审查回执随任务留存。执行端在临时目录用 agent-spec 2.0.0 和[固定的检查程序](../acceptance/order-check/src/lib.rs)核对本轮证据。UI 提案通过三项自动检查后仍有三项人工待验。这个过程不更新下方参考项目的行为里程碑、AEL 记录或正式验收结论。

## 验证范围

| 项目 | 参考实现的里程碑 | AEL 绑定的原生用例 | 验证义务 |
| --- | --- | --- | --- |
| [DEMO-01](../demos/DEMO-01/milestones/behavior.md) | 7 项 | [错误配置 3 个、HTTP 4 个](../acceptance/fixtures/DEMO-01/cases.json) | [启动拒绝、健康和版本](../acceptance/assurance/DEMO-01/system.k) |
| [DEMO-02](../demos/DEMO-02/milestones/behavior.md) | 3 项 | [20 个连续 HTTP 请求](../acceptance/fixtures/DEMO-02/cases.json) | [任务生命周期](../acceptance/assurance/DEMO-02/system.k) |
| [DEMO-03](../demos/DEMO-03/milestones/behavior.md) | 4 项 | [文件 7 个、标准输入 1 个](../acceptance/fixtures/DEMO-03/cases.json) | [文件和标准输入的诊断](../acceptance/assurance/DEMO-03/system.k) |
| [DEMO-04](../demos/DEMO-04/milestones/behavior.md) | 4 项 | [2 个命令行用例](../acceptance/fixtures/DEMO-04/cases.json) | [输出字节、摘要](../acceptance/assurance/DEMO-04/system.k) |
| [DEMO-05](../demos/DEMO-05/milestones/behavior.md) | 4 项 | [5 个账本样例](../acceptance/fixtures/DEMO-05/cases.json) | [去重汇总、异常拒绝](../acceptance/assurance/DEMO-05/system.k) |

参考实现有 22 个带 `@spec` 的 Rust 单测。AEL 的 9 项验证义务覆盖 42 个原生黑盒用例，每组用例全部成功才支持该组结论。两者分别判定。原验收清单中的另两项是 DEMO-01 镜像的非 root 用户与健康检查声明，需用 Docker 另验。发布、部署、回退、真实模型及人工签收均有各自的证据来源。

## 在干净的检出目录生成看板

需要 Git、Python 3.9+、rustup 和可信的运行环境。首次构建需要访问 GitHub 和 Cargo 依赖源。首次编译工具可复用到之后的运行。以下命令从仓库根目录执行。

```sh
bash scripts/build_assurance_tools.sh target/assurance-bin
export AGENT_SPEC_BIN="$PWD/target/assurance-bin/agent-spec"
export AEL_BIN="$PWD/target/assurance-bin/ael"
python3 -B scripts/agent_spec.py --output target/assurance
```

[构建脚本](../scripts/build_assurance_tools.sh)固定了 [agent-spec 2.0.0](https://github.com/ZhangHanDong/agent-spec/tree/e67adf8ac8d02f48ddb4f0672847175dffb5dbe8) 与 [支持 assurance 的 AEL 0.3.0](https://github.com/ZhangHanDong/ael/tree/9c3dc69c32aa979dd66fb5a4944e28461e6740fe)。已有对应可执行文件时也可以直接设置两个环境变量。每次运行使用新的输出目录，保留旧批次。

- 打开 `target/assurance/site/index.html`。页面可离线使用。进入 AEL 保障可按主张或义务搜索。报告中的「Rust 输入一致」指生成快照时的核对结果。
- `receipt.json` 记录工坊提交、工作区变更标记、各项目脱敏结果、报告版本和页面 SHA-256。可对照 `shasum -a 256 target/assurance/site/index.html`。该文件用于比对，交付签名仍以原始 GitFab 档案为准。
- `work/DEMO-01/.agent-spec/ael/` 包含完整报告、证据包和原始测试结果。其他四个项目结构相同。工作目录可能包含日志和受控源码，严禁上传整目录。
- `verification` 写入 `passed` 或 `failed`。退出码 0 表示本次范围通过，1 表示有效的未通过结果，2 表示工具、输入、规格或证据有误。未正常完成时请勿沿用旧看板的结论。

只核对单个参考里程碑，可执行以下命令。

```sh
"$AGENT_SPEC_BIN" verify behavior --code demos/DEMO-01 --lang zh
"$AGENT_SPEC_BIN" report behavior --code demos/DEMO-01 --lang zh
```

### 补验容器

在有 Docker 的主机执行。下列命令重新运行 DEMO-01 的 9 项检查，其中 7 项与原生用例重叠。不要重复计数。

```sh
commit=$(git rev-parse HEAD)
docker build -t "gitfab-assurance:demo01-$commit" --build-arg GITFAB_RELEASE=v0.1.0 \
  --build-arg GITFAB_COMMIT="$commit" demos/DEMO-01
python3 -B acceptance/lib/blackbox.py acceptance/fixtures/DEMO-01/cases.json \
  "gitfab-assurance:demo01-$commit" --release v0.1.0 --sha "$commit"
```

## 在受控环境复验真实签名批次

只核查档案时使用 [verify_suite.py](../scripts/verify_suite.py) 的 `--offline` 模式。它不执行档案中的应用。**下列后两条命令会编译并运行签名包中的应用代码。** 只对已审查、可信的归档使用，在不带凭据的隔离执行机上运行。HTTP 测试临时启动受测服务，用回环地址访问。示例程序可能监听所有接口，请限制测试主机的入站访问。

设置 `SUITE` 指向包含 `summary.json` 的 live 套件，`KEYS` 指向从独立可信渠道取得的 `runner.pub` 和 `workshop.pub` 所在目录。使用前文两个工具变量和已缓存的 Cargo 依赖。

```sh
cargo build --workspace --locked
python3 -B scripts/verify_suite.py --offline "$SUITE" --keys "$KEYS"
CARGO_NET_OFFLINE=true python3 -B scripts/agent_spec.py --trusted-suite "$SUITE" \
  --keys "$KEYS" --output target/primary
CARGO_NET_OFFLINE=true python3 -B scripts/agent_spec.py --trusted-suite "$SUITE" \
  --keys "$KEYS" --rollback --output target/rolled-back
```

分别打开 `target/primary/private/index.html` 与 `target/rolled-back/private/index.html`。后者测试的是**后来被回退的版本**，回退目的版本记录在清单里。运行不会部署容器、重新创建 PR 或触发真实回退。

工具先核验签名清单、交付档案、账本与回退关联，再按项目取出已签名源码。审批 Spec 摘要、发布提交及归档摘要参与本次验证。生产任务分别核对仓库 `PRD.md` 与工坊完整测试目录的摘要，两者均须与签名项目配置和汇总表一致。测试目录中的说明文档保留原样。历史版本按归档时的规则，用源码包中的原始 PRD 复算旧批次的测试摘要。Cargo 清单、锁文件和共用运行时代码必须与当前脚手架匹配。页面把历史测试数量显示为已核对的记录。AEL 判定依据本次对各发布源码实际执行的原生用例。请将整个输出留在受控目录。

## 发布与异常处理

[GitHub 工作流](../.github/workflows/agent-spec-dashboard.yml)在 `main` 推送或手动运行时验证五个项目，用 GitHub Pages 发布单个 HTML。首次使用请在仓库 Pages 设置选择 GitHub Actions。[GitCode 工作流](../.gitcode/workflows/agent-spec-dashboard.yml)在已开通流水线的仓库中上传 `agent-spec-dashboard` 制品，解压打开 `index.html`。两个平台均保留单独的 `gitfab-assurance` 脱敏回执。工作流无需私有套件或业务令牌。

每次运行在新目录内创建五个独立验证副本，固定 `ael.pins`，对照检查器和输入文件的摘要。agent-spec 2.0.0 的发布模式只向主项目加载显式报告，因此每个项目单独执行 `--publish`，再按顺序组合已脱敏的项目数据。报告缺失、结构错误或输入过期会停止生成。普通测试失败时保留未通过的页面，流水线最后仍返回失败。

修改黑盒用例、检查器或验证器必须复核对应规格和指纹。日常运行与 CI 都不会重新生成 pin。回归测试会在临时副本中模拟健康响应错误和冻结用例变动。

```sh
python3 -B -m unittest discover -s tests -p test_agent_spec.py -v
```

### 在 GitCode 触发和排查

推送到 `main` 后可在仓库 Actions 查看运行记录。手动触发需要个人访问令牌具备该项目的访问权限和 **Action 读写** 权限。只有 `read_action` 时可以列出工作流，手动运行可能返回 HTTP 403。下面的命令只给本次调用传入已设置的环境变量。

```sh
# 将 owner/repo 换成自己的仓库路径。
repo=owner/repo
GC_TOKEN="${ATOMGIT_TOKEN:?请先在本机设置 ATOMGIT_TOKEN}" \
  gitcode actions workflow run agent-spec-dashboard.yml -R "$repo" --ref main --json
```

获取 `workflow_run_id` 后可以用 `gitcode actions run watch` 跟踪。返回排队提示时先查运行列表，避免重复提交。任务结束后下载两个制品，核对回执中的 `gitfab_commit`、`passed` 和 `index_sha256`。项目里的人工验收项仍需单独签收。

**执行机使用平台自动生成的短期令牌。** 工作流只给它 `project: read` 和 `repository: read`，用于读取项目和私有 Release 附件。请勿把个人令牌写入 YAML、源码或缓存。

[Linux 准备脚本](../scripts/gitcode_tools.sh)按[固定摘要](../.gitcode/rust-linux.sha256)核验 Rust 组件，在项目的 `target/` 里安装工具链。它优先读取本项目 Release 中的工具缓存，校验归档、可执行文件和五份 Cargo.lock，随后由执行机编译受测代码、执行用例并生成新报告。缓存只包含验证工具、锁定的依赖和构建说明。下载不到缓存时，脚本会按固定提交从源码构建工具，需要能访问 GitHub 和 Cargo 依赖源。缓存内容校验失败会终止运行。

维护缓存时，使用 Linux x86_64 的干净构建目录。按 `scripts/build_assurance_tools.sh` 的两个提交编译工具，执行 `cargo vendor --locked --versioned-dirs`，通过 `--manifest-path` 和四个 `--sync` 纳入全部示例。缓存的根目录应包含以下内容。

- `bin/agent-spec`、`bin/ael` 和 `vendor/`，以及许可证、来源与构建参数说明。
- `build.sha256` 记录两个工具和工具锁文件相对于缓存根目录的摘要。
- `demos.sha256` 记录五个 `demos/DEMO-*/Cargo.lock` 相对于仓库根目录的摘要。

核对内容后打包为 `gitfab-assurance-linux-x86_64.tar.xz`，使用归档 SHA-256 的前 12 位组成 Release 标签 `ci-tools-<前12位>`。将完整摘要写入准备脚本的 `pin` 并复核变更。工具来源或应用依赖更新时应重新构建。为减少外部下载，也可以把固定版本的 Rust 组件原包作为同一 Release 的独立附件。脚本先检查项目缓存，再尝试镜像和 Rust 官方源，所有来源均使用相同的 SHA-256 清单。已知可信的本地缓存也可以通过 `GITFAB_TOOLS_ARCHIVE` 指定。`GITFAB_RUST_ARCHIVES` 可指向存放固定版本三个 Rust 组件的目录。
