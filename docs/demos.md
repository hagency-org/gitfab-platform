# 五个项目操作指南

各项目是独立 Cargo 工程。项目目录中的代码是演练参考实现。真实模型路径只提供固定构建脚手架、PRD、已批 Spec 和现有业务源码。运行某个签名版本时，应使用该任务 `release.tar.gz` 中的文件。工作目录中后续优化可能改变构建步骤。

| 项目 | 建议平台 | 检查重点 | 首批单测 / 黑盒 |
| --- | --- | --- | --- |
| [DEMO-01](../acceptance/fixtures/DEMO-01/PRD-DEMO-01-v1.md) | GitCode | 版本、健康、错误配置、安装和回退 | 7 / 9 |
| [DEMO-02](../acceptance/fixtures/DEMO-02/PRD-DEMO-02-v1.md) | GitHub | CRUD、Unicode、幂等、重启 | 3 / 20 |
| [DEMO-03](../acceptance/fixtures/DEMO-03/PRD-DEMO-03-v1.md) | GitCode | Markdown 四条规则、行号和退出码 | 4 / 8 |
| [DEMO-04](../acceptance/fixtures/DEMO-04/PRD-DEMO-04-v1.md) | GitHub | 固定分类、重复输入、逐字节结果、摘要 | 4 / 2 |
| [DEMO-05](../acceptance/fixtures/DEMO-05/PRD-DEMO-05-v1.md) | GitHub | 验签、去重、冲突、整数和分组汇总 | 4 / 5 |

正文示例在源码根目录执行。使用 `cargo test --locked --manifest-path demos/DEMO-01/Cargo.toml` 可单独运行一个项目的单元测试。其他四个项目改用对应目录。平台登记与真实仓库联调状态分别记录。

## 安装受测版本

从已经验证过的项目证据目录运行以下命令。脚本先验证归档摘要，再在本机 Docker 构建并以前台方式启动。镜像构建需要相应平台和已批准的镜像与依赖下载通道。按 Ctrl+C 停止本次安装容器。端口 19001 仅为示例。

```sh
cd "$CASE"
PORT=19001 sh install.sh
```

在另一终端执行以下只读请求。检查 `status`、`version` 和 `git_sha`，应与 `release-receipt.json` 对应。重建验证可安装性，正式回退使用 Registry 中已保存的原始 digest。

```sh
curl --fail --noproxy '*' http://127.0.0.1:19001/health
curl --fail --noproxy '*' http://127.0.0.1:19001/version
```

## DEMO-01 · 健康与版本服务

健康检查必须返回 200，版本接口回报本次 Release 和完整提交号。检查不存在的路径、非法方法、必需环境变量缺失和错误格式。配置校验失败应返回退出码 2，消息只说明变量名与原因。演示回退时同时对照上一版本和新版本，避免只根据端口可访问判定通过。

## DEMO-02 · 任务清单

在独立安装的全新实例中操作。这里的 1 指首次创建的记录，实际操作时使用响应的 id。

```sh
base=http://127.0.0.1:19001
curl --noproxy '*' -i -H 'Content-Type: application/json' -d '{"title":"核对版本回执"}' "$base/tasks"
curl --noproxy '*' -i "$base/tasks"
curl --noproxy '*' -i -X POST "$base/tasks/1/complete"
curl --noproxy '*' -i -X POST "$base/tasks/1/complete"
curl --noproxy '*' -i -X DELETE "$base/tasks/1"
curl --noproxy '*' -i "$base/tasks/1"
```

新建为 201，两次完成结果一致，删除为 204，删除后查询为 404。黑盒检查还覆盖非法 JSON、空白标题和长度边界。该示例把清单保存在内存中，进程重启清空。GitFab 自身的工作流持久化另行验证。

## DEMO-03 · Markdown 规格检查

```sh
cargo run --quiet --locked --manifest-path demos/DEMO-03/Cargo.toml -- \
  acceptance/fixtures/DEMO-03/samples/clean.md
cargo run --quiet --locked --manifest-path demos/DEMO-03/Cargo.toml -- \
  acceptance/fixtures/DEMO-03/samples/combined.md
```

比较同名 `.expected.json` 的 rule_id、severity、line、summary 和 exit_code。缺少一级标题、空链接、同级重复标题和未闭合代码围栏分别对应 MD001 至 MD004。含 error 的样例应带退出码 1，文件或用法错误返回 2。

## DEMO-04 · 发布说明

```sh
d=acceptance/fixtures/DEMO-04
cargo run --quiet --locked --manifest-path demos/DEMO-04/Cargo.toml -- \
  --version v1.0.0 --date 2026-11-12 "$d/input.json" | diff -u "$d/expected.md" -
cargo run --quiet --locked --manifest-path demos/DEMO-04/Cargo.toml -- \
  --version v1.0.0 --date 2026-11-12 --digest "$d/input.json" | diff -u "$d/expected.digest" -
```

固定版本和日期来自测试夹具。核对去重、分组、贡献者顺序及文件末尾换行。两条比较都应无差异。修改输入会改变结果和摘要。

## DEMO-05 · Open Token 账本

```sh
d=acceptance/fixtures/DEMO-05
cargo run --quiet --locked --manifest-path demos/DEMO-05/Cargo.toml -- \
  --keys "$d/keys" "$d/valid.jsonl"
cargo run --quiet --locked --manifest-path demos/DEMO-05/Cargo.toml -- \
  --keys "$d/keys" "$d/duplicate.jsonl"
```

固定样例使用自身公钥。相同 ID、相同内容只算一次。冲突、签名变更或浮点数都要失败。正式项目的事件应使用该批次的受信公钥。`./acceptance/verify-ledger.sh DEMO-05` 还会用已部署的账本程序交叉验证，并在临时副本上注入重复和篡改。演示 Token 不表示真实模型费用或经济结算。

复算前四个项目的已批准签名记录，参见[上游输入清单和离线对账](ledger-input.md)。
