# DEMO-05 · Open Token 账本

## 目标
按签名和事件身份复算用量，异常记录不计入有效结果。

## 验收
- `valid_and_duplicate` 正常样例总额为 13，重复事件只计一次，模块小计正确。
- `conflicts_exclude_total` 冲突的事件 ID 对应两处行号，结果不包含总额。
- `invalid_amounts_or_signatures` 浮点用量和签名篡改返回对应的错误类型和行号。
- `no_keys_no_credit` 未知公钥和无效 JSON 都不能通过校验。

## 相关文档
- [项目需求](../../../acceptance/fixtures/DEMO-05/PRD-DEMO-05-v1.md)
- [冻结用例](../../../acceptance/fixtures/DEMO-05/cases.json)
