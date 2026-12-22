# DEMO-02 · 任务列表筛选与计数

## 目标
保留 /tasks 的数组格式。新增 GET /tasks/view/{all|open|done}。返回 JSON 对象，items 按原顺序列出该类任务，counts 以 all、open、done 汇总整个清单。未识别的筛选值返回 400。

## 验收
- `behavior` 新建两项中文任务并重复完成第一项后，三种筛选返回正确项目和相同的计数，读取视图不改变原清单。
- `limits` 空清单和删空清单的三个计数均为 0。非法筛选不会更改清单。200 字的标题不被截断。

## 相关文档
- [业务需求](../specs/next.md)
- [必须保持的行为](delivery.md)
