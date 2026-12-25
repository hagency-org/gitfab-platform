# 在 macOS 上配置 Hagency 工作空间

[接入步骤与角色分工](hagency-agents.md) · [Space 配置样例](../config/space.example.json)

## 日常使用

「审查房间」默认跟随发起需求的房间。需要[双房间分工](review-room.md)时，从同一 Space 选择一个独立审查房间并核对完整 ID。工坊在原房间确认和回写，在指定房间派发审查。此设置页只管理 UI 提案。

在已经配置好的 mini 桌面双击 **GitFab 工作空间设置**。已获授权的演示 Mac 可用 **06 配置 Hagency Space** 通过 SSH 打开。快捷方式从本机私有文件读取配置密钥，仅传给浏览器。浏览器清除地址片段后使用本标签页的会话存储。不要把配置密钥、设备码或授权链接转发给其他人。

- **我的账号** 用于以确认人身份回读消息、Spec 确认和看板记录。
- **管理员设置** 用于给本台 mini 连接团队专用的工坊账号。任何操作者都需要受信任的配置入口。这里的“管理员设置”是功能分组，整个配置页共用管理员访问控制。没有开放给普通访客的身份管理接口。
- **指定工作空间** 从两个账号共同可访问的有效项目里选择一个 Space。目录名只作展示，读取受 Hagency 权限限制。没有可选项时，核对 Agent 空间登记、项目状态和双方的成员关系。
- **分配 Agent** 显示可见且绑定有效的候选。角色提示来自名称，多个建议、无建议或名称冲突时请手动指定。点击启用时重新核对完整身份与可用会话，随后启动单独的 UI 工坊。
- **停用此空间** 关闭该工坊监听并保留任务、签名历史与授权。切换账号前请确认没有正在执行的任务。手动停用期间的消息不会在下次启用时重新接单。异常重启会沿用已保存的位置。
- **更换身份** 清除本机保存的授权。若需撤销设备，请在 Hagency 账号设置完成。

| 服务 | 本机端口 | 范围 |
| --- | --- | --- |
| 配置页 `gitfab-connect` | 17908 | 私有 Topcoat 页面。控制接口校验 Host、Origin、配置密钥、自定义请求头和操作类型 |
| 工坊 `gitfab-platform` | 17870 | 启用后监听。仅处理所选 Space 的 UI 提案，审批在原会话操作 |
| 内网演练入口 | 单独部署 | 演练样例、历史回执和大屏。不能授权、审批或启动真实工坊 |

浏览器访问两个本机服务时使用 `127.0.0.1`。远程管理时使用转发到同名本机端口的 SSH 隧道。不要把 17908 或 17870 接入对外演练网关。操作员核对 Agent 绑定时使用当前实例自己的操作凭据。

## 组件与目录

此版本的[登录适配器](../scripts/mini/office_oauth.py)固定办公室的客户端来源和 Pasion 发行方。使用官方设备授权流程。服务器需要已启用项目看板与 OAuth 设备授权，适配器只会登记 OAuth 客户端。人员和工坊账号由团队在 Hagency 管理。

将以下目录放在运行服务的 macOS 用户名下。下例中的 `$P` 为服务根目录，`$N` 为 `$P/native/<版本>`。使用 0700 私有目录、0600 密钥、受信任的脚本和签署或核对过的构建产物。程序从所安装的脚本位置解析目录，不能直接在源码树中运行控制器。

| 相对位置 | 内容 |
| --- | --- |
| `$N/ops/` | 从 `scripts/mini/` 复制的 `office_oauth.py` 和 `space_action.py` |
| `$N/workshop/bin/` | 同版本的 gitfab-connect、gitfab-platform、gitfab、gitfab-forge、gitfab-runner 和 agent-spec 2.0.0 |
| `$N/workshop/source/` | 导出的 GitFab 源码，含 scripts、adapters、acceptance 和 ui |
| `$N/workshop/commit` | 该版本的 40 位 Git 提交 ID |
| `$N/bin/` | Node.js 可执行文件 |
| `$P/var/space-connect/` | 本机控制密钥、OAuth 授权、私有配置及任务目录。严禁提交或放入公开交付包 |

需要系统 Python 3.9+、Git、当前仓库指定的 Rust 工具链和 rustfmt。提前拉取 `acceptance/order-check/Cargo.toml` 的锁定依赖。UI 工坊使用本机离线检查，配置中 `ui_only` 为真、`registry` 为空。完整服务交付使用[独立 Linux 环境](operations.md)。

### 启动与复核

用服务用户在已安装的目录启动配置页。密钥仅首次创建，已有密钥保持不变。

```sh
umask 077
mkdir -p "$P/var/space-connect"
key="$P/var/space-connect/portal.key"
if [ ! -e "$key" ] && [ ! -L "$key" ]; then
  /usr/bin/python3 -c 'import secrets,sys;open(sys.argv[1],"x").write(secrets.token_hex(32))' "$key"
fi
"$N/workshop/bin/gitfab-connect" --controller "$N/ops/space_action.py" --key-file "$key"
```

已配置的 mini 由用户级 launchd 运行该进程。配置服务和已启用的任务监听在服务用户登录后可用。重启配置页不会主动创建工单。仅在已授权的服务用户下启用工作空间，它会允许工坊向已核对的项目发消息和更新看板。

以下测试仅使用临时目录、本机回环地址和模拟 Matrix / Agent 回复，不访问真实账号。需要本机已安装 Chrome 和 `playwright-core`。

```sh
cargo build --locked --workspace
export AGENT_SPEC_BIN=/absolute/path/to/agent-spec
python3 -B -m unittest discover -s tests -p 'test_*space*.py' -v
node tests/connect.cjs
```

测试覆盖重复身份、授权状态脱敏、Space 变更、跨会话审批、未授权消息、双角色约束及五个 UI 提案。真实成员权限、设备在线状态、模型回应和人工验收仍须现场核对。
