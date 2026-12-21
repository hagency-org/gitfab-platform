# DEMO-05 · acceptance/fixtures/DEMO-05/PRD-DEMO-05-v1.md
import ael
import ael.impl
import ael.ref

ael.Component("ledger") {
    title = "Open Token 账本"
    statement = "签名正确的事件只记一次，冲突、篡改和非整数用量都不能通过校验。"
    preserves = [ref.invariant("ledger_contract")]
}
impl.Bind(ref.component("ledger")) { owns = [impl.glob("src/**"), impl.glob("checks/**")] }
ael.Invariant("ledger_contract") {
    title = "DEMO-05 · Open Token 账本"
    statement = "签名正确的事件只记一次，冲突、篡改和非整数用量都不能通过校验。"
    scope = [ref.component("ledger")]
    category = "consistency"
}
impl.Bind(ref.invariant("ledger_contract")) {
    verified_by = [impl.file("checks/inputs.sha256")]
    obligations = [
        impl.Obligation("ledger_totals") {
            property = "正常及重复事件输入的统计结果与冻结账本一致。"
            critical = True
            scopes = ["native"]
            requires = [
                impl.Verify {
                    verifier = impl.symbol("ledger_totals", file = "tests/contract.rs")
                    method = "integration_test"
                    argument = "用随样例提供的测试公钥校验正常文件和重复文件。"
                }
            ]
        }
        impl.Obligation("reject_invalid_events") {
            property = "同 ID 冲突、篡改和浮点用量返回预期错误和失败状态。"
            critical = True
            scopes = ["native"]
            requires = [
                impl.Verify {
                    verifier = impl.symbol("reject_invalid_events", file = "tests/contract.rs")
                    method = "integration_test"
                    argument = "分别运行三份异常样例，逐一核对错误信息与退出码。"
                }
            ]
        }
    ]
}
