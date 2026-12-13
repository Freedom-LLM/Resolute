use std::time::Duration;

#[test]
fn a_peer_wait_outside_the_duration_range_is_ignored() {
    for raw in ["1e300", "18446744073709551616", "NaN", "inf", "-inf", "-1", "", " "] {
        assert_eq!(resolute::agents::connector::seconds_to_wait(Some(raw)), None, "{raw}");
    }
    assert_eq!(resolute::agents::connector::seconds_to_wait(None), None);
}

#[test]
fn a_supported_peer_wait_keeps_its_seconds_and_fraction() {
    for (raw, wanted) in [
        ("0", Duration::ZERO),
        ("-0", Duration::ZERO),
        (" 1.25 ", Duration::from_millis(1250)),
        ("0.000000001", Duration::from_nanos(1)),
        ("3600", Duration::from_secs(3600)),
    ] {
        assert_eq!(resolute::agents::connector::seconds_to_wait(Some(raw)), Some(wanted), "{raw}");
    }
}
