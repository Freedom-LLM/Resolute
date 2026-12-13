#[test]
fn a_fresh_session_has_no_pending_memory_or_event_permissions() {
    let grants=resolute::session::turn::Grants::default();
    assert!(grants.memory_left.is_empty());
    assert!(grants.events_left.is_empty());
    assert!(!grants.egress_in_force().permits("example.com", 443));
}
