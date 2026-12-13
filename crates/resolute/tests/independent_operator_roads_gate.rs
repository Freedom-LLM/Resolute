mod common;

use common::Fixture;
use resolute::update::apply::{Applied, Service, install_release};
use resolute::update::release::{Fetched, Source};
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

struct AuditNoDaemon;
impl Service for AuditNoDaemon {
    fn daemon_running(&mut self) -> bool { false }
    fn restart(&mut self) -> Result<(), String> { panic!("no daemon to restart") }
    fn answering_pid(&mut self) -> Option<u32> { None }
    fn answering_pid_within(&mut self, _: Duration) -> Result<Option<u32>, String> { Ok(None) }
}
fn ahead() -> String {
    format!("{}.0.0", resolute::update::Version::current().major + 1)
}

fn audit_release_script(body: &str) -> Fetched {
    Fetched { version: ahead(), artifact: resolute::update::release::artifact_for(&ahead(), "x86_64-unknown-linux-musl").unwrap(), binary: format!("#!/bin/sh\n{body}\n").into_bytes(), signature: "new signature".into() }
}
fn audit_old_executable(fixture: &Fixture) -> std::path::PathBuf {
    let exe = fixture.root.join("resolute");
    std::fs::write(&exe, format!("#!/bin/sh\necho resolute {}\n", env!("CARGO_PKG_VERSION"))).unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    exe
}
#[test]
fn an_update_signature_placement_failure_restores_the_old_executable() {
    let f = Fixture::new("signature-placement");
    let exe = audit_old_executable(&f);
    let old = std::fs::read(&exe).unwrap();
    std::fs::create_dir(exe.with_file_name("resolute.minisig")).unwrap();
    assert!(install_release(&exe, &audit_release_script(&format!("echo resolute {}", ahead())), &mut AuditNoDaemon, Duration::from_millis(100)).is_err());
    assert_eq!(std::fs::read(&exe).unwrap(), old, "a failed placement must not leave the new binary installed");
    assert!(!exe.with_file_name("resolute.new").exists(), "a failed update left its own staging binary and prevents a retry");
    assert!(!exe.with_file_name("resolute.minisig.new").exists());
}
#[test]
fn an_update_version_pipe_cannot_outlive_the_health_deadline() {
    let f = Fixture::new("version-pipe");
    let exe = audit_old_executable(&f);
    let old = std::fs::read(&exe).unwrap();
    let held_to_the_end = f.root.join("the-pipe-holder-ran-to-its-end");
    let holder = format!("(sleep 10; : > '{}') &\necho resolute {}", held_to_the_end.display(), ahead());
    let result = install_release(&exe, &audit_release_script(&holder), &mut AuditNoDaemon, Duration::from_millis(100)).unwrap();
    assert!(!held_to_the_end.exists(), "the health check waited for a child holding the inherited stdout to finish, past its deadline");
    assert!(matches!(result, Applied::RolledBack { .. }));
    assert_eq!(std::fs::read(&exe).unwrap(), old);
}
#[test]
fn the_service_restart_road_refuses_sessions_it_cannot_read() {
    let f = Fixture::new("restart-session");
    let layout = resolute::storage::Layout::at(f.home());
    std::fs::create_dir_all(layout.session("working")).unwrap();
    std::fs::write(layout.session_events("working"), "not a session\n").unwrap();
    assert!(!resolute::cli::team_cmd::turns_still_working(&layout, None).1.is_empty());
    let mut service = resolute::update::service::Installed { layout, home: f.home(), exe: f.root.join("absent"), stop_within: Duration::from_millis(100) };
    let refusal = service.restart().unwrap_err();
    assert!(refusal.starts_with("Update restart waits:"), "{refusal}");
}
#[test]
fn an_explicit_empty_agent_is_not_operator_device_access() {
    let f = Fixture::new("empty-device-agent");
    let layout = resolute::storage::Layout::at(f.home());
    for name in ["", " ", "\t"] {
        assert!(resolute::agents::access::home_devices_refused(&layout, Some(name), "light").is_some(), "an explicit empty agent was treated as unrestricted");
    }
    assert!(resolute::agents::access::home_devices_refused(&layout, None, "light").is_none());
}
#[test]
fn a_schedule_call_cannot_override_its_public_time_with_a_storage_alias() {
    let f = Fixture::new("schedule-alias");
    let args = serde_json::json!({"action":"create", "title":"Reminder", "starts":"2030-01-01T18:00:00Z", "starts_at":0});
    assert!(resolute::tools::schedule::check_a_schedule_call(&args).is_err());
    assert!(resolute::tools::schedule::keep_the_calendar(&f.home(), args.as_object().unwrap()).is_err());
    let list = resolute::tools::schedule::keep_the_calendar(&f.home(), serde_json::json!({"action":"list"}).as_object().unwrap()).unwrap();
    assert!(!serde_json::to_string(&list).unwrap().contains("Reminder"));
}
#[test]
fn an_own_folder_symlink_cannot_grant_a_household_agent_a_project() {
    let f = Fixture::new("own-folder-link");
    let layout = resolute::storage::Layout::at(f.home());
    let agent = resolute::agents::assistant::make_the_household_assistant(&layout, "home-helper").unwrap();
    let own = resolute::agents::identity::own_folder(&layout, &agent.name);
    std::fs::create_dir_all(own.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(f.project(), &own).unwrap();
    assert!(resolute::agents::identity::folder_it_works_in(&layout, &agent, &f.project()).is_err(), "the own-folder symlink made a project reachable");
}
struct AuditSaid(&'static str);
impl Source for AuditSaid {
    fn read_text(&mut self, _: &str) -> Result<String, String> { Ok(self.0.into()) }
    fn read_bytes(&mut self, _: &str) -> Result<Vec<u8>, String> { panic!("a version check must not download a binary") }
}
#[test]
fn a_release_version_cannot_change_the_download_path_or_query() {
    for text in ["9.0.0-../../elsewhere", "9.0.0+metadata?redirect=1", "9.0.0-rc\nmore", "9.0.0-"] {
        assert!(resolute::update::release::latest(&mut AuditSaid(text), "https://releases.example").is_err(), "{text} was accepted as a release path");
    }
    assert_eq!(resolute::update::release::latest(&mut AuditSaid("v9.0.0-RC2\n"), "https://releases.example").unwrap(), "9.0.0-RC2");
}
#[test]
fn audit_empty_settings_and_page_install_do_not_widen_authority() {
    let f = Fixture::new("empty-settings");
    f.write_config("[update]\nmode = ''\n");
    assert!(resolute::config::load_for_the_daemon(&f.home()).is_err());
    let cfg = audit_config_in(&f, "[agent_runtime]\nanswers_messages = ' '\n");
    assert!(resolute::daemon::updates::update_mode(Some(&cfg)).is_none());
    assert!(resolute::daemon::platforms::answers_messages(Some(&cfg)).is_none());
    assert_eq!(resolute::daemon::levels::level_needed(&resolute::daemon::protocol::ClientMessage::UpdateInstall), resolute::daemon::levels::Level::Admin);
    let layout = resolute::storage::Layout::at(f.home());
    let mut agent = resolute::agents::assistant::make_the_household_assistant(&layout, "legacy").unwrap();
    agent.access.own_folder_only = false;
    assert!(agent.access.projects.is_empty());
    assert_eq!(resolute::agents::identity::project_confinement(&layout, &agent).unwrap().projects, vec![resolute::agents::identity::own_folder(&layout, "legacy").display().to_string()]);
    agent.runtime.mode = Some(String::new());
    assert!(agent.runtime.declared_mode().is_none());
    agent.runtime.mode = None;
    assert!(agent.runtime.declared_mode().is_none());
}
#[test]
fn update_siblings_never_follow_a_planted_symlink() {
    for sibling in ["resolute.update-probe", "resolute.new", "resolute.minisig.new"] {
        let f = Fixture::new(sibling);
        let exe = audit_old_executable(&f);
        let held = f.root.join("held");
        std::fs::write(&held, b"private marker").unwrap();
        std::os::unix::fs::symlink(&held, f.root.join(sibling)).unwrap();
        assert!(install_release(&exe, &audit_release_script(&format!("echo resolute {}", ahead())), &mut AuditNoDaemon, Duration::from_millis(100)).is_err(), "{sibling} was followed");
        assert_eq!(std::fs::read(&held).unwrap(), b"private marker");
        assert!(std::fs::read_to_string(&exe).unwrap().contains(&format!("echo resolute {}\n", env!("CARGO_PKG_VERSION"))));
    }
}
#[test]
fn the_offered_surface_keeps_runtime_tool_refusals() {
    let f = Fixture::new("surface-refusals");
    let cfg = audit_config_in(&f, "");
    let mcp = resolute::mcp::stdio::Registry::connect_all(&cfg);
    let runtime = resolute::agents::identity::Runtime { allowed_tools: Some(vec!["Schedule".into(), "Read".into()]), disallowed_tools: vec!["read".into()], ..Default::default() };
    let surface = resolute::session::turn::session_surface(&f.project(), &mcp, &[], &resolute::tools::budget::Budgets::new(), Some(&runtime), &resolute::mcp::shapes::Known::default());
    assert_eq!(resolute::session::turn::names_in(&surface), vec!["Schedule"]);
}

fn audit_config_in(f: &Fixture, body: &str) -> resolute::config::Config {
    f.write_config(body);
    resolute::config::load_for_the_daemon(&f.home()).unwrap()
}
#[test]
fn a_package_owned_update_path_is_refused_even_when_its_folder_is_writable() {
    if let Some(path) = std::env::var_os("AUDIT_PACKAGE_PATH") {
        let path = std::path::PathBuf::from(path);
        let old = std::fs::read(&path).unwrap();
        let refused = resolute::update::apply::writable_in_place(&path).unwrap_err();
        assert!(refused.contains("package"), "{refused}");
        let refused = install_release(&path, &audit_release_script(&format!("echo resolute {}", ahead())), &mut AuditNoDaemon, Duration::from_millis(100)).unwrap_err();
        assert!(refused.contains("package"), "the apply road skipped package ownership: {refused}");
        assert_eq!(std::fs::read(path).unwrap(), old);
        return;
    }
    let f = Fixture::new("package-owned-update");
    let exe = audit_old_executable(&f);
    let bin = f.root.join("commands");
    std::fs::create_dir(&bin).unwrap();
    for name in ["dpkg-query", "rpm"] {
        let path = bin.join(name);
        std::fs::write(&path, "#!/bin/sh\necho package-owned\nexit 0\n").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "a_package_owned_update_path_is_refused_even_when_its_folder_is_writable", "--nocapture"])
        .env("AUDIT_PACKAGE_PATH", exe).env("PATH", bin)
        .stdin(std::process::Stdio::null()).output().unwrap();
    let said = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    let said = said.lines().filter(|line| !line.starts_with("test result:")).collect::<Vec<_>>().join("\n");
    assert!(output.status.success(), "{said}");
}
#[test]
fn an_unreadable_session_inventory_does_not_mean_no_working_turns() {
    let f = Fixture::new("session-inventory");
    let layout = resolute::storage::Layout::at(f.home());
    std::fs::write(layout.sessions(), b"not a session directory").unwrap();
    let (working, unread) = resolute::cli::team_cmd::turns_still_working(&layout, None);
    assert!(working.is_empty());
    assert!(!unread.is_empty(), "a failed inventory was read as no working sessions");
}
#[test]
fn rollback_removes_a_new_signature_when_the_old_binary_had_none() {
    let f = Fixture::new("rollback-no-signature");
    let exe = audit_old_executable(&f);
    let result = install_release(&exe, &audit_release_script("exit 3"), &mut AuditNoDaemon, Duration::from_millis(100)).unwrap();
    assert!(matches!(result, Applied::RolledBack { .. }));
    assert!(!exe.with_file_name("resolute.minisig").exists(), "the new signature remained beside the restored old binary");
}
#[test]
fn an_explicit_chat_fallback_is_not_erased_by_an_unrelated_bot_declaration() {
    let f = Fixture::new("chat-fallback-selection");
    let layout = resolute::storage::Layout::at(f.home());
    resolute::agents::assistant::make_the_household_assistant(&layout, "fallback").unwrap();
    let owner = resolute::agents::assistant::make_the_household_assistant(&layout, "owner").unwrap();
    let manifest = resolute::agents::identity::install_dir(&layout, &owner.name).unwrap().join(resolute::agents::identity::MANIFEST_FILE);
    let body = format!("{}\n[platforms]\ntelegram='@owned_bot'\ndiscord='12345'\nslack='U12345'\n", std::fs::read_to_string(&manifest).unwrap());
    std::fs::write(manifest, body).unwrap();
    let cfg = audit_config_in(&f, "[agent_runtime]\nmulti_agent=true\nanswers_messages='fallback'\n[platforms]\nallowed_chat_ids=['12345']\nallowed_user_ids=['42']\n[platforms.telegram]\ntoken='configured'\n[platforms.discord]\ntoken='configured'\n[platforms.slack]\ntoken='configured'\napp_token='configured'\n");
    let log = resolute::daemon::log::DaemonLog::open(&f.root.join("daemon.log"), false).unwrap();
    let (telegram, mut router) = resolute::daemon::platforms::channels(&layout, Some(&cfg), &log);
    let discord = resolute::daemon::platforms::discord_channels(&layout, Some(&cfg), &mut router, &log);
    let slack = resolute::daemon::platforms::slack_channels(&layout, Some(&cfg), &mut router, &log);
    for (platform, agents) in [("telegram", telegram.iter().map(|c| c.agent.as_str()).collect::<Vec<_>>()), ("discord", discord.iter().map(|c| c.agent.as_str()).collect()), ("slack", slack.iter().map(|c| c.agent.as_str()).collect())] {
        assert!(agents.contains(&"fallback"), "{platform} dropped the explicitly chosen fallback because another bot was declared");
    }
}
#[test]
fn with_multi_agent_off_every_chat_platform_is_the_install_own_agent_whatever_a_manifest_or_the_fallback_names() {
    let f = Fixture::new("chat-own-agent-selection");
    let layout = resolute::storage::Layout::at(f.home());
    resolute::agents::assistant::make_the_household_assistant(&layout, "fallback").unwrap();
    let owner = resolute::agents::assistant::make_the_household_assistant(&layout, "owner").unwrap();
    let manifest = resolute::agents::identity::install_dir(&layout, &owner.name).unwrap().join(resolute::agents::identity::MANIFEST_FILE);
    let body = format!("{}\n[platforms]\ntelegram='@owned_bot'\ndiscord='12345'\nslack='U12345'\n", std::fs::read_to_string(&manifest).unwrap());
    std::fs::write(manifest, body).unwrap();
    let cfg = audit_config_in(&f, "[agent_runtime]\nanswers_messages='fallback'\n[platforms]\nallowed_chat_ids=['12345']\nallowed_user_ids=['42']\n[platforms.telegram]\ntoken='configured'\n[platforms.discord]\ntoken='configured'\n[platforms.slack]\ntoken='configured'\napp_token='configured'\n");
    assert!(resolute::daemon::platforms::the_own_agent_answers(Some(&cfg)), "multi-agent is on by default");
    let log = resolute::daemon::log::DaemonLog::open(&f.root.join("daemon.log"), false).unwrap();
    let (telegram, mut router) = resolute::daemon::platforms::channels(&layout, Some(&cfg), &log);
    let discord = resolute::daemon::platforms::discord_channels(&layout, Some(&cfg), &mut router, &log);
    let slack = resolute::daemon::platforms::slack_channels(&layout, Some(&cfg), &mut router, &log);
    for (platform, agents) in [("telegram", telegram.iter().map(|c| c.agent.as_str()).collect::<Vec<_>>()), ("discord", discord.iter().map(|c| c.agent.as_str()).collect()), ("slack", slack.iter().map(|c| c.agent.as_str()).collect())] {
        assert_eq!(agents, vec![resolute::daemon::platforms::THE_OWN_AGENT], "{platform} is not answered by the install's own agent alone with multi-agent off");
        assert_eq!(resolute::daemon::platforms::who_answers_chat(Some(&cfg), &layout, platform), resolute::daemon::platforms::THE_OWN_AGENT_UNNAMED, "{platform}");
    }
    assert!(resolute::daemon::platforms::tokens_nobody_answers(&layout, Some(&cfg)).is_empty());
}
#[test]
fn daemon_arming_preserves_paused_and_terminated_always_on_agents() {
    let f = Fixture::new("arming-states");
    let layout = resolute::storage::Layout::at(f.home());
    let policy = resolute::storage::perms::Policy::default();
    for name in ["fresh", "paused", "ended"] { resolute::agents::assistant::make_the_household_assistant(&layout, name).unwrap(); }
    resolute::agents::index::forget(&layout, "fresh", policy).unwrap();
    resolute::agents::index::install(&layout, "fresh", policy).unwrap();
    resolute::agents::index::apply(&layout, "paused", resolute::agents::lifecycle::Trigger::Pause, policy).unwrap();
    resolute::agents::index::apply(&layout, "ended", resolute::agents::lifecycle::Trigger::Terminate, policy).unwrap();
    resolute::agents::index::arm_the_always_on(&layout, policy);
    assert_eq!(resolute::agents::index::state_of(&layout, "fresh").unwrap(), resolute::agents::lifecycle::State::Active);
    assert_eq!(resolute::agents::index::state_of(&layout, "paused").unwrap(), resolute::agents::lifecycle::State::Paused);
    assert_eq!(resolute::agents::index::state_of(&layout, "ended").unwrap(), resolute::agents::lifecycle::State::Terminated);
}
#[test]
fn cli_shared_memory_grant_and_revoke_reach_what_an_agent_reads() {
    let f = Fixture::new("shared-memory-road");
    let layout = resolute::storage::Layout::at(f.home());
    let agent = resolute::agents::assistant::make_the_household_assistant(&layout, "home-helper").unwrap();
    assert!(resolute::agents::access::reads_the_shared_shelf(&layout, None), "the control failed: the operator's own assistant does not read the shared memory");
    let before = resolute::agents::access::reads_the_shared_shelf(&layout, Some(&agent.name));
    let granted = f.cli(&["agent", "access", "grant", "home-helper", "--shared-memory"]);
    let shown = f.cli(&["agent", "access", "show", "home-helper"]);
    let after_grant = resolute::agents::access::reads_the_shared_shelf(&layout, Some(&agent.name));
    let revoked = f.cli(&["agent", "access", "revoke", "home-helper", "--shared-memory"]);
    let after_revoke = resolute::agents::access::reads_the_shared_shelf(&layout, Some(&agent.name));
    assert!(!before, "an installed agent read the operator's shared memory before the operator turned it on");
    assert!(granted.ok && after_grant, "the grant did not reach what the agent reads: {}", granted.all());
    assert!(shown.all().contains("shared_memory: yes"), "access show does not say the agent reads the shared memory: {}", shown.all());
    assert!(revoked.ok && !after_revoke, "the revoke did not reach what the agent reads: {}", revoked.all());
}

#[test]
fn cli_device_and_project_revocations_reach_the_wake_and_tool_checks() {
    let f = Fixture::new("overlay-roads");
    let layout = resolute::storage::Layout::at(f.home());
    let agent = resolute::agents::assistant::make_the_household_assistant(&layout, "home-helper").unwrap();
    assert!(resolute::agents::access::home_devices_refused(&layout, Some(&agent.name), "light").is_none());
    let revoked = f.cli(&["agent", "access", "revoke", "home-helper", "--home-devices"]);
    assert!(revoked.ok, "{}", revoked.all());
    assert!(resolute::agents::access::home_devices_refused(&layout, Some(&agent.name), "light").is_some());
    let project = f.project().display().to_string();
    let granted = f.cli(&["agent", "access", "grant", "home-helper", "--projects", &project]);
    assert!(granted.ok, "{}", granted.all());
    assert_eq!(resolute::agents::identity::folder_it_works_in(&layout, &agent, &f.project()).unwrap(), f.project());
    let revoked = f.cli(&["agent", "access", "revoke", "home-helper", "--projects", &project]);
    assert!(revoked.ok, "{}", revoked.all());
    assert_eq!(resolute::agents::identity::folder_it_works_in(&layout, &agent, &f.project()).unwrap(), resolute::agents::identity::own_folder(&layout, &agent.name));
}
#[test]
fn package_ownership_survives_a_merged_usr_path_alias() {
    if let Some(path) = std::env::var_os("AUDIT_MERGED_PACKAGE_PATH") {
        let path = std::path::PathBuf::from(path);
        let old = std::fs::read(&path).unwrap();
        let refused = resolute::update::apply::writable_in_place(&path).unwrap_err();
        assert!(refused.contains("owned by a package manager"), "{refused}");
        assert!(install_release(&path, &audit_release_script(&format!("echo resolute {}", ahead())), &mut AuditNoDaemon, Duration::from_millis(100)).is_err());
        assert_eq!(std::fs::read(path).unwrap(), old);
        return;
    }
    let f = Fixture::new("merged-package-path");
    let prefix = f.root.join("image");
    std::fs::create_dir_all(prefix.join("usr/bin")).unwrap();
    std::os::unix::fs::symlink(prefix.join("usr/bin"), prefix.join("bin")).unwrap();
    let exe = prefix.join("usr/bin/resolute");
    std::fs::copy(audit_old_executable(&f), &exe).unwrap();
    let alias = prefix.join("bin/resolute");
    assert_eq!(std::fs::canonicalize(&alias).unwrap(), std::fs::canonicalize(&exe).unwrap());
    let commands = f.root.join("commands");
    std::fs::create_dir(&commands).unwrap();
    for name in ["dpkg-query", "rpm"] {
        let program = commands.join(name);
        std::fs::write(&program, "#!/bin/sh\nif [ \"$2\" = \"$AUDIT_PACKAGE_ALIAS\" ]; then exit 0; fi\nexit 1\n").unwrap();
        std::fs::set_permissions(program, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "package_ownership_survives_a_merged_usr_path_alias", "--nocapture"])
        .env("AUDIT_MERGED_PACKAGE_PATH", exe).env("AUDIT_PACKAGE_ALIAS", alias).env("PATH", commands)
        .stdin(std::process::Stdio::null()).output().unwrap();
    let said = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    let said = said.lines().filter(|line| !line.starts_with("test result:")).collect::<Vec<_>>().join("\n");
    assert!(output.status.success(), "{said}");
}
#[test]
fn concurrent_installs_cannot_replace_each_others_rollback_binary() {
    let f = Fixture::new("concurrent-update-rollback");
    let exe = audit_old_executable(&f);
    let old = std::fs::read(&exe).unwrap();
    let slow = audit_release_script("exec sleep 10");
    let expected = slow.binary.clone();
    let first_exe = exe.clone();
    let first = std::thread::spawn(move || install_release(&first_exe, &slow, &mut AuditNoDaemon, Duration::from_secs(1)));
    let deadline = Instant::now() + Duration::from_secs(5);
    while std::fs::read(&exe).unwrap() != expected && !first.is_finished() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    let placed = std::fs::read(&exe).unwrap() == expected;
    let second = install_release(&exe, &audit_release_script(&format!("echo resolute {}", ahead())), &mut AuditNoDaemon, Duration::from_millis(500));
    let first = first.join().unwrap().unwrap();
    assert!(placed, "the first attempt must be in its health check before the second starts");
    assert!(matches!(first, Applied::RolledBack { .. }));
    let refusal = second.unwrap_err();
    assert!(refusal.contains("Another update is already in progress"), "{refusal}");
    assert_eq!(std::fs::read(&exe).unwrap(), old, "one attempt overwrote the other attempt's rollback copy");
    assert!(matches!(install_release(&exe, &audit_release_script(&format!("echo resolute {}", ahead())), &mut AuditNoDaemon, Duration::from_millis(500)).unwrap(), Applied::Installed { .. }));
}
