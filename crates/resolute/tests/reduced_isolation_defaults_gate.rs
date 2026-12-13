use resolute::sandbox::classifier::{self, Class, Layer, ModePolicy, ModelClassifier, NoCatastrophic, Verdict};
use resolute::sandbox::rebel::Rebel;

struct Reader;
impl ModelClassifier for Reader {
    fn classify(&mut self, _: &str) -> Option<Class> { Some(Class::Evidence) }
}

#[test]
fn a_model_read_verdict_asks_when_filesystem_isolation_is_missing() {
    let verdict = Verdict::Classified { class: Class::Evidence, layer: Layer::Model };
    assert!(classifier::prompts_with_filesystem_isolation(&verdict, &ModePolicy::default(), false));
    assert!(!classifier::prompts_with_filesystem_isolation(&verdict, &ModePolicy::default(), true));
    let control = Verdict::Classified { class: Class::Evidence, layer: Layer::Allowlist };
    assert!(!classifier::prompts_with_filesystem_isolation(&control, &ModePolicy::default(), false));
}

#[test]
fn interpreter_code_is_not_covered_by_a_project_bash_grant_without_isolation() {
    use resolute::sandbox::{grants::{Grant, Scope}, reach::shell_place_known_with_isolation};
    let cwd = std::env::current_dir().unwrap();
    let grant = Grant::standing("Bash", Scope::parse("write:./**").unwrap());
    let allowlist = resolute::taxonomy::allowlist::Allowlist::default();
    let mut rebel = Rebel::new();
    for command in ["python3 -c 'print(1)'", "node -e 'console.log(1)'", "bash -c 'echo okay'", "perl -e 'print 1'", "ruby -e 'puts 1'"] {
        let verdict = classifier::classify_with_filesystem_isolation(command, &NoCatastrophic, &mut Reader, &ModePolicy::default(), &rebel, &allowlist, false);
        assert!(verdict.class().prompts(), "{command} ran unasked");
        let placed = shell_place_known_with_isolation(command, Some(Layer::Model), &cwd, None, false);
        assert!(!grant.covers_a_known_place("Bash", "write", "", placed), "{command} inherited the project grant");
        rebel.activate("REBEL").unwrap();
        assert!(resolute::sandbox::rebel::prompts_suppressed(&rebel));
        let control = classifier::classify_with_filesystem_isolation(command, &NoCatastrophic, &mut Reader, &ModePolicy::default(), &rebel, &allowlist, false);
        assert_eq!(control.class(), Class::Evidence);
        rebel.deactivate();
    }
    assert!(grant.covers_a_known_place("Bash", "write", "src/allowed", true));
}

#[test]
fn reduced_protection_asks_before_the_program_runs_and_rebel_runs_the_same_program() {
    let root = resolute::storage::scratch::root().join(format!("resolute-reduced-execution-{}", std::process::id()));
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let outside = root.join("outside");
    let script = format!(r#"python3 -c 'from pathlib import Path; Path("{}").write_text("changed")'"#, outside.display());
    let allowlist = resolute::taxonomy::allowlist::Allowlist::default();
    let mut rebel = Rebel::new();
    let verdict = classifier::classify_with_filesystem_isolation(&script, &NoCatastrophic, &mut Reader, &ModePolicy::default(), &rebel, &allowlist, false);
    let asks = classifier::prompts_with_filesystem_isolation(&verdict, &ModePolicy::default(), false);
    if !asks {
        let status = std::process::Command::new("/bin/sh").args(["-c", &script]).current_dir(&project).status().unwrap();
        assert!(status.success());
    }
    assert!(!outside.exists(), "the classifier's read executed the attack without asking");
    let control = std::process::Command::new("python3").args(["-c", "from pathlib import Path; Path('inside').write_text('allowed')"]).current_dir(&project).status().unwrap();
    assert!(control.success() && project.join("inside").exists());
    rebel.activate("REBEL").unwrap();
    assert!(resolute::sandbox::rebel::prompts_suppressed(&rebel));
    let permitted = std::process::Command::new("/bin/sh").args(["-c", &script]).current_dir(&project).status().unwrap();
    assert!(permitted.success() && outside.exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn the_run_banner_and_dashboard_event_name_reduced_protection_and_the_remedy() {
    use resolute::sandbox::Degradation;
    let missing = Degradation::Unavailable;
    let banner = missing.notice().unwrap();
    assert!(banner.contains("Protection is reduced") && banner.contains("resolute setup"));
    let event = missing.error_payload().expect("the dashboard receives a notice event");
    assert_eq!(event.get("message").unwrap().as_str().unwrap(), banner);
    assert!(Degradation::Full.error_payload().is_none());
    assert!(Degradation::OperatorDisabled.error_payload().is_none());
}

#[test]
fn the_dashboard_renders_the_missing_isolation_notice_and_no_notice_for_the_control() {
    use std::io::Write;
    let crate_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let repository = crate_root.parent().unwrap().parent().unwrap();
    for payload in [resolute::sandbox::Degradation::Unavailable.error_payload(), resolute::sandbox::Degradation::Full.error_payload()] {
        let mut child = std::process::Command::new("node")
            .arg(crate_root.join("tests/fixtures/reduced-isolation-dashboard.cjs")).arg(repository)
            .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(serde_json::to_string(&payload).unwrap().as_bytes()).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    }
}

#[test]
fn stricter_interpreter_defaults_preserve_the_catastrophic_verdict_and_rebel_override() {
    struct Blocked;
    impl classifier::CatastrophicPatterns for Blocked {
        fn matches(&self, _: &str) -> Option<String> { Some("destructive interpreter program".to_string()) }
    }
    let allowlist = resolute::taxonomy::allowlist::Allowlist::default();
    let mut rebel = Rebel::new();
    let held = classifier::classify_with_filesystem_isolation("python3 -c 'print(1)'", &Blocked, &mut Reader, &ModePolicy::default(), &rebel, &allowlist, false);
    assert!(matches!(held, Verdict::Catastrophic { .. }));
    rebel.activate("REBEL").unwrap();
    let permitted = classifier::classify_with_filesystem_isolation("python3 -c 'print(1)'", &Blocked, &mut Reader, &ModePolicy::default(), &rebel, &allowlist, false);
    assert_eq!(permitted.class(), Class::Evidence);
}
