#[path = "common/enforcement.rs"]
mod enforcement;

use resolute::sandbox::{netns, run};

#[test]
fn the_reported_holder_is_the_namespace_the_tool_enters() {
    netns::release_session_namespaces();
    let held = netns::session_namespaces().expect("holder creation failed rather than being unavailable");
    let Some((_, net)) = held else {
        enforcement::stood_down(
            "the namespace a tool subprocess is given",
            resolute::sandbox::spawn::unavailable_reason(),
            "crates/resolute/ops/verify-sandbox-in-container.sh",
        );
        assert_eq!(
            netns::session_namespace_outcome(),
            netns::NamespaceOutcome::Unavailable,
            "a host that gave no holder must say it has none to give rather than \
             reporting a failure it did not have"
        );
        return;
    };
    assert_eq!(netns::session_namespace_outcome(), netns::NamespaceOutcome::Ready);
    let observation = netns::last_namespace_outcome();
    assert_eq!(observation.process_id, std::process::id());
    assert_eq!(observation.outcome, netns::NamespaceOutcome::Ready);
    let ours = std::fs::read_link("/proc/self/ns/net").unwrap();
    let namespace = std::fs::read_link(format!("/proc/self/fd/{net}")).unwrap();
    assert_ne!(ours, namespace, "the holder is still in the process network namespace");
    let project = resolute::storage::scratch::root().join(format!("holder-project-{}", std::process::id()));
    std::fs::create_dir_all(&project).unwrap();
    let output = run::confined("/bin/sh", &["-c", "readlink /proc/self/ns/net"], &project, run::Confinement::standard(), &Default::default()).unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    eprintln!("process={} ours={} holder={} tool={}", observation.process_id, ours.display(), namespace.display(), stdout.trim());
    assert_eq!(output.exit_code, Some(0));
    assert_eq!(stdout.trim(), namespace.to_str().unwrap(), "the tool did not enter the reported holder");
    netns::release_session_namespaces();
}
