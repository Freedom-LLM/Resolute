mod common;

use common::Fixture;
use resolute::agents::index;
use resolute::agents::lifecycle::State;
use resolute::storage::Layout;
use resolute::storage::perms::Policy;

#[test]
fn an_agent_whose_waking_process_is_gone_is_let_go_when_the_next_daemon_starts_and_the_log_says_so() {
    let fixture = Fixture::new("agent-left-running");
    let layout = Layout::at(fixture.home());
    index::activate(&layout, "minuteman", Policy::default()).unwrap();
    assert_eq!(index::wake_begins(&layout, "minuteman", Policy::default()).unwrap(), State::Running);
    let rows: Vec<String> = common::reads::must_read(&index::path(&layout))
        .lines()
        .map(|line| {
            let mut row: serde_json::Value = serde_json::from_str(line).expect("an index row");
            if row["agent"] == "minuteman" {
                assert_eq!(
                    row["held_by"]["pid"],
                    serde_json::json!(std::process::id()),
                    "the control failed: the wake does not name the process running it"
                );
                row["held_by"]["started"] = serde_json::json!(0);
            }
            row.to_string()
        })
        .collect();
    std::fs::write(index::path(&layout), rows.join("\n") + "\n").unwrap();
    assert_eq!(
        index::state_of(&layout, "minuteman").unwrap(),
        State::Running,
        "the control failed: the agent is not running before the daemon starts"
    );

    let _daemon = fixture.start_daemon();

    assert_eq!(
        index::state_of(&layout, "minuteman").unwrap(),
        State::Dormant,
        "an agent a stopped daemon left running is still running, so it never wakes again"
    );
    let log = common::reads::must_read(&fixture.home().join("daemon.log"));
    assert!(
        log.contains("`minuteman` was running a wake that no process runs any more"),
        "the daemon let the agent go and said nothing: {log}"
    );
}

#[test]
fn control_an_agent_whose_waking_process_still_runs_is_left_running_when_a_daemon_starts() {
    let fixture = Fixture::new("agent-still-running");
    let layout = Layout::at(fixture.home());
    index::activate(&layout, "minuteman", Policy::default()).unwrap();
    assert_eq!(index::wake_begins(&layout, "minuteman", Policy::default()).unwrap(), State::Running);

    let _daemon = fixture.start_daemon();

    assert_eq!(
        index::state_of(&layout, "minuteman").unwrap(),
        State::Running,
        "a daemon starting let go of a wake this process is still running"
    );
}
