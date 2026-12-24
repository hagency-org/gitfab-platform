# DEMO-02 候选镜像的浏览器复验

用同一次 Linux 测试产出的镜像启动两个临时实例。独立审查可以据此核对真实页面、接口响应和测试报告。当前脚本针对任务清单的页面结构，只用于生产分工中的 DEMO-02。

## 部署前准备

在受控的 Linux x86_64 执行机准备 Docker、Node.js、Chromium 和可信版本的 GitFab 源码与二进制。`tests/task_browser.cjs` 需要能够加载 `playwright-core`。将已核对的依赖安装在平台根目录的 `node_modules`，例如本次复验使用 `playwright-core` 1.62.1。脚本默认运行 `/usr/bin/chromium`。观察程序和签名私钥不能放进 Agent 修改的项目。协调节点无需安装 Docker。

以下路径均为绝对路径。`LINUX` 是候选测试所在的 Runner 目录，`BIN` 是该机的 GitFab 二进制目录。首次在独立观察端创建专用密钥，已存在时复用经核对的原密钥。请勿使用发布签名私钥。

```sh
umask 077
mkdir -p "$LINUX/checks"
"$BIN/gitfab" keygen --key-id workshop --dir "$LINUX/checks/browser-keys"
sha256sum "$LINUX/checks/browser-keys/workshop.pub"
```

只把公钥通过受控通道传给执行工作站。独立核对其 SHA-256 后，存放在 `$WORKER/browser-trust/workshop.pub`。目录权限用 0700，公钥和证据文件用 0600，文件必须属于运行工坊工作站的用户。两个目录 `browser-trust`、`browser` 任一存在即启用检查。缺公钥、缺文件或不匹配都会停止送审。

## 每轮测试后、送审前

使用单步领取方式或在执行工作站领取审查任务前暂停该工作站。取得已测试的任务号 `TASK` 和完整提交 `SHA`，从可信平台源码根目录运行下面的命令。

```sh
python3 -B scripts/task_browser.py --home "$LINUX" --bin-dir "$BIN" \
  --task "$TASK" --sha "$SHA"
```

输出目录是 `$LINUX/checks/browser/$TASK-$ROUND`，轮次从 0 开始。程序核对候选记录、Linux 测试报告、镜像、Spec 和检查脚本摘要。两个实例结束后清理，已封存的目录不可覆盖。复验会创建、重复完成和删除测试任务，运行对象仅限新建的隔离副本。

通过受控连接将 `manifest.json`、`receipt.json` 和 `page.png` 传到工作站的临时私有目录 `STAGE`，保持上述权限。在同一文件系统验签，再移入本轮位置。`BIN` 此处指工作站的二进制目录。

```sh
set -eu
umask 077
"$BIN/gitfab" check-manifest "$STAGE" --keys "$WORKER/browser-trust"
mkdir -p "$WORKER/browser"
dest="$WORKER/browser/$TASK-$ROUND"
test ! -e "$dest" && test ! -L "$dest" || exit 1
mv "$STAGE" "$dest"
```

恢复工作站。审查前会重新验签，逐项比较任务号、轮次、Spec、提交、镜像、Linux 报告、测试脚本及预期结果。只将验证后的结果摘要交给审查 Agent。新轮次必须重新生成证据。另存签名目录及独立信任的公钥，便于复核。

## 结果的适用范围

脚本核对中文草稿在三种筛选间保留、计数与接口一致、重复完成、删除后 404、标题边界，以及第二个独立实例为空且窄屏无横向溢出。中文组合输入通过 Chromium 的调试协议驱动。现场仍须验证真实系统输入法、上线地址与版本。两个进程的数据隔离不能证明一个共享进程支持多租户。

协议回归可执行 `python3 -B -m unittest discover -s tests -p 'test_candidate_review.py'`。浏览器复验、独立审查、平台合入和人工确认各有独立记录。
