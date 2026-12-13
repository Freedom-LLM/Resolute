mod common;

use common::{Fixture, processes};
use resolute::storage::{automations::{Automations, Draft}, perms::Policy};
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[test]
fn inherited_delivery_is_identified_at_both_terminal_surfaces() {
    let fixture = Fixture::new("inherited-delivery-display");
    fixture.write_config("[dashboard]\nenabled = false\n[daemon]\nshutdown_grace_secs = 0\n");
    let path = fixture.home().join("automations");
    let store = Automations::at(&path, Policy::default()).expect("store");
    let id = store.create(&Draft {
        name: "Stored task".into(), enabled: false, cron: "* * * * *".into(),
        instructions: "Report status".into(), delivery: "dashboard".into(),
        ..Default::default()
    }).expect("automation");
    let db = rusqlite::Connection::open(path.join("automations.db")).expect("stored database");
    let daemon = processes::Owned::adopt(Command::new(common::BIN)
        .args(["daemon", "start"]).env("RESOLUTE_HOME", fixture.home())
        .current_dir(fixture.project()).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .spawn().expect("daemon"));
    let deadline = Instant::now() + Duration::from_secs(15);
    while UnixStream::connect(fixture.home().join("resolute.sock")).is_err() {
        assert!(Instant::now() < deadline, "daemon did not accept connections");
        std::thread::sleep(Duration::from_millis(20));
    }
    for delivery in ["email", "webhook", "", "discord", "telegram", "slack", "dashboard"] {
        db.execute("UPDATE automations SET delivery = ?1, destination = 'stored-destination' WHERE id = ?2", rusqlite::params![delivery, id]).expect("inherited value");
        for args in [vec!["automations", "list"], vec!["automations", "show"]] {
            let number = id.to_string();
            let mut args = args;
            if args[1] == "show" { args.push(&number); }
            let output = fixture.cli(&args);
            let text = output.all();
            assert!(output.ok, "{text}");
            assert!(text.contains("stored-destination"), "saved destination was lost: {text}");
            if resolute::storage::automations::Delivery::parse(delivery).is_none() {
                assert!(text.contains("not a delivery channel Resolute can send over"), "{delivery}: {text}");
                assert!(text.contains("usable channels: discord, telegram, slack, dashboard"), "{text}");
                assert!(delivery.is_empty() || text.contains(delivery), "{text}");
            } else {
                assert!(!text.contains("not a delivery channel Resolute can send over"), "{text}");
                assert!(text.contains(delivery), "{text}");
            }
        }
    }
    drop(daemon);
}
