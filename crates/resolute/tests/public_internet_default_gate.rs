mod common;

use resolute::security::egress::{decide, from_config, Allowlist, Decision, Egress};
use resolute::security::bridge::{verdict, Verdict};

#[test]
fn defaults_show_the_optional_restriction_and_fresh_policy_opens_public_internet() {
    let fixture = common::Fixture::new("public-internet-default");
    fixture.write_config("");
    let defaults = fixture.cli(&["config", "defaults"]).all();
    assert!(defaults.contains("network.egress_allowlist = (absent: the public internet is open; [] closes every destination)"), "{defaults}");
    let paths = resolute::config::load::Paths { system_dir: fixture.root.join("no-system"), user_dir: fixture.home(), project_dir: fixture.root.join("no-project") };
    let fresh = from_config(&resolute::config::load(&paths).unwrap());
    assert_eq!(decide(Egress::Allowlist, &fresh, "public.example", 443), Decision::Allow);
    assert!(matches!(verdict(&fresh, "CONNECT public.example:443 HTTP/1.1"), Verdict::Forward(_)));
    fixture.write_config("[network]\negress_allowlist = []\n");
    let closed = from_config(&resolute::config::load(&paths).unwrap());
    assert!(matches!(verdict(&closed, "CONNECT public.example:443 HTTP/1.1"), Verdict::Refuse(_)));
    assert!(matches!(verdict(&Allowlist::from_unreadable_configuration(), "CONNECT public.example:443 HTTP/1.1"), Verdict::Refuse(_)));
    eprintln!("fresh host decision: public allowed; explicit empty and unreadable configuration refused; resolved-address checks have separate gates");
}
