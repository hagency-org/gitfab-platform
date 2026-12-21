# DEMO-01 · acceptance/fixtures/DEMO-01/PRD-DEMO-01-v1.md
import ael
import ael.impl
import ael.ref

ael.Component("service") {
    title = "健康与版本服务"
    statement = "启动前拒绝错误配置，服务启动后按约定返回健康状态和版本信息。"
    preserves = [ref.invariant("service_contract")]
}
impl.Bind(ref.component("service")) { owns = [impl.glob("src/**"), impl.glob("checks/**")] }
ael.Invariant("service_contract") {
    title = "DEMO-01 · 健康与版本服务"
    statement = "启动前拒绝错误配置，服务启动后按约定返回健康状态和版本信息。"
    scope = [ref.component("service")]
    category = "consistency"
}
impl.Bind(ref.invariant("service_contract")) {
    verified_by = [impl.file("checks/inputs.sha256")]
    obligations = [
        impl.Obligation("reject_invalid_config") {
            property = "启动时拒绝缺少版本、提交号格式错误和令牌过短的配置，诊断不回显受测敏感值。"
            critical = True
            scopes = ["native"]
            requires = [
                impl.Verify {
                    verifier = impl.symbol("reject_invalid_config", file = "tests/contract.rs")
                    method = "integration_test"
                    argument = "对三组错误环境分别启动进程，核对退出码 2 和标准错误。"
                }
            ]
        }
        impl.Obligation("serve_release") {
            property = "健康和版本接口给出配置状态、版本及提交号，未知路径和错误方法分别返回 404 和 405。"
            critical = True
            scopes = ["native"]
            requires = [
                impl.Verify {
                    verifier = impl.symbol("serve_release", file = "tests/contract.rs")
                    method = "integration_test"
                    argument = "启动新服务，按顺序检查四个 HTTP 请求的状态码和响应体。"
                }
            ]
        }
    ]
}
