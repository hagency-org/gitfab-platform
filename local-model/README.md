# 本地开源模型交付资料

这里提供模型安装、权重核对、微调参数样例和一次固定输入的离线推理。目标环境为 Linux x86_64 CPU、Python 3.9+、CMake、Ninja、C/C++ 编译器、Git 和 curl。建议为下载、编译及临时文件预留 5 GiB。数据准备阶段需要访问公开来源，复核和运行时可以断网。

此资料可独立使用。模型未加入任何项目，不获取聊天或代码。运行校验不授予角色、使用额度、审批、派工或部署权限。

| 项目 | 固定版本与用途 |
| --- | --- |
| [llama.cpp b12977](https://github.com/ggml-org/llama.cpp/tree/1579b02545274244eb159d204218d8dfab37baf0) | 仅编译 CPU 的 `llama-completion`。[工具许可](https://github.com/ggml-org/llama.cpp/blob/1579b02545274244eb159d204218d8dfab37baf0/LICENSE) |
| [Qwen2.5 0.5B Instruct GGUF](https://huggingface.co/Qwen/Qwen2.5-0.5B-Instruct-GGUF/tree/9217f5db79a29953eb74d5343926648285ec7e67) | 491 400 032 字节的 Q4_K_M 推理文件。[模型许可](https://huggingface.co/Qwen/Qwen2.5-0.5B-Instruct-GGUF/blob/9217f5db79a29953eb74d5343926648285ec7e67/LICENSE) |
| [Qwen2.5 0.5B Instruct 原始模型](https://huggingface.co/Qwen/Qwen2.5-0.5B-Instruct/tree/7ae557604adf67be50417f59c2c2f167def9a775) | 988 097 824 字节的 Safetensors 和模型结构配置。用于核对适配器目标。[模型许可](https://huggingface.co/Qwen/Qwen2.5-0.5B-Instruct/blob/7ae557604adf67be50417f59c2c2f167def9a775/LICENSE) |

请从各自的公开源获取文件。本目录不分发模型或推理工具。离线交接时一并保存上游许可、版本、获取记录和校验结果。模型来源及完整摘要见 [weights.lock.json](weights.lock.json)。下载前确认使用的是已核验的 GitFab 版本。清单和校验脚本来自同一仓库，不能替代独立的交付签名。

## 1. 从本目录准备隔离环境

在同一个 Bash 会话执行下列各段，避免在业务仓库中生成权重、缓存或构建结果。

```bash
set -euo pipefail
umask 077
KIT=$(pwd -P)
LAB=$(mktemp -d)
mkdir "$LAB/weights"
python3 -B "$KIT/validate.py" config

git clone --depth=1 --branch b12977 https://github.com/ggml-org/llama.cpp "$LAB/engine"
test "$(git -C "$LAB/engine" rev-parse HEAD)" = 1579b02545274244eb159d204218d8dfab37baf0
cmake -S "$LAB/engine" -B "$LAB/engine/build" -G Ninja \
  -DCMAKE_BUILD_TYPE=Release -DLLAMA_BUILD_SERVER=OFF -DLLAMA_BUILD_UI=OFF \
  -DLLAMA_BUILD_EXAMPLES=OFF -DLLAMA_BUILD_TESTS=OFF -DLLAMA_OPENSSL=OFF \
  -DGGML_CUDA=OFF -DGGML_VULKAN=OFF -DGGML_HIP=OFF -DGGML_NATIVE=OFF \
  -DGGML_METAL=OFF -DGGML_BLAS=OFF -DBUILD_SHARED_LIBS=OFF
cmake --build "$LAB/engine/build" --target llama-completion -j 4
"$LAB/engine/build/bin/llama-completion" --version
```

## 2. 取回权重并核验

```bash
gguf=https://huggingface.co/Qwen/Qwen2.5-0.5B-Instruct-GGUF/resolve/9217f5db79a29953eb74d5343926648285ec7e67
base=https://huggingface.co/Qwen/Qwen2.5-0.5B-Instruct/resolve/7ae557604adf67be50417f59c2c2f167def9a775
file=qwen2.5-0.5b-instruct-q4_k_m.gguf
curl -q --proto '=https' --proto-redir '=https' -fsSL "$gguf/$file" -o "$LAB/weights/$file"
python3 -B "$KIT/validate.py" inference --directory "$LAB/weights" > "$LAB/inference.json"
for file in config.json model.safetensors; do
  curl -q --proto '=https' --proto-redir '=https' -fsSL "$base/$file" -o "$LAB/weights/$file"
done
python3 -B "$KIT/validate.py" base --directory "$LAB/weights" > "$LAB/base.json"
cat "$LAB/inference.json" "$LAB/base.json"
```

核对两个结果中的 `ok`、文件字节数和 SHA-256。原始权重还要通过 24 层、每层两个投影张量的名称与输入维度检查。校验失败先核对实际文件和版本。禁止跳过摘要检查或将清单改成错误文件的摘要。

## 3. 在没有外网的执行环境复验

需要可以执行的本地程序、已核对的模型和本目录。换机器时先在目标架构上核对二进制及动态库，再执行以下命令。程序的 `--offline` 只限制本次引擎行为，不改变主机网络配置。

```bash
python3 -B "$KIT/validate.py" probe --directory "$LAB/weights" \
  --program "$LAB/engine/build/bin/llama-completion" > "$LAB/probe.json"
cat "$LAB/probe.json"
```

预期进程退出码 0、`ok=true`、`training=false`、`offline.answer=WAIT`。固定提示词明确要求返回 WAIT。该测试只验证权重可加载以及能否生成约定文本。它不测模型判断正确率，也不代表审批结果。仅使用 2 个 CPU 线程、0 层 GPU、上下文 512，最多输出 8 个 token。推理限时 90 秒，输入、输出和程序的摘要写入结果。若引擎版本不符、模型损坏、超时或响应偏离预期，保留错误类别并停止。无需维护后台进程。

## 4. 微调参数如何使用

[lora.example.json](lora.example.json) 是未启用的参数样例。实际训练与微调不在本次演练范围内。只交付配置和验证方法，测试脚本没有训练、下载适配器或上传功能。

- 后续如有独立批准的实验，复制样例到新的隔离目录。原始模型和 tokenizer 均使用锁定的原始仓库版本，分别保存来源与校验值。适配器需绑定同一原始权重和架构，禁止将 GGUF 文件填为训练底座。
- `adapter` 字段对应 [PEFT 的 LoRA 配置](https://huggingface.co/docs/peft/package_reference/lora)。参数示例为 `r=8`、`lora_alpha=16`、`lora_dropout=0.05`，适配注意力的 `q_proj` 和 `v_proj`。学习率与批大小等在 `optimizer_example` 中单独列出。参数只用于说明配置结构。
- 数据样例采用 JSONL，每条一行。仅用合成样例，按项目隔离训练与留出集，禁止输入生产会话、代码、凭据或客户材料。示例行是 `{"instruction":"给出示例状态","input":"尚未确认","output":"WAIT"}`。
- 复核前记录基线、数据范围、评估条目、通过条件和停止条件。检查样本来源、留出集泄漏、缺失字段、算力和权限。存在任一问题时停止。新适配器需要独立版本和摘要。回退时卸载适配器并重新核对原始模型。是否引入工作空间由项目负责人另行决定。
