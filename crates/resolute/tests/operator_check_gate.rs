#[path = "common/reads.rs"]
mod reads;

use resolute::daemon::workspace;

fn repository_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate sits two directories below the repository root")
        .to_path_buf()
}

fn front_end(named: &str) -> String {
    reads::must_read(&repository_root().join("dashboard/src").join(named))
}

fn scratch(tag: &str) -> std::path::PathBuf {
    let dir = resolute::storage::scratch::root().join(format!(
        "operator-check-{tag}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    dir
}

#[test]
fn a_directory_a_session_could_run_in_is_accepted_and_says_whether_it_can_be_written() {
    let dir = scratch("good");
    let checked = workspace::check_for_session(&dir.with_extension("home"), &dir.display().to_string())
        .unwrap_or_else(|refusal| panic!("{}", refusal.message()));
    assert_eq!(checked.path, dir.display().to_string());
    assert!(
        checked.writable,
        "a directory the daemon just created is reported as one it cannot write in"
    );
}

#[test]
fn a_path_that_is_not_a_directory_is_refused_and_named() {
    let dir = scratch("file");
    let file = dir.join("a-file");
    std::fs::write(&file, b"not a directory").expect("a file");
    let refusal = workspace::check_for_session(&dir.with_extension("home"), &file.display().to_string())
        .err()
        .expect("a file is not a directory a session runs in");
    assert!(
        refusal.is_the_callers_fault(),
        "an operator typing a filename is told it is the daemon's fault"
    );
    assert!(
        refusal.message().contains(&file.display().to_string()),
        "the refusal does not name what was typed: {}",
        refusal.message()
    );
}

#[test]
fn a_directory_that_cannot_be_listed_is_refused_rather_than_read_as_absent() {
    use std::os::unix::fs::PermissionsExt;

    let dir = scratch("sealed");
    let sealed = dir.join("sealed");
    std::fs::create_dir_all(&sealed).expect("a directory");
    std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o000))
        .expect("the directory is sealed");

    let held = workspace::check_for_session(&dir.with_extension("home"), &sealed.display().to_string());
    std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o755))
        .expect("the directory is opened again");

    // SAFETY: geteuid takes no argument, reads a value the kernel keeps for this
    // process, and cannot fail.
    if unsafe { libc::geteuid() } == 0 {
        assert!(
            held.is_ok(),
            "this test runs as root, which can list a directory nobody else can, so \
             the refusal below is not what an ordinary operator would meet"
        );
        return;
    }

    let refusal = held
        .err()
        .expect("a directory the daemon cannot list is refused");
    assert!(
        refusal.message().contains("cannot be listed")
            || refusal.message().contains("cannot be read"),
        "a directory that is there and cannot be opened is reported as one that is \
         not there, so an operator is told to create something that already exists: {}",
        refusal.message()
    );
}

#[test]
fn an_empty_path_is_refused_with_what_to_type_instead() {
    let dir = scratch("empty");
    for empty in ["", "   "] {
        let refusal = workspace::check_for_session(&dir.with_extension("home"), empty)
            .err()
            .expect("an empty path is not a directory");
        assert!(
            refusal.message().contains("directory"),
            "an empty path is refused with nothing said about what to type: {}",
            refusal.message()
        );
    }
}

#[test]
fn one_rule_decides_whether_a_directory_will_hold_a_session() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let registry = reads::must_read(&root.join("src/daemon/registry.rs"));
    assert!(
        registry.contains("workspace::check"),
        "starting a session decides for itself whether a directory will do, so the \
         field an operator types into can accept a path that starting then refuses"
    );
    let conn = reads::must_read(&root.join("src/daemon/conn.rs"));
    assert!(
        conn.contains("workspace::check"),
        "the socket decides for itself"
    );
    assert!(
        !registry.contains("is_dir()"),
        "starting a session decides on its own whether a directory is there, and the \
         call it uses reports an unreadable directory as an absent one"
    );
}

#[test]
fn the_field_an_operator_types_a_directory_into_asks_the_daemon() {
    let source = front_end("components/NewProject.tsx");
    assert!(
        source.contains("'directory.check'"),
        "the new-project field decides on its own whether a path will do"
    );
    for local_guess in ["setTimeout", "startsWith('/')", "candidate.length >"] {
        assert!(
            !source.contains(local_guess),
            "the new-project field works the answer out for itself with \
             `{local_guess}`, so it can report a directory verified that the daemon \
             has never seen"
        );
    }
}

#[test]
fn settings_has_a_devices_tab_and_no_access_tab() {
    let source = front_end("components/SettingsPanel.tsx");
    assert!(
        source.contains("'Devices'") && !source.contains("'Access'"),
        "Settings offers an Access tab, or no Devices tab"
    );
    assert!(
        !repository_root().join("dashboard/src/components/SettingsAccessToken.tsx").exists(),
        "an Access panel is shipped beside the Devices tab"
    );
}

#[test]
fn every_command_the_sign_in_page_names_is_one_the_binary_takes() {
    let source = front_end("components/SignInHelp.tsx");
    let mut named = Vec::new();
    let mut rest = source.as_str();
    while let Some(at) = rest.find("<code>resolute ") {
        let tail = &rest[at + "<code>".len()..];
        let Some(end) = tail.find('<') else { break };
        named.push(tail[..end].trim().to_string());
        rest = &tail[end..];
    }
    assert!(
        !named.is_empty(),
        "the panel names no command at all, so this walk measures nothing"
    );

    assert!(
        refuses_an_invented_command(),
        "the binary answers a command nobody declared without saying so, so running \
         the commands below cannot tell a real one from an invented one"
    );

    for command in &named {
        let words: Vec<&str> = command.split_whitespace().skip(1).collect();
        assert!(!words.is_empty(), "`{command}` names no verb at all");
        let said = answered(&words);
        assert!(
            !refuses(&said),
            "the panel tells an operator to run `{command}` and the binary does not \
             take it, so following that instruction answers with a refusal. It said: \
             {}",
            said.lines().next().unwrap_or_default()
        );
    }
}

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

fn answered(words: &[&str]) -> String {
    let home = scratch("commands");
    let run = std::process::Command::new(BIN)
        .args(words)
        .env("RESOLUTE_HOME", &home)
        .env("HOME", &home)
        .output()
        .unwrap_or_else(|err| panic!("`resolute {}` did not run: {err}", words.join(" ")));
    format!(
        "{}{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    )
}

fn refuses(said: &str) -> bool {
    let low = said.to_lowercase();
    low.contains("unknown") || low.contains("is not a command") || low.contains("usage:")
}

fn refuses_an_invented_command() -> bool {
    refuses(&answered(&["dashboard", "nothing-declares-this"]))
        && refuses(&answered(&["nothing-declares-this"]))
}

#[test]
fn the_providers_a_panel_offers_are_the_providers_the_build_knows() {
    let offered = resolute::daemon::models::offered(None);
    let rows = offered["providers"]
        .as_array()
        .expect("a list of providers");
    assert_eq!(
        rows.len(),
        resolute::cli::providers::PROVIDERS.len(),
        "the panel is offered a different number of providers than the build knows"
    );
    assert!(
        rows.len() >= 5,
        "{} providers is too few to mean anything",
        rows.len()
    );

    for row in rows {
        let key = row["key"].as_str().expect("a key");
        let known = resolute::cli::providers::find(key)
            .unwrap_or_else(|| panic!("`{key}` is offered and the build does not know it"));
        assert_eq!(row["label"], known.label);
        assert_eq!(row["base_url"], known.base_url);
        assert_eq!(
            row["local"],
            known.is_local(),
            "`{key}` is offered under the wrong heading, so a runtime on this machine \
             is listed as one that is reached over the network or the other way round"
        );
    }
    assert!(
        rows.iter().any(|row| row["local"] == true),
        "no provider is offered as one that runs on this machine"
    );
    assert!(
        rows.iter().any(|row| row["local"] == false),
        "no provider is offered as a hosted one"
    );
}

#[test]
fn a_provider_this_build_does_not_know_is_refused_rather_than_reached_for() {
    let refusal = resolute::daemon::models::reach_a_provider(None, "nothing-declares-this", "", "")
        .expect_err("an unknown provider is refused");
    assert!(
        refusal.is_the_callers_fault(),
        "choosing a provider that does not exist is reported as the daemon's fault"
    );
    assert!(
        refusal.message().contains("nothing-declares-this"),
        "the refusal does not name what was asked for: {}",
        refusal.message()
    );

    let saved = resolute::daemon::models::keep_the_choice(
        &resolute::storage::Layout::at(scratch("unknown-provider")),
        None,
        "nothing-declares-this",
        "",
        "",
    );
    assert!(
        saved.is_err(),
        "a provider the build cannot reach was written to the configuration anyway, so \
         the next session opens on a backend nothing implements"
    );
}

#[test]
fn choosing_a_provider_writes_the_key_where_the_runtime_reads_it_and_not_beside_it() {
    let home = scratch("provider-save");
    let layout = resolute::storage::Layout::at(&home);
    let answered =
        resolute::daemon::models::keep_the_choice(&layout, None, "openrouter", "", "tk-probe-key")
            .unwrap_or_else(|refusal| panic!("{}", refusal.message()));
    assert_eq!(answered["key_stored"], true);

    let config = reads::must_read(&layout.config());
    assert!(
        config.contains("openrouter"),
        "the provider an operator chose is not in the configuration: {config}"
    );
    assert!(
        !config.contains("tk-probe-key"),
        "the key was written into the configuration file, which is not the file the \
         daemon keeps at 0600: {config}"
    );

    let secrets = reads::must_read(&layout.secrets());
    assert!(
        secrets.contains("tk-probe-key"),
        "the key was not written to the secrets file, so the runtime has nothing to \
         authenticate with: {secrets}"
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(layout.secrets())
            .expect("the secrets file")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            mode, 0o600,
            "the secrets file holding an operator's key is readable by more than its \
             owner: {mode:o}"
        );
    }
}

#[test]
fn saving_without_a_key_leaves_the_one_that_is_there() {
    let home = scratch("provider-nokey");
    let layout = resolute::storage::Layout::at(&home);
    resolute::daemon::models::keep_the_choice(&layout, None, "openrouter", "", "tk-first-key")
        .unwrap_or_else(|refusal| panic!("{}", refusal.message()));
    let answered = resolute::daemon::models::keep_the_choice(&layout, None, "ollama", "", "")
        .unwrap_or_else(|refusal| panic!("{}", refusal.message()));
    assert_eq!(answered["key_stored"], false);
    assert!(
        reads::must_read(&layout.secrets()).contains("tk-first-key"),
        "moving to a runtime that needs no key threw away the key for the one that \
         does, so going back means finding it again"
    );
}

#[test]
fn the_providers_panel_asks_the_daemon_rather_than_holding_its_own_list() {
    let source = front_end("components/SettingsProviders.tsx");
    assert!(
        source.contains("'providers'") && source.contains("'provider.reach'"),
        "the providers panel does not ask the daemon what it offers or whether it can \
         be reached"
    );
    for held in ["127.0.0.1", "localhost:", "https://api.", "setTimeout"] {
        assert!(
            !source.contains(held),
            "the providers panel carries `{held}` of its own, so what it shows and \
             what the daemon can actually reach are two different lists"
        );
    }
}

#[test]
fn a_key_is_written_to_the_secrets_file_the_operator_configured() {
    let home = scratch("secrets-elsewhere");
    let layout = resolute::storage::Layout::at(&home);
    let elsewhere = home.join("kept-here").join("secrets.toml");

    let project = home.join("project");
    std::fs::create_dir_all(project.join(".resolute")).expect("a project directory");
    std::fs::write(
        project.join(".resolute").join("config.toml"),
        format!("secrets_file = \"{}\"\n", elsewhere.display()),
    )
    .expect("a project configuration");
    let config = resolute::config::load(&resolute::config::load::Paths {
        system_dir: home.join("no-system-config"),
        user_dir: project.join(".resolute"),
        project_dir: home.join("no-project-config"),
    })
    .expect("the configuration loads");
    assert_eq!(
        resolute::daemon::models::credential_destination(&layout, Some(&config)),
        elsewhere,
        "a configured secrets file is not the one the daemon would write to, so a key \
         goes where the runtime does not read it"
    );
    assert_eq!(
        resolute::daemon::models::credential_destination(&layout, None),
        layout.secrets(),
        "with nothing configured the daemon writes somewhere other than its own \
         secrets file"
    );

    let blank = home.join("blank");
    std::fs::create_dir_all(blank.join(".resolute")).expect("a second project");
    std::fs::write(
        blank.join(".resolute").join("config.toml"),
        "secrets_file = \"\"\n",
    )
    .expect("a configuration naming nothing");
    let empty = resolute::config::load(&resolute::config::load::Paths {
        system_dir: home.join("no-system-config"),
        user_dir: blank.join(".resolute"),
        project_dir: home.join("no-project-config"),
    })
    .expect("the configuration loads");
    assert_eq!(
        resolute::daemon::models::credential_destination(&layout, Some(&empty)),
        layout.secrets(),
        "a configuration that names an empty secrets file is taken literally, so the \
         key is written to a path with no name and the operator is told it was saved"
    );

    let answered = resolute::daemon::models::keep_the_choice(
        &layout,
        Some(&config),
        "openrouter",
        "",
        "tk-elsewhere",
    )
    .unwrap_or_else(|refusal| panic!("{}", refusal.message()));
    assert_eq!(answered["secrets_file"], elsewhere.display().to_string());
    assert!(
        reads::must_read(&elsewhere).contains("tk-elsewhere"),
        "the key was not written to the file the configuration names"
    );
    assert!(
        reads::absent_or_read(&layout.secrets()).is_empty(),
        "the key was written to the default secrets file as well, so it is in a place \
         the operator did not choose"
    );
}

#[test]
fn every_place_the_deploy_menu_offers_is_a_place_the_daemon_sends() {
    use resolute::agents::connector::Platform;

    let offered = resolute::daemon::deploy::where_it_can_send(None);
    let rows = offered.as_array().expect("a list of targets");
    assert!(!rows.is_empty(), "the menu is offered nothing");
    for row in rows {
        let id = row["id"].as_str().expect("an id");
        let platform = Platform::parse(id)
            .unwrap_or_else(|| panic!("`{id}` is offered and the daemon sends nowhere by it"));
        assert_eq!(row["label"], resolute::daemon::deploy::label(platform));
        assert!(
            !row["destination_asked_for"]
                .as_str()
                .unwrap_or_default()
                .is_empty(),
            "`{id}` is offered with nothing said about what to type to address it"
        );
        assert_eq!(
            row["configured"], false,
            "with no configuration at all, `{id}` is offered as one the daemon can \
             already send over, so choosing it reaches a refusal an operator was not \
             warned about"
        );
    }
}

#[test]
fn sending_without_a_token_or_a_destination_is_refused_before_anything_is_reached_for() {
    let layout = resolute::storage::Layout::at(scratch("deploy"));

    let no_destination =
        resolute::daemon::deploy::send_conversation(&layout, None, "s-any", "slack", "   ")
            .expect_err("sending nowhere is refused");
    assert!(no_destination.is_the_callers_fault());
    assert!(
        no_destination.message().contains("channel id"),
        "the refusal does not say what to type: {}",
        no_destination.message()
    );

    let no_token =
        resolute::daemon::deploy::send_conversation(&layout, None, "s-any", "slack", "C123")
            .expect_err("sending with no token is refused");
    assert!(
        no_token.message().contains("platforms.slack.token"),
        "the refusal does not name the setting that would fix it: {}",
        no_token.message()
    );

    let nowhere =
        resolute::daemon::deploy::send_conversation(&layout, None, "carrier-pigeon", "s", "d")
            .expect_err("a place the daemon does not send is refused");
    assert!(
        nowhere.is_the_callers_fault(),
        "choosing somewhere the build does not send is reported as the daemon's fault"
    );
}

#[test]
fn a_conversation_sent_onward_is_what_was_said_in_it() {
    let home = scratch("deploy-conversation");
    let layout = resolute::storage::Layout::at(&home);
    let mut log = resolute::events::log::EventLog::open(
        &layout,
        "s-talk",
        resolute::storage::perms::Policy::default(),
        resolute::events::log::DEFAULT_INLINE_THRESHOLD_BYTES,
    )
    .expect("a log");

    let payload = |value: serde_json::Value| value.as_object().cloned().unwrap();
    log.append(resolute::events::Event::new(
        0,
        "2020-01-01T00:00:00Z",
        "s-talk",
        "user_msg",
        payload(serde_json::json!({ "content": "what changed", "storage": "inline" })),
    ))
    .expect("the operator's message");
    log.append(resolute::events::Event::new(
        0,
        "2020-01-01T00:00:01Z",
        "s-talk",
        "model_turn",
        payload(serde_json::json!({
            "turn": 1,
            "content": "the second one",
            "finish_reason": "stop",
            "tokens_in": 1,
            "tokens_out": 1,
            "latency_ms": 1,
        })),
    ))
    .expect("the reply");

    let said = resolute::daemon::deploy::conversation(&layout, "s-talk")
        .unwrap_or_else(|refusal| panic!("{}", refusal.message()));
    assert!(
        said.contains("what changed"),
        "the operator's own words are missing: {said}"
    );
    assert!(
        said.contains("the second one"),
        "the reply is missing: {said}"
    );
    assert!(
        said.find("what changed") < said.find("the second one"),
        "the conversation is sent out of the order it happened in: {said}"
    );

    let empty = resolute::daemon::deploy::conversation(&layout, "s-nothing-said")
        .expect_err("a session with nothing in it is refused");
    assert!(
        empty.is_the_callers_fault(),
        "a session nobody has spoken in is reported as the daemon's own failure"
    );
}

#[test]
fn the_deploy_menu_asks_the_daemon_where_it_can_send() {
    let source = front_end("components/DeployMenu.tsx");
    assert!(
        source.contains("'deploy.targets'") && source.contains("type: 'deploy'"),
        "the deploy menu does not ask the daemon where it can send or ask it to send"
    );
    assert!(
        source.contains("{target.label}"),
        "the menu shows a name of its own rather than the one the daemon offered"
    );
    assert!(
        source.contains("destinationAskedFor"),
        "the menu sends without asking where to, so the daemon refuses every choice"
    );
}

fn a_finished_session(layout: &resolute::storage::Layout, id: &str) {
    let project = the_working_folder(layout);
    std::fs::create_dir_all(&project).expect("a working folder");
    a_finished_session_in(layout, id, &project.display().to_string())
}

fn the_working_folder(layout: &resolute::storage::Layout) -> std::path::PathBuf {
    layout.root().join("project")
}

fn attachments_kept_for(layout: &resolute::storage::Layout, id: &str) -> std::path::PathBuf {
    resolute::daemon::sessionctl::attachments_of_a_session_in(&the_working_folder(layout), id)
}

fn a_finished_session_in(layout: &resolute::storage::Layout, id: &str, project: &str) {
    let mut log = resolute::events::log::EventLog::open(
        layout,
        id,
        resolute::storage::perms::Policy::default(),
        resolute::events::log::DEFAULT_INLINE_THRESHOLD_BYTES,
    )
    .expect("a log");
    let payload = |value: serde_json::Value| value.as_object().cloned().unwrap();
    log.append(resolute::events::Event::new(
        0,
        "2020-01-01T00:00:00Z",
        id,
        "session_start",
        payload(serde_json::json!({
            "project_path": project,
            "model_id": "probe/model",
            "agent": "probe",
            "config_snapshot": {},
            "pid": 1,
        })),
    ))
    .expect("a start");
    log.append(resolute::events::Event::new(
        0,
        "2020-01-01T00:00:01Z",
        id,
        "session_end",
        payload(serde_json::json!({
            "final_state": "completed",
            "total_turns": 0,
            "total_tool_calls": 0,
            "total_events": 2,
            "duration_sec": 1,
        })),
    ))
    .expect("an end");
}

#[test]
fn removing_a_session_takes_the_directory_the_cleaner_would_take() {
    let home = scratch("forget");
    let layout = resolute::storage::Layout::at(&home);
    a_finished_session(&layout, "s-done");
    assert!(
        layout.session("s-done").is_dir(),
        "the fixture wrote no session directory, so this measures nothing"
    );

    let registry = resolute::daemon::registry::Registry::new(
        layout.root().to_path_buf(),
        resolute::daemon::perm::Broker::new(),
    );
    let answered = resolute::daemon::sessionctl::forget(
        &layout,
        resolute::storage::perms::Policy::default(),
        &registry,
        "s-done",
    )
    .unwrap_or_else(|refusal| panic!("{}", refusal.message()));

    assert!(
        answered["removed"]
            .as_array()
            .is_some_and(|held| held.iter().any(|id| id == "s-done")),
        "the session it was asked about is not among the ones it removed: {answered}"
    );
    assert!(
        !layout.session("s-done").is_dir(),
        "the session was reported removed and its directory is still on disk"
    );
}

#[test]
fn a_session_nobody_started_cannot_be_removed_and_says_so() {
    let home = scratch("forget-missing");
    let layout = resolute::storage::Layout::at(&home);
    let registry = resolute::daemon::registry::Registry::new(
        layout.root().to_path_buf(),
        resolute::daemon::perm::Broker::new(),
    );
    let refusal = resolute::daemon::sessionctl::forget(
        &layout,
        resolute::storage::perms::Policy::default(),
        &registry,
        "s-nothing",
    )
    .expect_err("a session that is not there cannot be removed");
    assert!(
        refusal.is_the_callers_fault(),
        "asking to remove a session nobody started is reported as the daemon's fault"
    );
    assert!(
        refusal.message().contains("s-nothing"),
        "the refusal does not name what was asked about: {}",
        refusal.message()
    );
}

#[test]
fn every_item_the_session_menu_offers_reaches_the_daemon_or_another_view() {
    let source = front_end("components/SessionMenu.tsx");
    let mut offered = Vec::new();
    let mut rest = source.as_str();
    while let Some(at) = rest.find("key: '") {
        let tail = &rest[at + "key: '".len()..];
        let Some(end) = tail.find('\'') else { break };
        offered.push(tail[..end].to_string());
        rest = &tail[end..];
    }
    assert!(
        !offered.is_empty(),
        "the menu offers nothing at all, so this measures nothing"
    );

    let handler = source
        .split_once("function act(key: string)")
        .map(|(_, tail)| {
            tail.split_once("\n  }")
                .map(|(body, _)| body)
                .unwrap_or(tail)
        })
        .expect("the menu has one handler for what an item does");
    assert!(
        !handler.contains("key: '"),
        "the search below reads the item declarations as well as the handler, so an \
         item would satisfy it by existing"
    );
    for key in &offered {
        assert!(
            handler.contains(&format!("'{key}'")),
            "the menu offers `{key}` and its handler never names it, so choosing it \
             does nothing"
        );
    }

    for asked in [
        "'end'",
        "'session.forget'",
        "'session.pin'",
        "'session.rename'",
    ] {
        assert!(
            source.contains(asked),
            "the menu never sends {asked}, so an item that says it stops or removes a \
             session does neither"
        );
    }
    assert!(
        source.contains("onViewLog"),
        "the menu offers a log nobody opens"
    );

    assert!(
        source.contains("ConfirmAction"),
        "the item that removes a session and the subagent runs beneath it sends on \
         the first click, with one word of copy and nothing said about what goes"
    );
    assert!(
        source.contains("role=\"status\""),
        "a refusal from the daemon reaches the operator only where a pointer has to \
         rest on it, so the sentence telling them what to do instead is not read"
    );
}

fn a_registry(layout: &resolute::storage::Layout) -> resolute::daemon::registry::Registry {
    resolute::daemon::registry::Registry::new(
        layout.root().to_path_buf(),
        resolute::daemon::perm::Broker::new(),
    )
}

#[test]
fn a_pin_and_a_name_are_kept_where_the_list_the_page_reads_finds_them() {
    let home = scratch("marks");
    let layout = resolute::storage::Layout::at(&home);
    a_finished_session_in(&layout, "s-marked", &home.display().to_string());
    let registry = a_registry(&layout);
    let policy = resolute::storage::perms::Policy::default();
    resolute::session::Meta { session_id: "s-marked".into(), state: resolute::session::State::Completed, project_path: home.display().to_string(), model_id: "probe/model".into(), parent_session: None, last_seq: 1, log_version: resolute::session::SESSION_LOG_VERSION, min_reader: resolute::session::SESSION_LOG_VERSION }.write(&layout, policy).unwrap();

    let pinned = resolute::daemon::sessionctl::pin(&layout, policy, &registry, "s-marked", true)
        .unwrap_or_else(|refusal| panic!("{}", refusal.message()));
    assert_eq!(pinned["pinned"], true);
    let renamed = resolute::daemon::sessionctl::rename(
        &layout,
        policy,
        &registry,
        "s-marked",
        "  Ledger\trewrite  ",
    )
    .unwrap_or_else(|refusal| panic!("{}", refusal.message()));
    assert_eq!(
        renamed["label"], "Ledger rewrite",
        "a name arrives with the whitespace and control characters an operator pasted"
    );
    assert_eq!(
        renamed["pinned"], true,
        "naming a session threw away the pin it already carried"
    );

    let listed = resolute::daemon::sessionctl::session_rows_and_unread(&layout, &registry, true).0;
    let row = listed
        .iter()
        .find(|row| row["session_id"] == "s-marked")
        .unwrap_or_else(|| {
            panic!("a session this machine holds is not on the list the page reads: {listed:?}")
        });
    assert_eq!(row["pinned"], true);
    assert_eq!(row["label"], "Ledger rewrite");
    assert!(
        resolute::daemon::sessionctl::session_rows_and_unread(&layout, &registry, false).0
            .iter()
            .all(|row| row["session_id"] != "s-marked"),
        "a session that has finished is offered as one that is running"
    );

    let held = resolute::daemon::marks::Marks::load(resolute::daemon::marks::marks_file(&layout));
    assert!(held.of("s-marked").pinned);
    assert_eq!(held.of("s-marked").label, "Ledger rewrite");
    assert_eq!(
        held.of("s-elsewhere"),
        resolute::daemon::marks::Mark::default(),
        "a session nobody marked carries somebody else's mark"
    );
}

#[test]
fn one_rule_puts_the_marks_on_the_list_the_page_reads() {
    let conn = reads::must_read(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/daemon/conn.rs"),
    );
    assert!(
        conn.contains("sessionctl::session_rows_and_unread(&layout, registry, *all)"),
        "the socket builds the session list on its own, so a session can carry a pin \
         the page is never told about"
    );
    let rail = front_end("components/Rail.tsx");
    assert!(
        rail.contains("row.pinned === true") && rail.contains("row.label"),
        "the rail reads neither the pin nor the name the daemon holds, so both are \
         saved and shown nowhere"
    );
    assert!(
        rail.contains("Number(b.pinned) - Number(a.pinned)"),
        "a pinned session sits wherever it sat before, so pinning one shows nothing"
    );
}

#[test]
fn a_session_this_machine_does_not_have_cannot_be_marked() {
    let home = scratch("marks-missing");
    let layout = resolute::storage::Layout::at(&home);
    let registry = a_registry(&layout);
    let policy = resolute::storage::perms::Policy::default();

    for refusal in [
        resolute::daemon::sessionctl::pin(&layout, policy, &registry, "s-nothing", true),
        resolute::daemon::sessionctl::rename(&layout, policy, &registry, "s-nothing", "Name"),
    ] {
        let refusal = refusal
            .expect_err("a session that is not here is refused");
        assert!(
            refusal.is_the_callers_fault(),
            "marking a session nobody started is reported as the daemon's fault"
        );
        assert!(
            refusal.message().contains("s-nothing"),
            "the refusal does not name what was asked about: {}",
            refusal.message()
        );
    }
    assert!(
        resolute::daemon::marks::Marks::load(resolute::daemon::marks::marks_file(&layout))
            .is_empty(),
        "a refused mark was written anyway"
    );
}

#[test]
fn removing_a_session_takes_the_mark_it_carried_with_it() {
    let home = scratch("marks-forget");
    let layout = resolute::storage::Layout::at(&home);
    a_finished_session(&layout, "s-gone");
    let registry = a_registry(&layout);
    let policy = resolute::storage::perms::Policy::default();

    resolute::daemon::sessionctl::pin(&layout, policy, &registry, "s-gone", true)
        .unwrap_or_else(|refusal| panic!("{}", refusal.message()));
    resolute::daemon::sessionctl::forget(&layout, policy, &registry, "s-gone")
        .unwrap_or_else(|refusal| panic!("{}", refusal.message()));

    assert!(
        resolute::daemon::marks::Marks::load(resolute::daemon::marks::marks_file(&layout))
            .is_empty(),
        "the mark outlived the session, so the next session to take that id inherits \
         a pin and a name somebody gave to something else"
    );
}

#[test]
fn a_file_a_page_sends_is_kept_with_the_session_and_answered_by_its_path() {
    let home = scratch("attach");
    let layout = resolute::storage::Layout::at(&home);
    a_finished_session(&layout, "s-holds");
    let registry = a_registry(&layout);
    let policy = resolute::storage::perms::Policy::default();

    let kept = resolute::daemon::sessionctl::keep_a_file(
        &layout,
        policy,
        &registry,
        "s-holds",
        "notes.md",
        b"what the agent is meant to read",
    )
    .unwrap_or_else(|refusal| panic!("{}", refusal.message()));

    let path = std::path::PathBuf::from(kept["path"].as_str().expect("a path"));
    assert_eq!(
        reads::must_read(&path),
        "what the agent is meant to read",
        "the file the daemon answered with is not the file that was sent"
    );
    assert!(
        path.starts_with(attachments_kept_for(&layout, "s-holds")),
        "a file sent to one session was not kept in that session's attachments in its working folder: {}",
        path.display()
    );
    assert_eq!(kept["kept_in"], "project", "a session whose working folder can take the file kept it elsewhere: {kept}");
    assert_eq!(kept["name"], "notes.md");
    assert_eq!(kept["bytes"], 31);
}

#[test]
fn a_name_a_page_sends_cannot_reach_outside_the_session_it_belongs_to() {
    for given in [
        "../../etc/passwd",
        "/etc/passwd",
        "..",
        ".",
        "a/b/c.txt",
        "..\\..\\upstairs",
        "",
        "   ",
    ] {
        let named = resolute::daemon::sessionctl::filename_of(given);
        assert!(
            !named.is_empty(),
            "`{given}` became no name at all, so the write has nowhere to go"
        );
        assert!(
            !named.contains('/') && !named.contains('\\'),
            "`{given}` became `{named}`, which names a directory to climb through"
        );
        assert!(
            named != ".." && named != ".",
            "`{given}` became `{named}`, which names the directory above"
        );
        assert_eq!(
            std::path::Path::new(&named).components().count(),
            1,
            "`{given}` became `{named}`, which is more than one path component"
        );
    }
    assert_eq!(
        resolute::daemon::sessionctl::filename_of("Report 2024.final.md"),
        "Report-2024.final.md"
    );
    assert_eq!(
        resolute::daemon::sessionctl::filename_of(&"x".repeat(400))
            .chars()
            .count(),
        resolute::daemon::sessionctl::MAX_FILENAME_CHARS
    );
}

#[test]
fn a_second_file_of_the_same_name_sits_beside_the_first_rather_than_over_it() {
    let home = scratch("attach-twice");
    let layout = resolute::storage::Layout::at(&home);
    a_finished_session(&layout, "s-twice");
    let registry = a_registry(&layout);
    let policy = resolute::storage::perms::Policy::default();

    let send = |body: &[u8]| {
        resolute::daemon::sessionctl::keep_a_file(
            &layout, policy, &registry, "s-twice", "notes.md", body,
        )
        .unwrap_or_else(|refusal| panic!("{}", refusal.message()))
    };
    let first = send(b"the first one");
    let second = send(b"the second one");

    assert_ne!(
        first["path"], second["path"],
        "the second file was written over the first"
    );
    assert_eq!(second["name"], "notes-2.md");
    assert_eq!(
        reads::must_read(&std::path::PathBuf::from(
            first["path"].as_str().expect("a path")
        )),
        "the first one",
        "the first file is gone"
    );
}

#[test]
fn a_file_past_the_ceiling_is_refused_with_the_ceiling_rather_than_written() {
    let home = scratch("attach-big");
    let layout = resolute::storage::Layout::at(&home);
    a_finished_session(&layout, "s-big");
    let registry = a_registry(&layout);
    let policy = resolute::storage::perms::Policy::default();
    let ceiling = resolute::daemon::dashboard::MAX_ATTACHMENT_BYTES;

    let refusal = resolute::daemon::sessionctl::keep_a_file(
        &layout,
        policy,
        &registry,
        "s-big",
        "big.bin",
        &vec![0u8; ceiling + 1],
    )
    .expect_err("a file past the ceiling is refused");
    assert!(refusal.is_the_callers_fault());
    assert!(
        refusal.message().contains(&ceiling.to_string()),
        "the refusal does not say how much this page carries: {}",
        refusal.message()
    );
    assert!(
        !layout
            .session("s-big")
            .join(resolute::daemon::sessionctl::ATTACHMENTS_DIR)
            .exists()
            && !attachments_kept_for(&layout, "s-big").exists(),
        "a refused file left a directory behind"
    );

    resolute::daemon::sessionctl::keep_a_file(
        &layout,
        policy,
        &registry,
        "s-big",
        "big.bin",
        &vec![0u8; ceiling],
    )
    .unwrap_or_else(|refusal| panic!("a file at the ceiling was refused: {}", refusal.message()));
}

#[test]
fn a_session_holds_no_more_attached_files_than_its_count() {
    let home = scratch("attach-count");
    let layout = resolute::storage::Layout::at(&home);
    a_finished_session(&layout, "s-count");
    let registry = a_registry(&layout);
    let policy = resolute::storage::perms::Policy::default();
    let most = resolute::daemon::sessionctl::MOST_ATTACHMENTS_IN_A_SESSION;
    for nth in 0..most {
        resolute::daemon::sessionctl::keep_a_file(&layout, policy, &registry, "s-count", &format!("note-{nth}.md"), b"x")
            .unwrap_or_else(|refusal| panic!("file {nth} of {most} was refused: {}", refusal.message()));
    }
    let refusal = resolute::daemon::sessionctl::keep_a_file(&layout, policy, &registry, "s-count", "one-more.md", b"x")
        .expect_err("a page kept adding files to a session past its count, so a Write device can fill the disk one small file at a time");
    let held = std::fs::read_dir(attachments_kept_for(&layout, "s-count")).map(Iterator::count).unwrap_or(0);
    let in_the_home = layout.session("s-count").join(resolute::daemon::sessionctl::ATTACHMENTS_DIR).exists();
    let _ = std::fs::remove_dir_all(&home);
    assert!(refusal.is_the_callers_fault());
    assert!(refusal.message().contains(&most.to_string()) && refusal.message().contains(resolute::daemon::sessionctl::WHEN_A_SESSION_HOLDS_ALL_ITS_ATTACHMENTS), "the refusal does not name the count and the manual section: {}", refusal.message());
    assert_eq!(held, most, "a refused file was written anyway, or the files are not in the working folder");
    assert!(!in_the_home, "files a page sent to a session whose working folder takes them went to the Resolute home");
}

#[test]
fn a_session_holds_no_more_attached_bytes_than_its_total() {
    let home = scratch("attach-total");
    let layout = resolute::storage::Layout::at(&home);
    a_finished_session(&layout, "s-total");
    let registry = a_registry(&layout);
    let policy = resolute::storage::perms::Policy::default();
    let ceiling = resolute::daemon::dashboard::MAX_ATTACHMENT_BYTES;
    let total = resolute::daemon::sessionctl::MOST_ATTACHMENT_BYTES_IN_A_SESSION;
    let fit = (total / ceiling as u64) as usize;
    assert!(fit < resolute::daemon::sessionctl::MOST_ATTACHMENTS_IN_A_SESSION, "the byte total is never reached before the file count, so this row measures nothing");
    let full = vec![0u8; ceiling];
    for nth in 0..fit {
        resolute::daemon::sessionctl::keep_a_file(&layout, policy, &registry, "s-total", &format!("part-{nth}.bin"), &full)
            .unwrap_or_else(|refusal| panic!("file {nth} of {fit} at the ceiling was refused: {}", refusal.message()));
    }
    let refusal = resolute::daemon::sessionctl::keep_a_file(&layout, policy, &registry, "s-total", "over.bin", &full)
        .expect_err("a page kept adding files at the ceiling past the session's byte total");
    let room = (total - fit as u64 * ceiling as u64) as usize;
    let fits = resolute::daemon::sessionctl::keep_a_file(&layout, policy, &registry, "s-total", "last.bin", &vec![0u8; room]);
    let _ = std::fs::remove_dir_all(&home);
    assert!(refusal.is_the_callers_fault());
    assert!(refusal.message().contains(&total.to_string()) && refusal.message().contains(resolute::daemon::sessionctl::WHEN_A_SESSION_HOLDS_ALL_ITS_ATTACHMENTS), "the refusal does not name the total and the manual section: {}", refusal.message());
    assert!(fits.is_ok(), "a file that brings the session exactly to its total was refused: {:?}", fits.err().map(|refusal| refusal.message().to_string()));
}

#[test]
fn the_most_a_page_may_send_fits_inside_the_body_the_server_will_read() {
    let ceiling = resolute::daemon::dashboard::MAX_ATTACHMENT_BYTES;
    let body = resolute::daemon::dashboard::MAX_BODY_BYTES;
    assert!(
        ceiling * 2 < body,
        "a file at the ceiling is sent as {} bytes of hexadecimal, and the server \
         reads at most {body}, so the largest file the daemon would accept is one \
         the server hangs up on before it arrives",
        ceiling * 2
    );
    assert!(
        ceiling * 2 + 4096 < body,
        "a file at the ceiling leaves under 4096 bytes for the session id, the name \
         and the JSON around them"
    );
}

#[test]
fn a_file_sent_with_no_session_open_is_refused_with_what_to_do_first() {
    let home = scratch("attach-nosession");
    let layout = resolute::storage::Layout::at(&home);
    let registry = a_registry(&layout);
    let refusal = resolute::daemon::sessionctl::keep_a_file(
        &layout,
        resolute::storage::perms::Policy::default(),
        &registry,
        "",
        "notes.md",
        b"anything",
    )
    .expect_err("a file belonging to no session is refused");
    assert!(
        refusal.message().to_lowercase().contains("session"),
        "the refusal says nothing about what has to be open first: {}",
        refusal.message()
    );
}

#[test]
fn the_control_that_attaches_sends_what_was_picked_and_names_it_in_the_prompt() {
    let source = front_end("components/Canvas.tsx");
    assert!(
        source.contains("'session.attach_file'"),
        "the control that attaches opens a file chooser and sends the file nowhere"
    );
    assert!(
        source.contains("hexFromBytes"),
        "the file is sent as whatever a JSON string makes of its bytes, so anything \
         that is not text arrives changed"
    );
    let handler = source
        .split_once("function attach(file: File)")
        .map(|(_, tail)| {
            tail.split_once("\n  }")
                .map(|(body, _)| body)
                .unwrap_or(tail)
        })
        .expect("one function sends a picked file");
    assert!(
        handler.contains("setText"),
        "the file is kept and its path is never put in the prompt, so the agent is \
         never told the file exists"
    );
    assert!(
        handler.contains("say("),
        "a refusal from the daemon is dropped, so a file that was not kept looks \
         like one that was"
    );
    assert!(
        source.contains("aria-label=\"Attach a file\""),
        "the control that attaches a file is unnamed, so it is a picture to anything \
         that reads the page aloud"
    );
}

#[test]
fn the_path_a_kept_file_answers_with_is_one_the_agents_own_reader_takes() {
    let home = scratch("attach-readable");
    let layout = resolute::storage::Layout::at(&home);
    a_finished_session(&layout, "s-reads");
    let registry = a_registry(&layout);
    let project = home.join("project");
    std::fs::create_dir_all(&project).expect("a project directory");

    let kept = resolute::daemon::sessionctl::keep_a_file(
        &layout,
        resolute::storage::perms::Policy::default(),
        &registry,
        "s-reads",
        "notes.md",
        b"what the agent is meant to read",
    )
    .unwrap_or_else(|refusal| panic!("{}", refusal.message()));
    let path = kept["path"].as_str().expect("a path");

    let prepared = resolute::tools::call::inspect(
        "Read",
        &serde_json::json!({ "path": path }),
        &project,
        Some(&home),
    )
    .unwrap_or_else(|err| {
        panic!(
            "the path the daemon answered with is one the agent's own reader refuses, \
             so a file an operator attached can be kept and never opened: {err:?}"
        )
    });

    assert_eq!(
        prepared
            .args
            .get("path")
            .and_then(serde_json::Value::as_str),
        Some(path),
        "the reader resolved the answered path to something else, so what it opens is \
         not what was attached"
    );
    assert!(
        std::path::Path::new(path).starts_with(attachments_kept_for(&layout, "s-reads")),
        "the attached file is not kept in the session's attachments in the folder it runs in: {path}"
    );
    assert!(
        prepared.outside_project.is_empty(),
        "a file attached to the session and kept in the folder it runs in reads as one outside it, \
         so every Read of it asks: {:?}",
        prepared.outside_project
    );
}

#[test]
fn a_session_only_on_disk_is_not_offered_as_one_the_daemon_is_holding() {
    let home = scratch("holding");
    let layout = resolute::storage::Layout::at(&home);
    a_finished_session(&layout, "s-on-disk");
    let registry = a_registry(&layout);

    let listed = resolute::daemon::sessionctl::session_rows_and_unread(&layout, &registry, true).0;
    let row = listed
        .iter()
        .find(|row| row["session_id"] == "s-on-disk")
        .unwrap_or_else(|| panic!("a session on disk is not on the list: {listed:?}"));
    assert_eq!(
        row["live"], false,
        "a session read off the disk is offered as one the daemon is holding, so the \
         page offers to stop something that is not running and hides the way to \
         remove it"
    );
    assert!(
        listed.iter().all(|row| row["live"].is_boolean()),
        "a row says nothing about whether the daemon is holding it, so the page has \
         to guess whether it is running: {listed:?}"
    );
}

#[test]
fn what_the_menu_offers_follows_whether_the_daemon_holds_the_session() {
    let source = front_end("components/Rail.tsx");

    assert!(
        source.contains("running: row.live === true"),
        "the rail decides whether a session is running from something other than the \
         answer the daemon gives, so a session the daemon is holding under any state \
         but one is offered the menu of a session that has finished"
    );

    let offered = front_end("components/SessionMenu.tsx");
    assert!(
        offered.contains("session.running"),
        "the menu chooses between stopping a session and removing it without asking \
         whether it is running"
    );
}

fn fields_of(source: &str, declaration: &str) -> Vec<String> {
    let at = source
        .find(declaration)
        .unwrap_or_else(|| panic!("`{declaration}` is the type this walk reads"));
    let rest = &source[at + declaration.len()..];
    let mut depth = 0usize;
    let mut out = Vec::new();
    for line in rest.lines() {
        let trimmed = line.trim();
        if depth == 0 && trimmed == "}" {
            break;
        }
        if depth == 0
            && let Some((name, _)) = trimmed.split_once(':')
            && !name.trim().is_empty()
        {
            out.push(name.trim().trim_end_matches('?').to_string());
        }
        depth += trimmed.matches('{').count();
        depth = depth.saturating_sub(trimmed.matches('}').count());
    }
    out
}

#[test]
fn every_field_a_session_row_declares_is_one_the_page_reads() {
    let menu = front_end("components/SessionMenu.tsx");
    let declared = fields_of(&menu, "export type Session = {");
    for needed in ["id", "label", "running", "pinned"] {
        assert!(
            declared.iter().any(|held| held == needed),
            "the row the page holds for a session does not carry `{needed}`, which the \
             rail and the menu both read: {declared:?}"
        );
    }

    let rail = front_end("components/Rail.tsx");
    let mut unread: Vec<String> = Vec::new();
    for field in &declared {
        let read = [&menu, &rail].iter().any(|source| {
            source.contains(&format!("session.{field}")) || source.contains(&format!("row.{field}"))
        });
        if !read {
            unread.push(field.clone());
        }
    }
    assert!(
        unread.is_empty(),
        "these are fields the page carries for every session and nothing reads. A \
         field kept beside the ones that decide what the menu offers is the next \
         thing somebody guesses from: {unread:?}"
    );
}

#[test]
fn control_the_walk_reads_the_fields_a_type_declares() {
    assert_eq!(
        fields_of("export type Session = {\n  said?: string\n}\n", "export type Session = {"),
        vec!["said"]
    );
    let one = "export type Session = {\n  id: string\n  running: boolean\n}\n";
    assert_eq!(
        fields_of(one, "export type Session = {"),
        vec!["id", "running"]
    );
    assert!(
        fields_of("export type Session = {\n}\n", "export type Session = {").is_empty(),
        "the walk reports a field where the type declares none, so what it reports \
         cannot be acted on"
    );

    let nested = "export type Session = {\n  id: string\n  mark: {\n    pinned: boolean\n  }\n                    label: string\n}\n";
    assert_eq!(
        fields_of(nested, "export type Session = {"),
        vec!["id", "mark", "label"],
        "a field whose type is written out in braces ends the walk, so every field \
         after it reads as one the type does not declare"
    );
}

#[test]
fn a_list_with_nothing_in_it_says_something_different_from_a_search_with_no_hit() {
    for (named, both) in [
        (
            "components/Rail.tsx",
            ["No sessions yet", "No sessions match that"],
        ),
        (
            "components/Library.tsx",
            ["No prompts yet", "No prompts match that"],
        ),
        (
            "components/NoteBrowser.tsx",
            ["No notes yet", "No notes match that"],
        ),
    ] {
        let source = front_end(named);
        for said in both {
            assert!(
                source.contains(said),
                "{named} does not say `{said}`, so an operator who has none of a thing \
                 and an operator whose search excluded every one of them read the same \
                 sentence"
            );
        }
    }

    let rail = front_end("components/Rail.tsx");
    for named in ["type: 'list'", "all: true"] {
        assert!(
            rail.contains(named),
            "the rail's empty line speaks for every session this machine has, and the \
             list it reads does not say `{named}`, so it is answering for a narrower \
             set than it describes"
        );
    }
}

#[test]
fn every_session_the_rail_lists_sits_under_the_directory_it_ran_in() {
    let home = scratch("projects");
    let layout = resolute::storage::Layout::at(&home);
    let alpha_path = home.join("project-alpha").display().to_string();
    let beta_path = home.join("project-beta").display().to_string();
    assert!(!std::path::Path::new(&alpha_path).exists());
    assert!(!std::path::Path::new(&beta_path).exists());
    a_finished_session_in(&layout, "s-alpha-one", &alpha_path);
    a_finished_session_in(&layout, "s-alpha-two", &alpha_path);
    a_finished_session_in(&layout, "s-beta-one", &beta_path);
    let registry = a_registry(&layout);

    let listed = resolute::daemon::sessionctl::session_rows_and_unread(&layout, &registry, true).0;
    let projects = resolute::daemon::sessionctl::project_rows_and_unread(&layout, &registry).0;

    let mut placed: Vec<String> = Vec::new();
    for project in &projects {
        let path = project["path"].as_str().unwrap_or_default();
        let rows = project["rows"].as_array().expect("a project's sessions");
        assert_eq!(
            project["sessions"].as_u64().unwrap_or_default() as usize,
            rows.len(),
            "a project counts a number of sessions it does not list: {project}"
        );
        for row in rows {
            assert_eq!(
                row["project"].as_str().unwrap_or_default(),
                path,
                "a session is filed under a directory it did not run in: {row}"
            );
            placed.push(row["session_id"].as_str().unwrap_or_default().to_string());
        }
    }

    let mut expected: Vec<String> = listed
        .iter()
        .filter(|row| !row["project"].as_str().unwrap_or_default().is_empty())
        .map(|row| row["session_id"].as_str().unwrap_or_default().to_string())
        .collect();
    placed.sort();
    expected.sort();
    assert_eq!(
        placed, expected,
        "the rail and the projects view disagree about which sessions this machine \
         has, so one of them is showing an operator a list the other says is wrong"
    );

    let alpha = projects
        .iter()
        .find(|project| project["path"] == alpha_path)
        .expect("the directory two sessions ran in");
    assert_eq!(alpha["sessions"], 2);
    assert_eq!(
        alpha["live"], 0,
        "a session no daemon is holding is counted as one it is"
    );
    assert_eq!(
        alpha["exists"], false,
        "a directory that is not on this machine is offered as one a session can be \
         started in, so the operator is invited to click something that can only be \
         refused"
    );

    let here = home.join("worked-in");
    std::fs::create_dir_all(&here).expect("a directory to work in");
    a_finished_session_in(&layout, "s-here", &here.display().to_string());
    let projects = resolute::daemon::sessionctl::project_rows_and_unread(&layout, &registry).0;
    let found = projects
        .iter()
        .find(|project| project["path"] == here.display().to_string())
        .expect("the directory a session ran in");
    assert_eq!(
        found["exists"], true,
        "a directory that is on this machine is reported as gone, so the operator \
         cannot start a session where their work is"
    );
}

#[test]
fn a_session_whose_log_cannot_be_read_is_named_beside_the_list_and_the_projects() {
    let home = scratch("unread-listing");
    let layout = resolute::storage::Layout::at(&home);
    a_finished_session_in(&layout, "s-read", "/tmp/alpha");
    let registry = a_registry(&layout);

    let (_, before) =
        resolute::daemon::sessionctl::session_rows_and_unread(&layout, &registry, true);
    assert!(before.is_empty(), "the control: a readable session is not called unreadable: {before:?}");

    std::fs::create_dir_all(layout.session_events("s-hidden")).expect("an unreadable log");
    let (listed, unread) =
        resolute::daemon::sessionctl::session_rows_and_unread(&layout, &registry, true);
    let (projects, project_unread) =
        resolute::daemon::sessionctl::project_rows_and_unread(&layout, &registry);
    assert!(
        listed.iter().any(|row| row["session_id"] == "s-read"),
        "the control: the readable session is still listed: {listed:?}"
    );
    assert!(
        projects.iter().any(|project| project["path"] == "/tmp/alpha"),
        "the control: the readable session's project is still listed: {projects:?}"
    );
    for (surface, named) in [("the session list", &unread), ("the projects view", &project_unread)] {
        assert!(
            named.iter().any(|entry| entry.starts_with("s-hidden (")),
            "{surface} left out a session whose log could not be read and said nothing: {named:?}"
        );
    }
    let (_, live_only) =
        resolute::daemon::sessionctl::session_rows_and_unread(&layout, &registry, false);
    assert!(
        live_only.is_empty(),
        "the list of held sessions reads no logs, so it has none it could not read: {live_only:?}"
    );
}

fn a_provider_answering(status_line: &'static str, body: &'static str) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
    let address = listener.local_addr().expect("an address");
    std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            use std::io::{Read, Write};
            let mut asked = [0u8; 4096];
            let _ = stream.read(&mut asked);
            let _ = write!(
                stream,
                "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    format!("http://{address}/v1")
}

#[test]
fn a_provider_that_is_down_is_not_told_as_the_callers_mistake() {
    let reach = |base: &str| {
        resolute::daemon::models::reach_a_provider(None, "openrouter", base, "sk-test")
            .expect_err("a failed reach answered as reached")
    };
    let down = reach(&a_provider_answering("503 Service Unavailable", "{}"));
    assert!(!down.is_the_callers_fault(), "a provider answering 503 was told as the caller's fault: {}", down.told());
    assert!(down.told().contains("HTTP 503") && down.told().contains("between here and `openrouter`"), "{}", down.told());

    let closed = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        reach(&format!("http://{address}/v1"))
    };
    assert!(!closed.is_the_callers_fault(), "a provider that did not answer was told as the caller's fault: {}", closed.told());
    assert!(closed.told().contains("did not answer"), "{}", closed.told());

    let key = reach(&a_provider_answering("401 Unauthorized", "{}"));
    assert!(key.is_the_callers_fault(), "the control failed: a refused key is not the caller's to fix: {}", key.told());
    assert!(key.told().contains("refused the key") && key.told().contains("HTTP 401"), "{}", key.told());

    let wrong = reach(&a_provider_answering("200 OK", "<html>a web page</html>"));
    assert!(wrong.told().contains("could not read its model list") && wrong.told().contains("configured endpoint"), "an answer that is not a model list does not say what was read and who checks the endpoint: {}", wrong.told());
    assert!(!wrong.is_the_callers_fault(), "an answer whose cause may be the provider's format was told as the caller's mistake: {}", wrong.told());

    let listed = resolute::daemon::models::reach_a_provider(None, "openrouter", &a_provider_answering("200 OK", "{\"data\":[{\"id\":\"a/b\"}]}"), "sk-test")
        .expect("the control failed: a provider that listed its models was refused");
    assert_eq!(listed["models"], 1);
}

#[test]
fn a_switch_whose_new_credential_cannot_be_kept_leaves_the_old_provider_in_place() {
    let home = scratch("provider-halfway");
    let layout = resolute::storage::Layout::at(&home);
    resolute::daemon::models::keep_the_choice(&layout, None, "openrouter", "", "tk-first-key")
        .unwrap_or_else(|refusal| panic!("the control failed: {}", refusal.message()));
    let before = reads::must_read(&layout.config());
    assert!(before.contains("openrouter") && before.contains("api_key"), "the control failed: no first provider with a key:\n{before}");
    std::fs::remove_file(layout.secrets()).expect("the secrets file");
    std::fs::create_dir_all(layout.secrets().join("held")).expect("a directory where the secrets file was");

    let refused = resolute::daemon::models::keep_the_choice(&layout, None, "openai", "http://127.0.0.1:1/v1", "tk-second-key");
    let after = reads::must_read(&layout.config());
    assert!(refused.is_err(), "the stimulus did not hold: a key was kept in a secrets file that is a directory");
    assert!(
        !after.lines().any(|line| line.trim() == "backend = \"openai\""),
        "a switch whose new key could not be kept pointed the session at the new provider \
         anyway, with the old provider's key still attached:\n{after}"
    );
}
