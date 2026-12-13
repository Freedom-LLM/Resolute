#[test]
fn an_authenticated_callback_is_refused_before_it_can_deadlock() {
    use resolute::mcp::broker::{hold_relay_leg,refuse_waiting_relay};
    let active=hold_relay_leg("relay-session","target",1,3);
    let started=std::time::Instant::now();
    let refused=refuse_waiting_relay("relay-session","target");
    assert!(refused.is_err(),"callback would be queued behind its waiting caller");
    assert!(refused.unwrap_err().contains("Possible loop"));
    assert!(started.elapsed()<std::time::Duration::from_millis(100));
    assert!(refuse_waiting_relay("another-session","target").is_ok());
    assert!(refuse_waiting_relay("relay-session","other").is_ok());
    drop(active);
    assert!(refuse_waiting_relay("relay-session","target").is_ok());
}
