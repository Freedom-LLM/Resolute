mod common;

use common::Fixture;
use resolute::daemon::{devices, levels::Level};

#[test]
fn approving_a_code_on_linux_needs_no_device_level_or_pin() {
    let fixture = Fixture::new("approve-code-linux");
    resolute::daemon::credentials::set_the_password(&fixture.home(), "correct horse battery").unwrap();
    let (_, code) = devices::ask_to_pair(&fixture.home(), "Tablet", "192.0.2.1").unwrap();
    let approved = fixture.cli(&["devices", "approve", &code]);
    assert!(approved.ok, "{}", approved.all());
    let listed = devices::read_the_book(&fixture.home()).unwrap();
    assert_eq!(devices::level_of(&fixture.home(), &listed.paired[0].id), Some(Level::Admin));
    assert!(approved.all().contains("Enter the user password"));
}

#[test]
fn an_explicit_device_level_is_refused_without_spending_the_pairing_code() {
    let fixture = Fixture::new("retired-device-level");
    resolute::daemon::credentials::set_the_password(&fixture.home(), "correct horse battery").unwrap();
    let (_, code) = devices::ask_to_pair(&fixture.home(), "Tablet", "192.0.2.1").unwrap();
    let retired = fixture.cli(&["devices", "approve", &code, "--level", "read"]);
    assert!(!retired.ok && retired.all().contains("PINs and levels are not supported"), "{}", retired.all());
    assert!(devices::read_the_book(&fixture.home()).unwrap().paired.is_empty());
    assert!(fixture.cli(&["devices", "approve", &code]).ok);
}

#[test]
fn approving_a_code_on_linux_before_any_user_password_exists_is_refused_and_keeps_the_code() {
    let fixture = Fixture::new("approve-before-password");
    let (_, code) = devices::ask_to_pair(&fixture.home(), "Tablet", "192.0.2.1").unwrap();
    let refused = fixture.cli(&["devices", "approve", &code]);
    let paired_without = devices::read_the_book(&fixture.home()).unwrap().paired.len();
    assert!(!refused.ok && refused.all().contains("No user password is set yet") && refused.all().contains("resolute setup credentials"), "a code was approved at full access before any user password existed, or the refusal does not say how to go on: {}", refused.all());
    assert_eq!(paired_without, 0, "a refused approval still paired the device");
    resolute::daemon::credentials::set_the_password(&fixture.home(), "correct horse battery").unwrap();
    let approved = fixture.cli(&["devices", "approve", &code]);
    assert!(approved.ok, "the control failed: the same waiting code could not be approved once the password existed: {}", approved.all());
}

#[test]
fn the_linux_level_and_pin_clear_commands_name_the_replacement() {
    let fixture = Fixture::new("retired-device-commands");
    for args in [vec!["devices", "level", "missing", "admin"], vec!["devices", "clear", "missing"]] {
        let refused = fixture.cli(&args);
        assert!(!refused.ok, "{}", refused.all());
        assert!(refused.all().contains("resolute devices revoke <id>"), "{}", refused.all());
    }
}
