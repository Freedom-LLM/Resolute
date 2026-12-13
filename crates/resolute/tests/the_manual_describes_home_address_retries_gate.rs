mod common;

#[path = "common/enforcement.rs"]
mod enforcement;

const MANUAL: &str = include_str!("../docs/manual.md");

#[test]
fn an_explicit_home_port_keeps_loopback_and_retries_the_home_address() {
    for claim in ["busy only on the home address", "keeps serving loopback on the same port", "retries that address every two seconds", "without a restart when the retry succeeds", "warning clears when the home-address listener is serving"] {
        assert!(MANUAL.contains(claim), "missing home-address fallback guidance: {claim}");
    }
}

#[test]
fn a_port_that_cannot_bind_and_a_changed_setting_keep_their_remedies() {
    assert!(MANUAL.contains("binds only that port"));
    assert!(MANUAL.contains("Set `dashboard.port = 0`"));
}

#[test]
fn the_shipped_manual_reader_renders_the_dashboard_guidance() {
    if let Some(why) = enforcement::scratch_short_of(64 * 1024) {
        enforcement::stood_down("the dashboard manual reader", Some(&why), "cargo test --test the_manual_describes_home_address_retries_gate -- --nocapture after the operator frees scratch space");
        return;
    }
    let fixture = common::Fixture::new("dashboard-manual-retry");
    let answer = fixture.cli(&["manual", "dashboard.port"]);
    assert!(answer.ok, "{}", answer.all());
    assert!(answer.stdout.contains("dashboard.port"));
    assert_eq!(answer.stdout.contains("retries that address every two seconds"), MANUAL.contains("retries that address every two seconds"));
    eprintln!("measured dashboard manual reader: {} bytes", answer.stdout.len());
}
