mod common;

use common::Fixture;

#[test]
fn gate_doctor_reports_the_truth_about_network_egress_on_this_host() {
    let fixture = Fixture::new("egressclaimdoctor");
    fixture.write_config("");
    let run = fixture.cli(&["doctor"]);

    let row = common::doctor_row(&run.all(), "Network egress");

    if resolute::sandbox::netns::network_isolation_available() && resolute::sandbox::spawn::Sandbox::available() {
        assert!(
            row.contains("no direct route"),
            "this host enforces egress and the row does not say so - the claim \
             an operator most needs is the one about the layer that cannot be \
             argued with: {row}"
        );
        assert!(
            row.contains("egress_allowlist"),
            "the row says a tool is confined and not what decides where it may \
             go, which is the half an operator edits: {row}"
        );
        assert!(
            row.contains("GREEN"),
            "the control is enforced and the row is not green: {row}"
        );
    } else {
        assert!(
            row.contains("NOT enforced"),
            "this host cannot remove a tool's direct route and the row does not \
             admit it - a green light over a control that does not exist: {row}"
        );
        assert!(
            row.contains("on this host") && row.contains("network namespace"),
            "the row does not say WHY it is unenforced here, so a host that \
             cannot enforce reads the same as one that does not: {row}"
        );
        assert!(
            row.contains("permission prompt"),
            "the row says what is not enforced and not what is: {row}"
        );
        assert!(
            row.contains("YELLOW"),
            "the row's color is not the one the degradation ladder gives a degraded \
             control - and a host that cannot is not a fault: {row}"
        );
    }
}

#[test]
fn control_the_filesystem_half_of_the_same_gap_is_still_reported() {
    let fixture = Fixture::new("egressclaimcontrol");
    fixture.write_config("");
    let run = fixture.cli(&["doctor"]);
    let out = run.all();

    assert!(
        out.lines().any(|line| line.contains("Namespace support")),
        "doctor lost its namespace row, so the gate above proves nothing:\n{out}"
    );
    assert!(
        out.lines().any(|line| line.contains("Seccomp support")),
        "doctor lost its seccomp row:\n{out}"
    );
}

#[test]
fn gate_the_launch_battery_reports_the_egress_row_and_says_why() {
    use resolute::sandbox::run::Confinement;
    use resolute::security::egress;

    let enforced_here = resolute::sandbox::netns::network_isolation_available() && resolute::sandbox::spawn::Sandbox::available();

    assert!(
        egress::egress_is_enforced_for(&Confinement::standard().without_network()),
        "the predicate cannot say `enforced` about anything"
    );
    assert_eq!(
        egress::egress_is_enforced_for(&Confinement::standard()),
        enforced_here,
        "what a tool is actually given does not match what this host can do"
    );
    assert_eq!(
        egress::proxy_env_can_bypass(),
        !enforced_here,
        "the launch posture's proxy-bypass answer disagrees with the \
         confinement a tool is actually given"
    );

    let report = resolute::acceptance::Report::default();
    let checklist = resolute::acceptance::checklist::evaluate(&report);
    let row = checklist
        .rows
        .iter()
        .find(|row| row.component == "Network egress control")
        .expect("the battery has no network egress row");

    if enforced_here {
        assert!(
            row.present.clears(),
            "a tool has no direct route on this host and the battery still \
             fails the row: {row:?}"
        );
    } else {
        assert!(
            !row.present.clears(),
            "the battery reports the egress control present while a tool \
             subprocess has no network confinement at all: {row:?}"
        );
        assert!(
            row.evidence.contains("no network confinement"),
            "the battery fails the row without saying which half is missing, \
             which sends an operator to the allowlist for a gap that is not in \
             it: {}",
            row.evidence
        );
    }
}

#[test]
fn gate_an_allowlist_entry_that_cannot_be_read_is_named_to_the_operator() {
    let fixture = Fixture::new("egressunreadableentry");
    fixture.write_config(
        "[network]\negress_allowlist = [\"api.example.com:443\", \"typo-no-port\"]\n",
    );
    let run = fixture.cli(&["config", "show"]);
    let out = run.all();

    let notice = out
        .lines()
        .find(|line| line.starts_with("warning:") && line.contains("typo-no-port"))
        .unwrap_or_else(|| {
            panic!(
                "an entry of the operator's own allowlist permits nothing and \
                 nothing on any screen says so:\n{out}"
            )
        });
    assert!(
        notice.contains("has no port"),
        "the notice names the entry and not what is wrong with it, so an \
         operator cannot act on it: {notice}"
    );
    assert!(
        notice.contains("permits nothing"),
        "the notice reads as cosmetic; an operator needs to be told the entry \
         grants nothing: {notice}"
    );
    assert!(
        notice.contains("the rest of"),
        "the notice does not say what happened to the entries around it, which \
         is the difference between a dropped row and a dropped list: {notice}"
    );

    let value = out
        .lines()
        .find(|line| line.starts_with("network.egress_allowlist ="))
        .unwrap_or_else(|| panic!("the allowlist is not reported at all:\n{out}"));
    assert!(
        value.contains("api.example.com:443"),
        "the readable entry went down with the unreadable one: {value}"
    );
    assert!(
        !value.contains("typo-no-port"),
        "the unreadable entry is still carried as though it governed \
         something: {value}"
    );
}

#[test]
fn control_a_wholly_readable_allowlist_draws_no_notice() {
    let fixture = Fixture::new("egressreadableentries");
    fixture.write_config("[network]\negress_allowlist = [\"api.example.com:443\"]\n");
    let run = fixture.cli(&["config", "show"]);
    let out = run.all();

    assert!(
        !out
            .lines()
            .any(|line| line.starts_with("warning:") && line.contains("egress_allowlist")),
        "a list every entry of which reads is being complained about, so the \
         gate above would pass over any list at all:\n{out}"
    );
    assert!(
        out.lines()
            .any(|line| line.contains("network.egress_allowlist = [\"api.example.com:443\"]")),
        "the control's own allowlist never reached the config, so it proves \
         nothing:\n{out}"
    );
}
