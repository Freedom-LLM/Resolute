mod common;

#[test]
fn doctor_names_the_repair_and_the_model_names_the_operator_setup() {
    let fixture = common::Fixture::new("apparmor-restriction-disclosure");
    fixture.write_config("");
    let doctor = fixture.cli(&["doctor"]).all();
    let fallback = resolute::sandbox::Degradation::SeccompOnly.as_the_model_reads_it();
    let full = resolute::sandbox::Degradation::Full.as_the_model_reads_it();
    assert!(!full.contains("Sandbox degraded"));
    if !resolute::sandbox::spawn::Sandbox::available() {
        assert!(fallback.contains("Sandbox degraded"));
    }
    if resolute::sandbox::spawn::apparmor_restricts_user_namespaces() && !resolute::sandbox::spawn::Sandbox::available() {
        let said = doctor.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(said.contains("kernel.apparmor_restrict_unprivileged_userns=1"), "{said}");
        assert!(said.contains("sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0"), "{said}");
    }
    assert!(!fallback.contains("sysctl"));
    assert!(fallback.contains("resolute setup") || resolute::sandbox::spawn::Sandbox::available());
    eprintln!("model fallback: {fallback}");
    eprintln!("doctor namespace rows: {}", doctor.lines().filter(|line| line.contains("namespace") || line.contains("Namespace")).collect::<Vec<_>>().join("\n"));
}
