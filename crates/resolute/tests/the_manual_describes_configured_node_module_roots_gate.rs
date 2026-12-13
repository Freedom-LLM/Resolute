mod common;

#[path = "common/enforcement.rs"]
mod enforcement;

const MANUAL: &str = include_str!("../docs/manual.md");

fn configured_node_paragraphs() -> Vec<&'static str> {
    MANUAL.lines().filter(|line| line.contains("`NODE_PATH`")).collect()
}

#[test]
fn hooks_and_servers_exclude_every_agent_writable_module_root() {
    let paragraphs = configured_node_paragraphs();
    assert_eq!(paragraphs.len(), 2);
    for paragraph in paragraphs {
        for claim in [
            "agent scratch",
            "paths writable through a current grant",
            "inside or containing any of those writable roots",
            "A read-only grant does not make a directory writable",
        ] {
            assert!(paragraph.contains(claim), "missing configured module boundary: {claim}");
        }
        assert!(paragraph.contains("neither enter nor contain the project, agent scratch or paths writable through a current grant"));
    }
}

#[test]
fn configured_module_control_keeps_alias_and_runtime_guard_requirements() {
    for paragraph in configured_node_paragraphs() {
        for claim in ["aliases resolved", "--no-global-search-paths", "Node 16.10 or newer"] {
            assert!(paragraph.contains(claim), "missing retained module boundary: {claim}");
        }
    }
}

#[test]
fn the_shipped_manual_reader_opens_the_configured_module_guidance() {
    if let Some(why) = enforcement::scratch_short_of(64 * 1024) {
        enforcement::stood_down(
            "the shipped manual reader control",
            Some(&why),
            "cargo test --test the_manual_describes_configured_node_module_roots_gate -- --nocapture after the operator frees scratch space",
        );
        return;
    }
    let fixture = common::Fixture::new("configured-module-manual");
    let answer = fixture.cli(&["manual", "NODE_PATH"]);
    assert!(answer.ok, "{}", answer.all());
    let text = answer.stdout;
    assert!(text.contains("NODE_PATH"));
    assert!(text.contains("--no-global-search-paths"));
    assert_eq!(
        text.contains("paths writable through a current grant"),
        MANUAL.contains("paths writable through a current grant"),
        "the shipped reader did not render the manual compiled into this gate",
    );
    eprintln!("measured the shipped manual reader: {} bytes of configured Node guidance", text.len());
}
