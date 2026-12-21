mod support;

#[test]
fn task_lifecycle() {
    support::check("http", 0, 20);
}
