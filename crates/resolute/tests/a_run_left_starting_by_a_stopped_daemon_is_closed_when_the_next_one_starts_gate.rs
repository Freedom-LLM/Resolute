mod common;

use common::Fixture;
use resolute::storage::Layout;
use resolute::storage::automations::{Automations, Draft};
use resolute::storage::perms::Policy;

#[test]
fn a_run_a_stopped_daemon_left_starting_reads_as_failed_with_the_reason_once_a_daemon_runs() {
    let fixture = Fixture::new("left-starting");
    let layout = Layout::at(fixture.home());
    let store = Automations::at(layout.automations(), Policy::default()).unwrap();
    let id = store
        .create(&Draft {
            name: "nightly".to_string(),
            cron: "0 6 * * *".to_string(),
            instructions: "Summarize yesterday.".to_string(),
            delivery: "dashboard".to_string(),
            enabled: true,
            ..Draft::default()
        })
        .unwrap();
    let left = store.open_run(id, 1_700_000_000, false).unwrap();
    assert_eq!(
        store.runs_still_open().unwrap().iter().map(|run| run.id).collect::<Vec<_>>(),
        vec![left],
        "the control failed: the seeded run is not open before any daemon runs"
    );
    drop(store);

    let _daemon = fixture.start_daemon();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let after = loop {
        let said = fixture.cli(&["automations", "runs", &id.to_string()]).all();
        if said.contains("failed") || std::time::Instant::now() > deadline {
            break said;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    };
    assert!(
        after.contains("failed") && after.contains("was starting when the daemon stopped"),
        "run {left} a stopped daemon left starting still reads as running, or says nothing of why:\n{after}"
    );
}
