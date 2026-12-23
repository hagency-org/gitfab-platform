# DEMO-01 · 运行版本核对

## 目标
增加 GET /compare/<预期完整 SHA>。从实例配置读取实际版本，使用与 /version 一致的值。成功时返回 JSON，键为 version、git_sha 和布尔值 matches。前端依据已签名回执提供期望提交。

## 验收
- `behavior` 完整的 40 位小写十六进制 SHA 与实际值相等时返回 200 和 matches=true。只改变最后一位也要返回 200 和 matches=false。
- `limits` 截断、非十六进制或超长的期望值返回 400 和错误码 invalid_sha，不回显原值。对已知比较路径使用 POST 返回 405。

## 相关文档
- [业务需求](../specs/next.md)
- [必须保持的行为](delivery.md)
