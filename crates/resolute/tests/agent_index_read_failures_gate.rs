mod common;

use common::Fixture;
use resolute::daemon::protocol::{ClientMessage, ServerMessage};

fn install(fixture: &Fixture) {
    let package = fixture.root.join("scout-package");
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(package.join("resolute.toml"), "[agent]\nname='scout'\nversion='1.0.0'\nsummary='Reads sources.'\nlicense='AGPL-3.0'\n[identity]\nrole='researcher'\npersona='Scout reads.'\n[runtime]\nmodel='test/model'\n[memory]\nscope='agent'\n[schedule]\ntype='event-driven'\n[platforms]\ntelegram='@scout_bot'\n").unwrap();
    let installed = fixture.cli(&["agent", "install", package.to_str().unwrap()]);
    assert!(installed.ok, "{}", installed.all());
}

#[test]
fn a_damaged_agent_row_is_said_by_the_doctor() {
    let started = std::time::Instant::now();
    let fixture = Fixture::new("doctor-unread-agent-row");
    install(&fixture);
    fixture.write_config("[platforms.telegram]\ntoken='123:ABCDEFGHIJKLMNOP'\n");
    let layout = resolute::storage::Layout::at(fixture.home());
    resolute::agents::index::record_platform_health(&layout, "scout", "telegram", "down: control", resolute::storage::perms::Policy::default()).unwrap();
    assert!(common::doctor_row(&fixture.cli(&["doctor"]).all(), "Bot connections").contains("down: control"));
    std::fs::write(resolute::agents::index::path(&layout), "not an agent row\n").unwrap();
    let said = common::doctor_row(&fixture.cli(&["doctor"]).all(), "Bot connections");
    assert!(said.contains("index.jsonl") && said.contains("line 1"), "{said}");
    eprintln!("Unread agent doctor measured in {:?}", started.elapsed());
}

#[test]
fn a_damaged_agent_row_is_said_on_the_page() {
    let started = std::time::Instant::now();
    let fixture = Fixture::new("page-unread-agent-row");
    install(&fixture);
    let _daemon = fixture.start_daemon();
    let client = resolute::cli::client::Client::connect(&fixture.home().join("resolute.sock")).unwrap();
    let request = || client.request(&ClientMessage::Agents, |frame| match frame { ServerMessage::Reply { data } => Some(Ok(data.clone())), _ => None }).unwrap();
    let clean = request();
    assert_eq!(clean["whole"], true);
    let layout = resolute::storage::Layout::at(fixture.home());
    std::fs::write(resolute::agents::index::path(&layout), "not an agent row\n").unwrap();
    let unread = request();
    assert_eq!(unread["whole"], false, "{unread}");
    assert!(unread["unreadable"].to_string().contains("index.jsonl") && unread["unreadable"].to_string().contains("line 1"), "{unread}");
    resolute::cli::team_cmd::land_held_updates(&layout);
    assert!(std::fs::read_to_string(layout.daemon_log()).unwrap().contains("index.jsonl"));
    eprintln!("Unread agent page measured in {:?}", started.elapsed());
}

#[test]
fn a_damaged_binding_row_is_refused_instead_of_becoming_a_new_conversation() {
    let started = std::time::Instant::now();
    let fixture = Fixture::new("unread-agent-binding");
    let layout = resolute::storage::Layout::at(fixture.home());
    assert!(format!("{:?}", resolute::agents::index::binding_for(&layout, "scout", "telegram", "chat")).contains("None"));
    std::fs::create_dir_all(layout.agents()).unwrap();
    std::fs::write(resolute::agents::index::path(&layout), "not an agent row\n").unwrap();
    let said = format!("{:?}", resolute::agents::index::binding_for(&layout, "scout", "telegram", "chat"));
    assert!(said.starts_with("Err(") && said.contains("index.jsonl") && said.contains("line 1"), "{said}");
    eprintln!("Unread binding measured in {:?}", started.elapsed());
}
