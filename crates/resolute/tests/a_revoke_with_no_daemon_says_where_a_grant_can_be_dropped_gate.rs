mod common;

use common::Fixture;

#[test]
fn a_revoke_with_no_daemon_running_says_where_the_session_takes_it() {
    let fixture = Fixture::new("revoke-no-daemon");
    let refused = fixture.cli(&["grants", "revoke", "3", "--session", "s_0123456789abcdef0123456789abcdef"]);
    let said = refused.all();
    assert!(!refused.ok, "a revoke with no daemon running reported success: {said}");
    assert!(
        said.contains("No daemon is running") && said.contains("do not carry over a resume") && said.contains("Nothing was revoked"),
        "a revoke with no daemon running does not say why nothing holds the grant: {said}"
    );
}

#[test]
fn a_revoke_on_a_machine_with_no_session_says_there_is_none_and_blames_no_detach() {
    let fixture = Fixture::new("revoke-no-session");
    let refused = fixture.cli(&["grants", "revoke", "3"]);
    let said = refused.all();
    assert!(!refused.ok, "a revoke with no session anywhere reported success: {said}");
    assert!(
        said.contains("no session on this machine"),
        "a revoke with no session anywhere does not say so: {said}"
    );
    assert!(
        !said.contains("detach"),
        "a revoke says session grants are lost on detach, and a detached session keeps running in the daemon with its grants: {said}"
    );
}
