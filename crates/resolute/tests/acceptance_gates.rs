use resolute::acceptance::{self, Area, Verdict, checklist};

#[test]
fn the_acceptance_suite_runs_and_reports_honestly() {
    let report = acceptance::run();
    println!("\n{}", report.render());

    assert_eq!(report.outcomes.len(), acceptance::TESTS.len());
    assert_eq!(
        report.count(Verdict::Fail),
        0,
        "an acceptance test failed: {:?}",
        report
            .outcomes
            .iter()
            .filter(|o| o.verdict == Verdict::Fail)
            .collect::<Vec<_>>()
    );
    assert!(
        report.count(Verdict::Pass) > 0,
        "the suite checked nothing at all"
    );
}

#[test]
fn no_area_gate_clears_without_a_live_environment() {
    let report = acceptance::run();
    for area in [Area::Runtime, Area::Session, Area::Product] {
        let blocking = report.blocking(area);
        assert!(
            !blocking.is_empty(),
            "{} reported clear from a test binary",
            area.label()
        );
    }
}

#[test]
fn the_launch_checklist_runs_and_measures_what_it_can() {
    let report = acceptance::run();
    let list = checklist::evaluate(&report);
    println!("\n{}", list.render());

    assert_eq!(list.rows.len(), checklist::COMPONENTS.len());
    let failed: Vec<&checklist::Row> = list
        .rows
        .iter()
        .filter(|r| r.present == Verdict::Fail)
        .collect();
    let names: Vec<&str> = failed.iter().map(|r| r.component).collect();
    let expected: Vec<&str> = match resolute::sandbox::spawn::Sandbox::available() {
        true => vec!["Network egress control"],
        false => vec!["Sandbox escape prevention", "Network egress control"],
    };
    assert_eq!(
        names, expected,
        "the rows that report themselves not present are not the ones this host \
         should produce. A host without unprivileged user namespaces cannot test \
         an escape, and the row says so rather than going quiet: {failed:?}"
    );
    assert!(!list.clears_launch(), "the launch gate cannot clear yet");
}

#[test]
fn the_declared_counts_the_build_claims_are_all_real() {
    assert_eq!(resolute::events::schema::EVENT_TYPES.len(), 74);
    assert_eq!(
        resolute::events::schema::EVENT_TYPE_COUNT,
        resolute::events::schema::EVENT_TYPES.len()
    );
    assert_eq!(resolute::tools::NATIVE.len(), 31);
    assert_eq!(resolute::sandbox::catastrophic::compile_patterns(), 19);
    assert_eq!(resolute::security::secrets::SURFACES.len(), 8);
    assert_eq!(resolute::security::threat::VECTORS.len(), 15);
    assert_eq!(resolute::acceptance::TESTS.len(), 46);
}

#[test]
fn the_launch_blocking_security_posture_reports_the_egress_gap_honestly() {
    assert!(resolute::security::egress::proxy_env_can_bypass());
}
