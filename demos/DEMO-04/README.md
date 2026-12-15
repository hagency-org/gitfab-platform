# DEMO-04 · 发布说明生成器

示例命令为 `cargo run --locked --bin relnotes -- --version v1.0.0 --date 2026-12-14 input.json`。添加 `--digest` 可计算正文摘要。输入结构见 PRD。

## 构建与运行

在发布包的源码目录使用 Rust 1.99 stable 运行 `cargo test --locked`，再用 `docker build -t demo04:local .` 和 `docker run --rm -p 127.0.0.1:8080:8080 demo04:local` 启动。构建需要可访问镜像仓库及依赖源。

正式核对版本时，请先校验本轮证据包，再使用包内 `sh install.sh` 构建带版本号和提交标识的镜像。可以通过 `PORT=18080 sh install.sh` 指定本机映射端口。容器提供 `GET /health` 及 `GET /version`。按 Ctrl+C 停止前台容器。

## 验证依据

发布源码中的 `PRD.md` 是本次运行的输入。工坊记录了 PRD 和黑盒用例的摘要、执行命令、退出码及镜像标识。离线重建的镜像可能因环境或时间戳不同而产生新的摘要，回退应使用保留的原镜像。
