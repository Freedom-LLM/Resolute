mod common;

use std::path::PathBuf;
use std::process::Command;

const SESSION: &str = "s_0123456789abcdef0123456789abcdef";

struct Home {
    root: PathBuf,
}

impl Home {
    fn new(tag: &str) -> Home {
        let root = resolute::storage::scratch::root().join(format!("agent-leaves-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home").join("agents").join("scout")).unwrap();
        std::fs::create_dir_all(root.join("proj")).unwrap();
        std::fs::write(
            root.join("home").join("agents").join("scout").join("resolute.toml"),
            "[agent]\nname = \"scout\"\nversion = \"1.0.0\"\nsummary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
             [identity]\nrole = \"researcher\"\npersona = \"Scout validates sources.\"\n\n\
             [runtime]\nmodel = \"z-ai/glm-5.2\"\n\n[memory]\nscope = \"agent\"\n\n[schedule]\ntype = \"event-driven\"\n",
        )
        .unwrap();
        Home { root }
    }

    fn project(&self) -> PathBuf {
        self.root.join("proj")
    }

    fn run(&self, args: &[&str]) -> (bool, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_resolute"))
            .args(args)
            .current_dir(self.project())
            .env("RESOLUTE_HOME", self.root.join("home"))
            .output()
            .expect("the binary runs");
        (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    }

    fn a_session_of_scout_still_running(&self) {
        let dir = self.root.join("home").join("sessions").join(SESSION);
        std::fs::create_dir_all(&dir).unwrap();
        let project = self.project().display().to_string();
        let events = [
            serde_json::json!({"payload": {"agent": "scout", "model_id": "test/model", "project_path": project, "pid": 1}, "seq": 0, "session": SESSION, "ts": resolute::events::clock::iso8601(1_000_000_000), "type": "session_start"}),
            serde_json::json!({"payload": {"from_state": "created", "reason": "operator_initiated", "to_state": "running"}, "seq": 1, "session": SESSION, "ts": resolute::events::clock::iso8601(1_000_000_001), "type": "session_state_change"}),
        ];
        std::fs::write(dir.join("events.jsonl"), events.iter().map(|event| format!("{event}\n")).collect::<String>()).unwrap();
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        common::stop_fixture_daemon(&self.root.join("home"));
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn names_the_running_session(said: &str) -> bool {
    said.contains(SESSION) && said.contains("still running") && said.contains("resolute kill")
}

#[test]
fn a_pause_says_the_sessions_it_leaves_running_and_promises_no_detach() {
    let home = Home::new("pause");
    assert!(home.run(&["agent", "activate", "scout"]).0);
    home.a_session_of_scout_still_running();
    let (ok, said) = home.run(&["agent", "pause", "scout"]);
    assert!(ok, "{said}");
    assert!(!said.contains("sessions detach"), "the pause promised its sessions detach, and nothing detaches them: {said}");
    assert!(names_the_running_session(&said), "the pause did not say the session it leaves running: {said}");
}

#[test]
fn an_uninstall_refuses_while_a_paused_agents_session_still_runs() {
    let home = Home::new("uninstall");
    assert!(home.run(&["agent", "activate", "scout"]).0);
    assert!(home.run(&["agent", "pause", "scout"]).0);
    home.a_session_of_scout_still_running();
    let (ok, said) = home.run(&["agent", "uninstall", "scout"]);
    assert!(!ok && names_the_running_session(&said), "a paused agent was uninstalled from under its running session: {said}");
    assert!(home.root.join("home").join("agents").join("scout").exists(), "the package went though the refusal was printed");
}

#[test]
fn control_an_uninstall_with_no_session_running_still_removes_the_agent() {
    let home = Home::new("uninstallfree");
    assert!(home.run(&["agent", "activate", "scout"]).0);
    assert!(home.run(&["agent", "pause", "scout"]).0);
    let (ok, said) = home.run(&["agent", "uninstall", "scout"]);
    assert!(ok, "the control failed: an agent with nothing running was not uninstalled: {said}");
}

#[test]
fn a_project_revoke_says_the_sessions_already_running_there() {
    let home = Home::new("revoke");
    assert!(home.run(&["agent", "activate", "scout"]).0);
    let project = home.project().display().to_string();
    assert!(home.run(&["agent", "access", "grant", "scout", "--projects", &project]).0);
    home.a_session_of_scout_still_running();
    let (ok, said) = home.run(&["agent", "access", "revoke", "scout", "--projects", &project]);
    assert!(ok, "{said}");
    assert!(names_the_running_session(&said) && said.contains(&project), "the revoke did not say the session still running in that project: {said}");
}

#[test]
fn a_task_cancel_says_the_assignees_sessions_it_does_not_reach() {
    let home = Home::new("cancel");
    assert!(home.run(&["agent", "activate", "scout"]).0);
    assert!(home.run(&["agent", "pause", "scout"]).0);
    assert!(home.run(&["task", "assign", "scout", "Research pricing"]).0);
    let (_, listed) = home.run(&["task", "list"]);
    let task = listed.split_whitespace().find(|word| word.starts_with("t_")).map(|word| word.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_')).unwrap_or_default().to_string();
    assert!(!task.is_empty(), "no task was listed: {listed}");
    home.a_session_of_scout_still_running();
    let (ok, said) = home.run(&["task", "cancel", &task]);
    assert!(ok, "{said}");
    assert!(names_the_running_session(&said), "the cancel did not say the assignee's session it does not reach: {said}");
}

#[test]
fn an_update_is_held_until_the_last_session_finishes() {
    let home = Home::new("updateheld");
    assert!(home.run(&["agent", "activate", "scout"]).0);
    home.a_session_of_scout_still_running();
    let (ok, said) = home.run(&["agent", "update", "scout"]);
    assert!(ok && said.contains("held"), "{said}");
    let (_, status) = home.run(&["agent", "status", "scout"]);
    assert!(status.contains("updating") && status.contains("held"), "{status}");
    let layout = resolute::storage::Layout::at(home.root.join("home"));
    resolute::agents::index::let_go_of_agents_a_stopped_daemon_left(&layout, resolute::storage::perms::Policy::default());
    assert_eq!(resolute::agents::index::state_of(&layout, "scout").unwrap(), resolute::agents::lifecycle::State::Updating);
    assert!(resolute::agents::index::wake_begins(&layout, "scout", resolute::storage::perms::Policy::default()).is_err());
    let other = "s_fedcba9876543210fedcba9876543210";
    std::fs::create_dir_all(layout.session(other)).unwrap();
    let first = std::fs::read_to_string(layout.session_events(SESSION)).unwrap();
    std::fs::write(layout.session_events(other), first.replace(SESSION, other)).unwrap();
    let path = layout.session_events(SESSION);
    use std::io::Write;
    let mut events = std::fs::OpenOptions::new().append(true).open(path).unwrap();
    writeln!(events, "{}", serde_json::json!({"payload":{"final_state":"completed"},"seq":2,"session":SESSION,"ts":resolute::events::clock::iso8601(1_000_000_002),"type":"session_end"})).unwrap();
    drop(events);
    resolute::cli::team_cmd::land_held_updates(&layout);
    assert_eq!(resolute::agents::index::state_of(&layout, "scout").unwrap(), resolute::agents::lifecycle::State::Updating);
    let mut events = std::fs::OpenOptions::new().append(true).open(layout.session_events(other)).unwrap();
    writeln!(events, "{}", serde_json::json!({"payload":{"final_state":"completed"},"seq":2,"session":other,"ts":resolute::events::clock::iso8601(1_000_000_002),"type":"session_end"})).unwrap();
    drop(events);
    resolute::cli::team_cmd::land_held_updates(&layout);
    assert_eq!(resolute::agents::index::state_of(&layout, "scout").unwrap(), resolute::agents::lifecycle::State::Active);
    let log = std::fs::read_to_string(layout.daemon_log()).unwrap();
    assert!(log.contains("update is held") && log.contains("update landed"), "{log}");
    let events = std::fs::read_to_string(layout.agents().join("updates.jsonl")).expect("agent update events");
    let rows: Vec<serde_json::Value> = events.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    assert!(rows.iter().any(|row| row["status"] == "held"));
    assert!(rows.iter().any(|row| row["status"] == "landed" && row["state"] == "active"));
}

#[test]
fn an_idle_update_records_the_result_and_service_state() {
    let home = Home::new("updateevent");
    assert!(home.run(&["agent", "activate", "scout"]).0);
    let (ok, said) = home.run(&["agent", "update", "scout"]);
    assert!(ok && said.contains("landed"), "{said}");
    let path = home.root.join("home/agents/updates.jsonl");
    let events = std::fs::read_to_string(path).expect("update events");
    let row: serde_json::Value = serde_json::from_str(events.lines().last().unwrap()).unwrap();
    assert_eq!(row["agent"], "scout");
    assert_eq!(row["status"], "landed");
    assert_eq!(row["state"], "active");
    assert_eq!(row["to_version"], "1.0.0");
}

#[test]
fn ending_the_last_inflight_session_lands_its_held_update() {
    use resolute::agents::{index, inflight, lifecycle::{State, Trigger}};
    use resolute::storage::{Layout, perms::Policy};
    let home = Home::new("updateautomatic");
    let layout = Layout::at(home.root.join("home"));
    let dir = layout.agents().join("automatic");
    std::fs::rename(layout.agents().join("scout"), &dir).unwrap();
    let manifest = dir.join("resolute.toml");
    let body = std::fs::read_to_string(&manifest).unwrap().replace("scout", "automatic");
    std::fs::write(manifest, body).unwrap();
    index::activate(&layout, "automatic", Policy::default()).unwrap();
    let session = inflight::session_opened_under(layout.root(), "automatic");
    index::apply(&layout, "automatic", Trigger::Update, Policy::default()).unwrap();
    assert_eq!(index::state_of(&layout, "automatic").unwrap(), State::Updating);
    drop(session);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while index::state_of(&layout, "automatic").unwrap() == State::Updating && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(index::state_of(&layout, "automatic").unwrap(), State::Active);
}

#[test]
fn a_question_holds_the_update_until_the_turn_settles_without_closing_the_session() {
    use std::io::Write;
    let home = Home::new("question-update");
    assert!(home.run(&["agent", "activate", "scout"]).0);
    home.a_session_of_scout_still_running();
    let layout = resolute::storage::Layout::at(home.root.join("home"));
    let append = |seq, working| {
        let mut file = std::fs::OpenOptions::new().append(true).open(layout.session_events(SESSION)).unwrap();
        writeln!(file, "{}", serde_json::json!({"payload":{"to_state":"waiting_user_input", "turn_in_progress": working},"seq":seq,"session":SESSION,"ts":resolute::events::clock::iso8601(1_000_000_002),"type":"session_state_change"})).unwrap();
    };
    append(2, true);
    let (ok, said) = home.run(&["agent", "update", "scout"]);
    assert!(ok && said.contains("held"), "{said}");
    append(3, false);
    resolute::cli::team_cmd::land_held_updates(&layout);
    assert_eq!(resolute::agents::index::state_of(&layout, "scout").unwrap(), resolute::agents::lifecycle::State::Active);
    assert!(layout.session_events(SESSION).exists());
}

#[test]
fn a_damaged_session_of_another_agent_does_not_hold_the_update() {
    let home = Home::new("other-agent-update");
    assert!(home.run(&["agent", "activate", "scout"]).0);
    home.a_session_of_scout_still_running();
    let dir = home.root.join("home/sessions").join(SESSION);
    let path = dir.join("events.jsonl");
    let body = std::fs::read_to_string(&path).unwrap().replace("scout", "another");
    std::fs::write(&path, body).unwrap();
    std::fs::write(dir.join("meta.json"), "{broken").unwrap();
    let (ok, said) = home.run(&["agent", "update", "scout"]);
    assert!(ok && said.contains("landed"), "{said}");
}

#[test]
fn an_idle_session_does_not_hold_an_update() {
    use std::io::Write;
    let home = Home::new("idle-update");
    assert!(home.run(&["agent", "activate", "scout"]).0);
    home.a_session_of_scout_still_running();
    let path = home.root.join("home/sessions").join(SESSION).join("events.jsonl");
    let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
    writeln!(file, "{}", serde_json::json!({"payload":{"to_state":"waiting_user_input"},"seq":2,"session":SESSION,"ts":resolute::events::clock::iso8601(1_000_000_002),"type":"session_state_change"})).unwrap();
    drop(file);
    let (ok, said) = home.run(&["agent", "update", "scout"]);
    assert!(ok && said.contains("landed"), "{said}");
}

#[test]
fn the_held_status_and_event_name_the_session_that_blocks_it() {
    let home = Home::new("named-update-blocker");
    assert!(home.run(&["agent", "activate", "scout"]).0);
    home.a_session_of_scout_still_running();
    assert!(home.run(&["agent", "update", "scout"]).0);
    let (_, said) = home.run(&["agent", "status", "scout"]);
    assert!(said.contains(SESSION), "{said}");
    let events = std::fs::read_to_string(home.root.join("home/agents/updates.jsonl")).unwrap();
    assert!(events.contains(SESSION), "{events}");
}

#[test]
fn an_unattributable_log_refuses_an_update_before_holding_it() {
    let home = Home::new("unknown-update-blocker");
    assert!(home.run(&["agent", "activate", "scout"]).0);
    std::fs::create_dir_all(home.root.join("home/sessions/s_unread/events.jsonl")).unwrap();
    let (ok, said) = home.run(&["agent", "update", "scout"]);
    assert!(!ok && said.contains("s_unread") && said.contains("repair"), "{said}");
    let layout = resolute::storage::Layout::at(home.root.join("home"));
    assert_eq!(resolute::agents::index::state_of(&layout, "scout").unwrap(), resolute::agents::lifecycle::State::Active);
}

#[test]
fn a_wake_ending_during_an_update_does_not_report_a_transition_failure() {
    let home = Home::new("update-wake-finish");
    assert!(home.run(&["agent", "activate", "scout"]).0);
    let layout = resolute::storage::Layout::at(home.root.join("home"));
    resolute::agents::index::apply(&layout, "scout", resolute::agents::lifecycle::Trigger::Update, resolute::storage::perms::Policy::default()).unwrap();
    resolute::agents::index::wake_ends(&layout, "scout", false, resolute::storage::perms::Policy::default()).unwrap();
    let log = common::reads::absent_or_read(&layout.daemon_log());
    assert!(!log.contains("could not record"), "{log}");
}
