# DEMO-03 · PR 文档检查结果的定位与重跑

## 目标
在 POST /review 接受包含 commit、path、text 三个字符串的 JSON，限制为小写 40 位十六进制提交和仓库内相对 .md 路径。将正文交给现有检查器。响应的 commit 和 path 保持原值，report 与原 /check 逐字段一致。不得读取磁盘或访问网络。

## 验收
- `behavior` 提交、文件、行号和错误原文一起返回。修正第 2 行后对新的提交复查，不得复用旧诊断。
- `limits` 拒绝绝对路径、父目录、反斜杠、非 Markdown 路径、缩写提交和缺失字段，返回 400。保留原 /check。

## 相关文档
- [业务需求](../specs/next.md)
- [必须保持的行为](delivery.md)
