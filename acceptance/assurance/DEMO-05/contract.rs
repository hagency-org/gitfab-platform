mod support;

#[test]
fn ledger_totals() {
    support::check("cli", 0, 2);
}

#[test]
fn reject_invalid_events() {
    support::check("cli", 2, 3);
}
