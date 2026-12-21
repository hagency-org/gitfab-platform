# DEMO-02 · 任务清单 API

## 目标
按顺序管理任务，正确处理中文标题与重复请求。

## 验收
- `create_complete_delete` 新建任务去掉标题空格，重复完成结果相同，删除后不复用 ID。
- `malformed_inputs_do_not_create` 无效 JSON、空标题和错误路径不增加任务。
- `title_uses_scalar_length` 允许 200 个汉字，拒绝 201 个汉字。

## 相关文档
- [项目需求](../../../acceptance/fixtures/DEMO-02/PRD-DEMO-02-v1.md)
- [冻结用例](../../../acceptance/fixtures/DEMO-02/cases.json)
