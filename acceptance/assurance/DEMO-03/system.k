# DEMO-03 · acceptance/fixtures/DEMO-03/PRD-DEMO-03-v1.md
import ael
import ael.impl
import ael.ref

ael.Component("markdown") {
    title = "Markdown 检查器"
    statement = "文件和标准输入遵守同一套 Markdown 规则，输出与退出状态一致。"
    preserves = [ref.invariant("markdown_contract")]
}
impl.Bind(ref.component("markdown")) { owns = [impl.glob("src/**"), impl.glob("checks/**")] }
ael.Invariant("markdown_contract") {
    title = "DEMO-03 · Markdown 检查器"
    statement = "文件和标准输入遵守同一套 Markdown 规则，输出与退出状态一致。"
    scope = [ref.component("markdown")]
    category = "consistency"
}
impl.Bind(ref.invariant("markdown_contract")) {
    verified_by = [impl.file("checks/inputs.sha256")]
    obligations = [
        impl.Obligation("file_diagnostics") {
            property = "文件输入的规则、严重性、行号、汇总和退出码符合预期。"
            critical = True
            scopes = ["native"]
            requires = [
                impl.Verify {
                    verifier = impl.symbol("file_diagnostics", file = "tests/contract.rs")
                    method = "integration_test"
                    argument = "逐一对照 7 份 Markdown 文件和对应的 JSON 预期结果。"
                }
            ]
        }
        impl.Obligation("stdin_diagnostics") {
            property = "标准输入读取混合违规时，诊断与文件模式的预期一致。"
            critical = True
            scopes = ["native"]
            requires = [
                impl.Verify {
                    verifier = impl.symbol("stdin_diagnostics", file = "tests/contract.rs")
                    method = "integration_test"
                    argument = "从标准输入提供混合样例，复用该文件的诊断与退出码。"
                }
            ]
        }
    ]
}
