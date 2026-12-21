# DEMO-03 · Markdown 检查器

## 目标
区分 Markdown 错误和警告，定位行号并限制输入长度。

## 验收
- `empty_and_mixed` 空文档和混合违规报告正确的错误数、警告数和围栏行号。
- `ignores_code` 代码围栏与行内代码里的标记不触发空链接告警。
- `warnings_do_not_fail` 只有重复标题警告的文档返回 0。
- `bounded` 接受大小上限内的输入，超出一个字节时拒绝。

## 相关文档
- [项目需求](../../../acceptance/fixtures/DEMO-03/PRD-DEMO-03-v1.md)
- [冻结用例](../../../acceptance/fixtures/DEMO-03/cases.json)
