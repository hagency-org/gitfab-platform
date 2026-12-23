# 用文字生成项目运营大屏

在 [运营大屏编辑器](http://127.0.0.1:17912/insights) 输入项目名、平台、指标、时间窗口和停滞阈值。工作台由工坊管理员安装，浏览器无需安装运行库或提供仓库口令。入口只绑定回环地址。跨机使用时需要管理员授权的 SSH 本地转发。不要将这个允许发布的端口直接暴露到局域网或公网。

## 在会上操作

1. 输入「对比 openJiuwen 在 GitHub 和 AtomGit 的贡献者曲线，近 90 天，连续 14 天无提交标红。」点击「生成预览」。对照项目、来源、天数、停滞规则和 Spec 摘要。
2. 展开「数据源与指标」，选中两个具体的仓库，调整指标、时间范围、告警和配色，直接生成预览。核对来源清单与原选择一致。修改文字或选项后须重新生成，不能发布旧草稿。试填未登记的项目或模糊的数字，页面应要求澄清。
3. 核对采集时间和来源，点击「确认 Spec 并发布」。保存固定版本的地址和下载的单文件 HTML。断网打开该文件仍能查看发布时的数据与图形，文件含可读的 HTML、CSS 和 JavaScript。
4. 再次调整需求并发布。通过「发布记录」恢复上一版，分别核对 [当前发布页](http://127.0.0.1:17912/published) 与先前保存的两个独立地址。未发布前，编辑器只提供预览。固定地址保留布局和发布快照，在线查看可以刷新数据。

编辑器使用有边界的中文需求语法和页面模板。可选清单内的项目与来源，支持近 7、14、30、90 天及 1–365 天告警阈值。浏览器不能指定任意下载地址、提交脚本或访问私有仓库。页面发布只对当前工坊生效，与五项目的 Matrix 人工授权、合入、部署分开。工坊内授权端口的使用者都能发布，若要跨组织分享只读页面，优先分发下载文件。

## 如何看数据

- 每个来源各占一行，指向实际的平台仓库。镜像独立观察，同一项目不会跨站累加。迁移后留在旧站的镜像可能停滞，先核对新站的活动。
- 非合并提交和去重作者基于默认分支可达历史。按 UTC 日看变化，作者按 Git 邮箱归并，代表提交身份数。同一人使用多个邮箱时可能重复，不参与身份认证和结算。采集端保留私有仓库缓存，浏览器收不到邮箱、作者名单和提交正文。
- 星标、派生、开放 Issue 与开放 PR 是采集当时的存量。按日积累观测，缺失的历史不补数字。GitHub 的开放问题计数包含 PR，需扣除开放 PR。参考 [GitHub Issues](https://docs.github.com/en/rest/issues/issues)、[GitCode PR 列表](https://docs.gitcode.com/docs/apis/get-api-v-5-repos-owner-repo-pulls/)、[Gitee API](https://gitee.com/api/v5/swagger)。
- 正常每 25 分钟采集一轮，遇到错误约 5 分钟后再试。采集失败保留上次可信值并标注。超过一小时视为过期。仅对新鲜且有可用提交时间的来源计算停滞，达到设定的整天数才标红。过期、空仓、不可用分别提示。
- 以签名包的摘要、来源、采集时间与页面版本作取证索引。版本、编辑记录和公式保存在服务数据目录。导出包是发布时的独立呈现，若要独立复核读数，应另存对应的签名包和公钥。

## 管理员初始化

按 [构建说明](../README.md) 编译工作区。以下命令在仓库根目录执行，用新的两个私有目录分别存放采集端和展示端。生产部署把两处的命令分到各自机器上执行。示例配置只采集公开项目，替换前先核对平台、项目和默认分支。

```sh
umask 077
COLLECTOR="$(mktemp -d)"
PORTAL="$(mktemp -d)"
BIN="$PWD/target/debug"
mkdir "$COLLECTOR/keys" "$PORTAL/config"
cp config/observatory.example.json "$COLLECTOR/sources.json"
cp "$COLLECTOR/sources.json" "$PORTAL/config/observatory.json"
"$BIN/gitfab" keygen --key-id workshop --dir "$COLLECTOR/keys"
cp "$COLLECTOR/keys/workshop.pub" "$PORTAL/config/metrics.pub"
python3 -B scripts/observatory.py collect --home "$COLLECTOR" --bin-dir "$BIN"
"$BIN/gitfab-metrics" --home "$PORTAL" < "$COLLECTOR/packet.json"
"$BIN/gitfab-delivery" --home "$PORTAL" --port 17912
```

采集端可从环境读取只读的 `GITHUB_TOKEN` 与 `ATOMGIT_TOKEN`，Gitee 使用匿名查询。若某平台受限，可先检查项目可见性与配额。采集有失败时命令会返回非零，检查各来源状态后再决定是否导入带失败标记的快照。第一次读取大仓库会耗时，续采使用历史游标。

采集端密钥仅用于运营数据，展示端还会拒绝与交付、执行、演练共用的公钥。两个服务都使用权限为 0700 的目录。跨机时通过可信渠道部署配置和公钥，私钥留在采集端。采用 `serve` 运行采集进程并提供 `--transport /绝对路径/传输程序`。传输程序必须由操作员控制，仅接受标准输入的包，在目标机运行 `gitfab-metrics --home <展示目录>` 并原样返回 JSON 回执。请锁定主机公钥，关闭代理转发，避免将访问令牌交给展示端。主机休眠或进程退出会中断同步，可用同一目录恢复。展示端也可带 `--worker` 共用五项目交付看板，二者的密钥、数据和验收结论相互独立。

### 让多台采集机各自负责指定来源

不同平台的访问权限可以分开管理。每台采集机只保管自己的密钥和所需的只读凭据。平台返回明确的限流信息时，页面显示“达到采集限额”。此时保留上次读数，等待配额恢复或申请合适的授权。不应把别的平台令牌发给受限平台。

默认的单机配置仍使用 `config/metrics.pub` 和 `observatory/current.json`。多机部署先在一个新的私有展示目录验证全部数据。展示端保留完整的 `config/observatory.json`，新增 `config/collectors.json`，按来源标识分工，例如下表的两组。

```json
[
  {"id":"core","sources":["jiuwen-gh","jiuwen-atom","isulad-atom"]},
  {"id":"community","sources":["isulad-gitee"]}
]
```

| 采集端 | 展示端预置的公钥 | 独立保存的签名包 |
|---|---|---|
| `core` | `config/metrics-core.pub` | `observatory/current-core.json` |
| `community` | `config/metrics-community.pub` | `observatory/current-community.json` |

每台采集机的 `sources.json` 须按该组顺序填写完整的来源对象，字段和总清单一致。按上节方法分别生成密钥并将每份 `workshop.pub` 通过可信渠道放到对应的公钥位置。分组之间不共用密钥。各机独立执行采集与传输，展示端对每个输入包使用同一条 `gitfab-metrics --home "$PORTAL"` 命令，返回的是该包的摘要与采集时间。

展示端从已批准的分工和公钥选择来源。每个仓库恰好归属一组，跨组签名、来源重叠、遗漏和单组旧包回放都会失败。各组首次导入完成后再启动浏览器入口。随后每次读取都分别验签，并按总清单顺序展示。总览显示最早一组的采集时间，摘要由各组文件名与原包正文摘要共同计算。每行保留自己的最后成功时间和失败原因，其他组刷新不会掩盖这一行的过期。

交接时保留总清单、分组文件、各组公钥和同批次原始签名包。变更分工或更换公钥时先在新目录准备齐全并核验，保留原版本可供回退。不要将已签名的正文拼接后作为新采集结果。

## 复测

按 [agent-spec 目标](../milestones/observatory.md) 运行 `agent-spec verify observatory`。用已安装 `playwright-core` 和 Chrome 的 Node 环境运行下面的读测。设置 `CHROME_BIN` 可以覆盖默认浏览器路径，`GITFAB_METRICS_PROOF` 可指定截图及结果目录。

```sh
node tests/observatory.cjs http://127.0.0.1:17912/insights
```

在**独立测试目录**导入快照并以端口 17913 启动测试服务，运行 `node tests/observatory.cjs http://127.0.0.1:17913/insights --lab` 可以额外验证发布、下载、离线打开和历史恢复。该参数会写入测试版本，不得指向团队目录。报告中保留浏览器版本、编辑器和发布页的首屏实测时长、逐帧采样时间、最慢帧和未取整的帧率。对 150 个间隔以 150000 除以首末帧的毫秒差计算。`atLeast60` 直接比较原值，单次通过或均值不能覆盖失败样本。单机帧率不代表其他设备表现。

### 在 Windows 和 macOS 上执行隔离的布局检查

原生部署 CI 的 Windows 主机使用已安装的 Chrome、Edge 和 Firefox，加上临时用户目录和只读本机端口。托管 macOS 测试机用 Safari 打开相同的样例，避免使用开发者的日常浏览器配置。浏览器打开当前源码装配的交付页与运营编辑器，逐项检查五个项目的应用、需求、证据和四个来源的曲线。CI 输出的 `synthetic-host-layout` 使用合成数据，不能作为线上交付回执、指定 Windows 桌面或实物触控证明。没有安装对应浏览器、测试中断或检查不完整都会失败。

如需在本机复测，使用 Python 3.10 或以上版本并传入本机浏览器程序的路径。例如在 PowerShell 中运行以下命令。

```powershell
python -X utf8 -B tests/browser_host.py Edge "C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"
```

### 在不同浏览器复验同一份快照

执行机与交付服务在线时，在能够通过本机转发访问私有看板的工作站上运行。工作目录为部署时使用的 GitFab 源码版本。结果写入新的私有文件，目录里不能有同名文件。

```sh
umask 077
checks=$(mktemp -d)
python3 -B tests/browser_matrix.py --source-port 17912 \
  --out "$checks/chrome.json" --out "$checks/firefox.json" \
  --out "$checks/safari.json" --out "$checks/edge.json"
```

每输出一个一次性本机地址，在相应浏览器打开该地址。一个检查完成后程序关闭该监听端口，再给出下一个地址。需要测试的浏览器少于四个时可减少 `--out` 个数。远端 Linux 测试需要将该临时端口安全转发到测试机的回环地址，禁止监听公网。不要转发测试地址给无关人员。

程序检查正在使用的 8 个页面资源与本地源码是否逐字节一致，并一次性读取五项目清单、实例状态和运营数据。当前部署须与清单里的提交、版本和镜像一致。浏览器使用同源框架加载原始资源和内存中的响应。复验服务仅接收查询和单次检查结果，无法将交互转发给发布、审批或运行接口。

通过条件包括五个项目的三种视图、接入说明、所选数据源的全部指标、曲线键盘起止定位，以及 1920×1080、1366×768、1024×768、768×1024、390×844、320×640 六种 CSS 视口的横向溢出检查。每个项目的应用、证据、需求详情以及接入、运营两个页面分别检查六种尺寸。v2 报告共 102 行，每行记录视图、预期宽度、实际宽度、内容宽度、预期高度和实际高度。复核者应检查文件中的 `client` 与实际浏览器、`manifest` 和 `metrics` 与批准的快照相符，同批次的 `fingerprints` 一致，且 `ok` 为真。浏览器标识来自用户代理。测试使用脚本交互和模拟宽度，真机触控、实际网络时延、发布写入、业务验收仍需分别留证。执行 `agent-spec verify compatibility` 可以单独核对测试工具的约束。
