mod common;

#[path = "common/enforcement.rs"]
mod enforcement;

const MANUAL: &str = include_str!("../docs/manual.md");

#[test]
fn both_sandbox_postures_describe_global_git_writes_and_their_cost() {
    for claim in ["Confined commands read global Git configuration from `/dev/null`", "When the sandbox is off", "every second while an opaque Process job runs", "operator removes the unwanted setting", "do not undo it or prevent an IDE"] {
        assert!(MANUAL.contains(claim), "missing global Git configuration guidance: {claim}");
    }
}

#[test]
fn explicit_configuration_writes_keep_their_refusal_and_remedy() {
    assert!(MANUAL.contains("`git config --global` and `--system` writes"));
    assert!(MANUAL.contains("The operator can run a refused command in their own terminal"));
}

#[test]
fn the_shipped_manual_reader_renders_the_global_git_configuration_guidance() {
    if let Some(why) = enforcement::scratch_short_of(64 * 1024) {
        enforcement::stood_down("the global Git configuration manual reader", Some(&why), "cargo test --test the_manual_describes_global_git_configuration_gate -- --nocapture after the operator frees scratch space");
        return;
    }
    let fixture = common::Fixture::new("global-git-manual");
    let answer = fixture.cli(&["manual", "git config"]);
    assert!(answer.ok, "{}", answer.all());
    assert!(answer.stdout.contains("git config"));
    assert_eq!(answer.stdout.contains("every second while an opaque Process job runs"), MANUAL.contains("every second while an opaque Process job runs"));
    eprintln!("measured global Git configuration manual reader: {} bytes", answer.stdout.len());
}
