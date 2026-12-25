# 单台 GPU 复验

本目录是独立资格项目。请仅在已授权的设备上运行，工具会短时占用 GPU，计算 4096 个整数并逐个读回核对。设备类型必须与驱动和机器相符。Apple 使用 Apple Silicon 和 Xcode 命令行工具，NVIDIA 使用 Linux CUDA 的 nvcc，AMD 使用 Linux ROCm 的 hipcc。需要 Python 3.10+、Git、Rust 和 agent-spec 2.0.0。

在干净的 Git 检出目录中运行。用实际设备与一个未使用的输出路径替换示例值。脚本从当前 HEAD 导出本目录，编译探针，执行两项交付测试，再由执行器启动同一个程序，检查健康、版本、提交和设备结果。进程只监听本机回环，确认后停止。编译或实际计算失败时不会退到 CPU。

```sh
cargo build --locked -p gitfab-runner -p gitfab-events
python3 -B acceptance/device/qualify.py apple --node mac-lab \
  --bin-dir target/debug --out "$HOME/apple-check-01"
```

将输出的末条摘要另存于受信任的记录中。交接时保留公钥配置、回执和测试结果，复核命令见[部署目标](../../docs/targets.md)。两把临时密钥仅用于设备自检，随临时目录一起移除。探针的 SPDX 文件只列出本次探针工件。SDK、驱动及平台运行库的许可与版本需要单独记录。

该结果只验证当前机器。它不证明某个业务项目能使用 GPU，不能计入生产回执、四类协作节点或五个示范项目的交付次数。
