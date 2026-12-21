# DEMO-04 · 发布说明生成器

## 目标
用固定输入生成顺序可复现的发布说明和摘要。

## 验收
- `labels_before_prefix` 分类先采用标签，再使用标题前缀。
- `stable_order_and_first_wins` 相同 ID 保留首条，按固定顺序输出条目和贡献者，重复渲染结果相同。
- `empty_and_digest` 空输入只生成标题，已知文本的 SHA-256 摘要符合预期。
- `errors_locate_bad_record` 错误包含异常记录序号，拒绝无效日期。

## 相关文档
- [项目需求](../../../acceptance/fixtures/DEMO-04/PRD-DEMO-04-v1.md)
- [冻结用例](../../../acceptance/fixtures/DEMO-04/cases.json)
