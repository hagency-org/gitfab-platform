# 部署目标与现场复验

原工坊继续使用[正式发布流程](production.md)。附加目标的管理员负责登记机器、安装执行器和校验回执。Hagency 无需安装插件。mini 运行原生工坊，构建、容器和集群操作留在获得授权的目标。项目不能通过房间文本选择主机、远端命令、密钥或集群。

## 先验证运行主机

从仓库根目录执行下列命令。测试使用本机 Rust 编译器生成回环探针，每次使用独立临时目录和测试密钥。它会实际启动和停止子进程，覆盖版本不符、自动恢复、显式回退、重启、独占锁和签名校验。该测试不需要云凭据或生产服务。

```sh
cargo test --locked -p gitfab-runner --features host-qualification --test target-host -- --test-threads=1
```

[原生主机检查](../.github/workflows/native-targets.yml)会在涉及执行器的合并请求中分别使用 Windows、Linux 和 Intel macOS。Apple Silicon 主机在本机执行相同命令，保留独立回执。逐个系统查看检查结果与 `rustc -vV` 的主机信息。通过只代表该系统上的 CPU 探针和执行器行为已核对。五个项目的实际交付、桌面端输入、GPU 计算和集群部署均需各自的运行证据。

## 先选验证范围

| 目标 | 适配方式 | 现场要核对的内容 |
|---|---|---|
| macOS、Linux、Windows CPU | `native`，x86_64 或 aarch64 | 对应系统的实际程序、交付测试、健康、版本、失败回退 |
| Apple Silicon | macOS aarch64 原生 | Metal 实际计算、回读结果、应用设备接口 |
| NVIDIA、AMD | Linux 原生、Linux 容器或 Kubernetes，Windows 可指定原生设备 | 所需设备、驱动、运行库和实际运算。仅看到设备清单不足以确认可用 |
| Linux 容器 | `docker`，本机 Unix 套接字 | 固定摘要、镜像系统和架构、容器归属、清单、回环探活 |
| 已有云集群 | `kubernetes`，指定 Linux Deployment 和服务 | 上下文、命名空间、镜像、资源版本、节点选择、设备限额、滚动更新和服务回读 |

此表列出执行器允许的配置。每次验收都要逐台勾选有原始证据的组合。没有对应设备时写“未实测”。驱动安装、跨平台编译、将程序复制到设备、创建集群和分发凭据由环境维护者完成。不要把 Linux 二进制改名为 Windows 程序。

两种通道的记录分别保存。`qualification` 用于候选提交或[独立的 GPU 测试](../acceptance/device/README.md)，不生成生产发布。`release` 要求已完成的正式归档、独立的发布签名、目标测试和限时部署授权。不同环境分别生成密钥。正式部署使用独立身份，签发人、目标授权人和执行器不得共用私钥。

## 登记节点

在对应操作系统编译 `cargo build --locked --release -p gitfab-runner -p gitfab-events`。安装 `gitfab-target` 和 `gitfab`。在受控的发布工作站另行构建 `gitfab-platform`。每个项目和节点使用独立、不可公开的目录。原生程序在执行器账号下运行，需使用专用低权限用户和隔离网络。执行器清空程序环境并切换至临时目录，但不提供操作系统沙箱。样例应用可能监听全部网卡，在宿主机防火墙或网络命名空间限制访问。无状态程序不应把业务数据放在临时目录。

在每位保管人自己的机器上依次用对应的角色名运行密钥生成命令。私钥留在原机，Unix 文件权限 0600，Windows 按账号限制 ACL。通过可信渠道交换公钥，分别填入 `target.json`。以下为资格测试示例，替换尖括号占位内容后才能使用。

```sh
gitfab keygen --key-id approver --dir "$APPROVER_KEYS"
gitfab keygen --key-id runner --dir "$RUNNER_KEYS"
gitfab keygen --key-id publisher --dir "$PUBLISHER_KEYS"
```

```json
{
  "schema_version": "gitfab.target.v1",
  "node": "linux-west",
  "lane": "qualification",
  "project": "DEMO-02",
  "os": "linux",
  "arch": "x86_64",
  "device": "cpu",
  "runtime": "native",
  "port": 18082,
  "wait_seconds": 15,
  "approver": "<授权人公钥>",
  "runner": "<目标执行器公钥>"
}
```

- `gitfab-target --home "$TARGET" inspect` 只检查配置。返回 `tested=false` 时不能据此宣称机器通过验证。
- 正式目标的 `lane` 填 `release`，另加 `publisher` 公钥项。配置全部字段都参与摘要。改动任一字段需要新目录和新授权。
- Docker 默认用 `/var/run/docker.sock`。无特权服务用 `docker_socket` 指定当前用户 `/run/user/<uid>/.../docker.sock` 原路径。拒绝远端套接字和符号链接。不读取活动 Docker 上下文。执行前将对应摘要镜像放到本机。执行器不拉取或推送镜像。容器使用只读文件系统、受限权限、进程上限和回环端口映射。
- 原生程序按操作系统命名为 `program` 或 `program.exe`。01 不带参数，其余项目调用 `serve`。应用接收 `PORT`、`DEMO_RELEASE_VERSION`、`DEMO_GIT_SHA` 和 `GITFAB_DEVICE`，返回 `/health` 的 `status=ok`、`/version` 的 `version` 和 `git_sha`。非 CPU 还要用 `/device` 返回匹配的 `device`、`verified=true`、版本和提交。应用应在实际设备运算成功后才返回通过。五个 CPU 项目的基线没有提供 GPU 业务算例。

## 准备工件与授权

在授权工作站创建 `$TARGET/1`。后续序号逐次加一，原有目录不能覆盖。资格测试填写自己的提交和测试版本，容器另加 `image` 的 `registry/path@sha256:…` 不可变引用。

```json
{"schema_version":"gitfab.qualification.v1","project":"DEMO-02","tag":"v0.1.0","sha":"<完整小写提交号>"}
```

正式发布时由独立签发人从原交付包生成 `candidate.json`。操作会重新校验原归档、签名、公钥、正式任务、确认、发布和健康状态，演练、回退以及未完成的记录不能签发。

```sh
gitfab-platform target-proof "$BUNDLE" --keys "$TRUST_ROOT" \
  --publisher "$PUBLISHER_KEYS/publisher.key" >"$TARGET/1/candidate.json"
```

同目录放入真实 SPDX 2.2 或 2.3 清单 `sbom.json` 和 `agent-spec verify delivery --format json` 的全通过结果 `delivery.json`。原生还需对应二进制。正式容器及集群使用原发布镜像和原始 SBOM 字节。重新打包或跨架构重建的镜像需要相应的新发布证明。

正式环境的测试负责人需在实测同一目标时保留以下额外字段，和原报告一起交给授权人复核。缺失时授权失败。禁止将另一台设备的报告补写字段后提交。

| 字段 | 要求 |
|---|---|
| `project`、`sha`、`tag` | 对应真实发布和提交 |
| `device`、`os`、`arch` | 运行测试的目标环境 |
| `artifact` | 原生为带 `sha256:` 前缀的文件摘要，其他为固定的完整镜像引用 |
| `sbom` | 目标 SPDX 文件的原始字节摘要，带 `sha256:` 前缀 |

签署之前核对工件来源、实际测试记录、预期版本和目标。执行器核验签名、摘要与运行响应，不替人复核源代码与原生编译链。授权文件放在最后，传输应先写临时文件，再在目标目录原子更名为 `order.json`。

```sh
gitfab-target --home "$TARGET" authorize --sequence 1 --previous 0 \
  --key "$APPROVER_KEYS/approver.key" --ttl 900 >"$TARGET/1/order.json"
gitfab-target --home "$TARGET" run --key "$RUNNER_KEYS/runner.key" --stay
```

`--previous` 填上一次确认健康的版本序号，首次为 0。两台机器先同步时钟。指令有效期为 1 至 86400 秒。原生正式环境使用 `--stay`，由系统进程管理器监督。资格测试省略此参数可一次执行多条连续指令，退出即停止原生测试进程。Docker 和 Kubernetes 中成功部署的工作负载会保留。要停止监听新指令，在目录中创建 `stop`，重新启动前先由管理员移走该文件。

## 验证回退和故障

- 读取 `receipts.jsonl`。核对启动时间、操作耗时、目标、签名、订单、活动序号、提交和诊断。`active` 表示最后一次核验结果。服务当前状态仍需实时探测。`elapsed_ms` 从切换开始计算，不含标签、构建、传输和审批。
- 上一版本经复核仍健康且未发生切换时记为 `previous_preserved`。切换后失败则尝试恢复上一次健康版本并复验，成功记 `auto_rollback`。失败且没有可用版本时记 `failed` 或 `rollback_failed` 并停止。只清理执行器自己创建的原生子进程或具备确切 ID 的新容器。
- 显式回退也必须签署新序号。例如从第 2 版退到第 1 版，用 `authorize --sequence 3 --previous 2 --rollback 1`，其余参数同前。保留原目录和镜像，回退前会重算摘要。
- 未完成的操作留有 `pending.json`。此时先停止发单、备份整目录、复查实际服务和末条签名，确认切换结果及恢复方案后再人工处置。禁止为继续运行直接清掉标记。重启时复核历史并重新启动受管原生应用。错误或半写入的新指令会被拒绝，已运行的健康服务保留。
- 通过独立渠道保存末条 `tip` 和已核准的配置。持续运行时可取最后一条规范 JSON 的 SHA-256 摘要，计算时排除末尾换行，加上 `sha256:` 前缀。验证者使用可信配置与末条摘要运行 `gitfab-target --home "$COPY" verify --tip "$TIP"`。不能只凭待验目录自行提供的密钥与摘要做结论。

## Kubernetes 的操作边界

`runtime` 填 `kubernetes`，`cluster` 对象包含 `context`、`namespace`、`deployment`、`container`、`service` 和 `config_digest`。名称使用小写字母、数字和连接符。管理员另行安装可信的 `$TARGET/kubeconfig`，将其完整文件摘要写入配置。使用专用账号和最小权限，限定 Deployment 的读取、更新、观察和指定服务的代理读取。不得把凭据打进证据包。

预先配置工作负载、正确的服务端口、系统与架构的节点选择器以及 GPU 资源上限。首次接管只核对已经运行的相同镜像，不创建资源。后续只允许同仓库的镜像摘要更新。执行器使用 [kubectl JSON Patch](https://kubernetes.io/docs/reference/kubectl/generated/kubectl_patch/) 同时测试资源版本、容器名和旧镜像。检查[设备资源](https://kubernetes.io/docs/tasks/manage-gpus/scheduling-gpus/)与滚动部署状态后，再用[服务代理](https://kubernetes.io/docs/tasks/access-application-cluster/access-cluster-services/)探活。若他人已更换镜像或上下文不符，停止操作并由维护人处理。对补丁的离线测试不代替云上验证。
