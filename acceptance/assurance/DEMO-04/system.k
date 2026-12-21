# DEMO-04 · acceptance/fixtures/DEMO-04/PRD-DEMO-04-v1.md
import ael
import ael.impl
import ael.ref

ael.Component("release") {
    title = "发布说明生成器"
    statement = "给定固定输入、版本和日期，发布说明和摘要均可复现。"
    preserves = [ref.invariant("release_contract")]
}
impl.Bind(ref.component("release")) { owns = [impl.glob("src/**"), impl.glob("checks/**")] }
ael.Invariant("release_contract") {
    title = "DEMO-04 · 发布说明生成器"
    statement = "给定固定输入、版本和日期，发布说明和摘要均可复现。"
    scope = [ref.component("release")]
    category = "consistency"
}
impl.Bind(ref.invariant("release_contract")) {
    verified_by = [impl.file("checks/inputs.sha256")]
    obligations = [
        impl.Obligation("notes_bytes") {
            property = "分组、排序、贡献者和行尾换行与基准文本逐字节一致。"
            critical = True
            scopes = ["native"]
            requires = [
                impl.Verify {
                    verifier = impl.symbol("notes_bytes", file = "tests/contract.rs")
                    method = "integration_test"
                    argument = "传入固定版本及日期，用 expected.md 比对完整标准输出。"
                }
            ]
        }
        impl.Obligation("notes_digest") {
            property = "摘要模式返回冻结样例的预期摘要。"
            critical = True
            scopes = ["native"]
            requires = [
                impl.Verify {
                    verifier = impl.symbol("notes_digest", file = "tests/contract.rs")
                    method = "integration_test"
                    argument = "对同一输入执行 --digest，去除首尾空白后与 expected.digest 比较。"
                }
            ]
        }
    ]
}
