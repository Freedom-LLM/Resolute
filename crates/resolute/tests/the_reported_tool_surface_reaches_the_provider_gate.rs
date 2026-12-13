fn drive(mode: &str) {
    let output = std::process::Command::new("python3")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/offered_surface_fixture.py"))
        .env("RESOLUTE_GATE_SCRATCH", resolute::storage::scratch::root())
        .args([env!("CARGO_BIN_EXE_resolute"), mode])
        .stdin(std::process::Stdio::null()).output().unwrap();
    println!("{}", String::from_utf8_lossy(&output.stdout));
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn a_filtered_report_matches_the_driven_provider_surface() { drive("forbidden"); }

#[test]
fn an_unfiltered_report_matches_the_driven_provider_surface() { drive("permitted"); }
