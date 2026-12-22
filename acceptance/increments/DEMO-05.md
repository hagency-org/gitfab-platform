# DEMO-05 · 已签名事件的四维对账

## 目标
ledger 增加 --report audit。沿用原签名校验及事件去重，JSON 只输出 ok、events、duplicates、total、dimensions。dimensions 在 project、module、spec、contributor 下分别给出 groups 和 total，不返回个人身份。保持原始 JSON 与 Markdown 接口。

## 验收
- `behavior` 有效记录和重复记录分别返回正确计数，四个维度去重后与原有总数一致。输出中没有贡献者的 Matrix ID 或原始事件。
- `limits` 冲突、签名被篡改和非整数依次返回原错误行与退出码 1，没有部分汇总。重复输入同一文件只影响记录数和重复数。

## 相关文档
- [业务需求](../specs/next.md)
- [必须保持的行为](delivery.md)
