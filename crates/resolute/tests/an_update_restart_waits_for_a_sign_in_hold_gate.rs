mod common;

use resolute::daemon::credentials;
use resolute::update::apply::Service;
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

#[test]
fn a_sign_in_hold_holds_the_update_restart_until_it_is_cleared() {
    let fixture = common::Fixture::new("update-sign-in-hold");
    let home = fixture.home();
    credentials::set_the_password(&home, "correct horse battery staple").unwrap();
    for device in ["one", "two", "three", "four"] {
        for _ in 0..credentials::SIGN_IN_TRIES_PER_SOURCE {
            assert!(credentials::check_sign_in_password(&home, "wrong horse battery staple", &format!("the paired device {device}")).is_err());
        }
    }
    assert!(credentials::sign_in_seconds_left(&home).unwrap() > 0, "the control failed: wrong entries from every device set no hold on every page");
    let marker = fixture.root.join("restarted");
    let exe = fixture.root.join("resolute");
    std::fs::write(&exe, format!("#!/bin/sh\nprintf restarted > '{}'\n", marker.display())).unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut installed = resolute::update::service::Installed {
        layout: resolute::storage::Layout::at(&home), home: home.clone(), exe,
        stop_within: Duration::from_millis(100),
    };
    let refusal = installed.restart().expect_err("an update restarted while sign-in was held after wrong user passwords");
    assert!(refusal.starts_with("Update restart waits:") && refusal.contains("sign-in is held") && refusal.contains("lock every open page"), "the refusal does not say sign-in is held: {refusal}");
    assert!(!marker.exists(), "the restart reached the executable while sign-in was held");
    credentials::reset_sign_in_hold(&home).unwrap();
    installed.restart().expect("a cleared sign-in hold still held the update restart");
    let deadline = Instant::now() + Duration::from_secs(2);
    while !marker.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(common::reads::must_read(&marker), "restarted", "the cleared hold never allowed the update restart");
}
