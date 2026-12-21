# DEMO-02 · acceptance/fixtures/DEMO-02/PRD-DEMO-02-v1.md
import ael
import ael.impl
import ael.ref

ael.Component("tasks") {
    title = "任务清单 API"
    statement = "每次启动得到空清单，创建、完成、查询和删除具有确定的顺序与错误语义。"
    preserves = [ref.invariant("tasks_contract")]
}
impl.Bind(ref.component("tasks")) { owns = [impl.glob("src/**"), impl.glob("checks/**")] }
ael.Invariant("tasks_contract") {
    title = "DEMO-02 · 任务清单 API"
    statement = "每次启动得到空清单，创建、完成、查询和删除具有确定的顺序与错误语义。"
    scope = [ref.component("tasks")]
    category = "consistency"
}
impl.Bind(ref.invariant("tasks_contract")) {
    verified_by = [impl.file("checks/inputs.sha256")]
    obligations = [
        impl.Obligation("task_lifecycle") {
            property = "中文任务创建、重复完成、列表顺序、标题长度边界、无效输入、删除及 ID 不复用均符合冻结用例。"
            critical = True
            scopes = ["native"]
            requires = [
                impl.Verify {
                    verifier = impl.symbol("task_lifecycle", file = "tests/contract.rs")
                    method = "integration_test"
                    argument = "在同一新进程内依次执行 20 个请求，沿用创建返回的任务 ID 检查后续操作。"
                }
            ]
        }
    ]
}
