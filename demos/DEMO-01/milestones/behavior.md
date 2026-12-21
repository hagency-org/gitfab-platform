# DEMO-01 · 健康与版本服务

## 目标
从配置启动健康服务，报告版本并拒绝无效请求。

## 验收
- `valid_config_defaults_the_port` 默认监听 8080，也能采用显式配置的端口。
- `missing_values_are_named` 缺少版本或提交号时，错误点明对应变量名。
- `malformed_values_are_refused_without_echo` 拒绝格式错误的版本、非小写提交号，错误信息不回显输入值。
- `short_admin_token_is_refused_without_echo` 拒绝短令牌且不回显令牌，接受长度为 16 的令牌。
- `health_and_version` 健康检查返回配置状态，版本接口返回版本和完整提交号。
- `unknown_path_and_wrong_method` 未知路径返回 404，已知路径上的不支持方法返回 405。
- `serves_over_tcp` 从 TCP 套接字读回 HTTP 200、JSON 类型和版本内容。

## 相关文档
- [项目需求](../../../acceptance/fixtures/DEMO-01/PRD-DEMO-01-v1.md)
- [冻结用例](../../../acceptance/fixtures/DEMO-01/cases.json)
