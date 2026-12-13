#[path = "common/reads.rs"]
mod reads;

#[path = "common/source.rs"]
mod source;

use resolute::daemon::settings;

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
        "settings-write-{tag}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    dir
}

#[test]
fn a_key_the_loader_would_drop_is_refused_rather_than_written() {
    let config = scratch("undeclared").join("config.toml");
    let refusal = settings::write(&config, "nothing.declares.this", "1")
        .expect_err("an undeclared key is refused");
    assert!(
        refusal.is_the_callers_fault(),
        "typing a key that does not exist is reported as the daemon's fault"
    );
    assert!(
        reads::absent_or_read(&config).is_empty(),
        "a refused write reached the configuration file"
    );
}

#[test]
fn a_credential_is_refused_with_the_place_it_belongs() {
    let config = scratch("credential").join("config.toml");
    let refusal = settings::write(&config, "model.api_key", "tk-should-not-land")
        .expect_err("a credential does not belong in the configuration file");
    assert!(
        !reads::absent_or_read(&config).contains("tk-should-not-land"),
        "a refused credential was written into the configuration anyway"
    );
    assert!(
        refusal.message().contains("secrets.toml"),
        "the refusal does not say where the credential belongs: {}",
        refusal.message()
    );
}

#[test]
fn a_value_is_written_as_the_kind_it_reads_as() {
    let config = scratch("kinds").join("config.toml");
    settings::write(&config, "display.follow_the_latest", "false").expect("a boolean");
    settings::write(&config, "display.chat_font", "Georgia").expect("a string");
    settings::write(&config, "limits.container_build_timeout_secs", "30").expect("a number");

    let written = reads::must_read(&config);
    assert!(
        written.contains("follow_the_latest = false"),
        "a boolean was written as something else: {written}"
    );
    assert!(
        written.contains("chat_font = \"Georgia\""),
        "a string was written unquoted: {written}"
    );
    assert!(
        written.contains("container_build_timeout_secs = 30"),
        "a number was written as a string: {written}"
    );
}

fn without_comments(src: &str) -> String {
    src.lines()
        .map(|line| match line.find("//") {
            Some(at) if !line[..at].contains('"') => &line[..at],
            _ => line,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn live_code_of(path: &std::path::Path) -> String {
    without_comments(&source::strip_test_blocks(&reads::must_read(path)))
}

fn the_arm_for<'a>(src: &'a str, opens: &str) -> Option<&'a str> {
    let (_, after) = src.split_once(opens)?;
    Some(after.split_once("ClientMessage::").map_or(after, |(arm, _)| arm))
}

const SHARED_WRITER: &str = "settings::write_where_it_belongs(";

#[test]
fn one_rule_decides_a_setting_and_both_callers_ask_it() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let command = live_code_of(&root.join("src/cli/config_cmd.rs"));
    let delegates = command
        .split_once("pub fn set(config_path: &Path")
        .map(|(_, tail)| tail.split_once("\n}").map(|(body, _)| body).unwrap_or(tail))
        .expect("the command line has one entry that writes a setting");
    assert!(delegates.contains("set_under("), "`set` does not hand the write to `set_under`: {delegates}");
    let writer = command
        .split_once("pub fn set_under(")
        .map(|(_, tail)| tail.split_once("\n}").map(|(body, _)| body).unwrap_or(tail))
        .expect("the command line has one function that writes a setting");
    assert!(
        writer.contains(SHARED_WRITER),
        "the command line's setting writer does not ask the shared rule, so it and the \
         dashboard can disagree about the same key"
    );
    assert!(
        !writer.contains("is_declared") && !writer.contains("is_secret_key"),
        "the command line consults the schema on its own when writing, so it and the \
         dashboard can disagree about which keys may be set"
    );
    let conn = live_code_of(&root.join("src/daemon/conn.rs"));
    let arm = the_arm_for(&conn, "ClientMessage::SettingSet {").expect("the socket has a setting.set arm");
    let settings = live_code_of(&root.join("src/daemon/settings.rs"));
    let from_the_page = settings
        .split_once("pub fn set_from_the_page(")
        .map(|(_, tail)| tail.split_once("\n}").map(|(body, _)| body).unwrap_or(tail))
        .unwrap_or_default();
    assert!(
        arm.contains(SHARED_WRITER)
            || (arm.contains("settings::set_from_the_page(") && from_the_page.contains("write_where_it_belongs(")),
        "the socket's setting.set decides for itself: {arm}"
    );
}

#[test]
fn the_shared_writer_is_found_in_the_arm_that_sets_a_setting_and_nowhere_else() {
    let decides_for_itself = "match message {\n\
        ClientMessage::SettingSet { key, value } => {\n\
            // settings::write_where_it_belongs(&layout, key, value)\n\
            let written = write_it_here(key, value);\n\
        }\n\
        ClientMessage::SecretSet { key, value } => {\n\
            super::settings::write_secret(&layout.config(), &secrets, key, value)\n\
        }\n\
    }";
    let asks = "match message {\n\
        ClientMessage::SettingSet { key, value } => {\n\
            let result = super::settings::write_where_it_belongs(&layout, &layout.config(), key, value);\n\
        }\n\
    }";
    assert!(decides_for_itself.contains("settings::write"), "the fixture: the old needle is satisfied by the other arm");
    let arm = |src: &str| the_arm_for(&without_comments(src), "ClientMessage::SettingSet {").map(|arm| arm.contains(SHARED_WRITER));
    assert_eq!(arm(decides_for_itself), Some(false), "a comment or another arm's call was taken for the setting arm's own");
    assert_eq!(arm(asks), Some(true));
}

#[test]
fn every_panel_key_has_an_accepted_storage_route() {
    let mut named: Vec<(String, String)> = Vec::new();
    for file in [
        "components/SettingsGeneral.tsx",
        "components/SettingsConfigurations.tsx",
    ] {
        let source = front_end(file);
        let mut rest = source.as_str();
        while let Some(at) = rest.find("'display.") {
            rest = read_one(rest, at, file, &mut named);
        }
        let mut rest = source.as_str();
        while let Some(at) = rest.find("'operator.") {
            rest = read_one(rest, at, file, &mut named);
        }
        let mut rest = source.as_str();
        while let Some(at) = rest.find("'stores.") {
            rest = read_one(rest, at, file, &mut named);
        }
        let mut rest = source.as_str();
        while let Some(at) = rest.find("'agent_email.") {
            rest = read_one(rest, at, file, &mut named);
        }
    }

    assert!(
        named.len() >= 20,
        "the walk read {} setting key(s) across the panels, which cannot be right",
        named.len()
    );
    for (file, key) in &named {
        assert!(
            resolute::config::schema::is_declared(key),
            "{file} writes `{key}` and the schema declares no such key, so saving it \
             reports success and the loader drops it"
        );
    }
}

fn read_one<'a>(rest: &'a str, at: usize, file: &str, out: &mut Vec<(String, String)>) -> &'a str {
    let tail = &rest[at + 1..];
    match tail.find('\'') {
        Some(end) => {
            out.push((file.to_string(), tail[..end].to_string()));
            &tail[end..]
        }
        None => "",
    }
}

#[test]
fn a_settings_panel_saves_through_the_button_that_says_save() {
    let panel = front_end("components/SettingsPanel.tsx");
    let commit = panel
        .split_once("function commit()")
        .map(|(_, tail)| {
            tail.split_once("\n  }")
                .map(|(body, _)| body)
                .unwrap_or(tail)
        })
        .expect("the panel has one handler behind the button that says Save");
    assert!(
        commit.contains("savers.current"),
        "the Save button calls nothing that writes, so a panel's fields are collected \
         and dropped"
    );
    let wiring = panel
        .split("className=\"btn btn--save\"")
        .nth(1)
        .and_then(|tail| tail.split_once("onClick={"))
        .map(|(_, tail)| tail.chars().take(40).collect::<String>())
        .expect("the button that says Save names a handler");
    assert!(
        wiring.contains("commit"),
        "the button that says Save is wired to something other than the handler that \
         writes: onClick={{{wiring}"
    );
    assert!(
        panel.contains("setFailed"),
        "a refusal from the daemon is not shown, so a save that did not happen looks \
         like one that did"
    );

    for file in [
        "components/SettingsGeneral.tsx",
        "components/SettingsConfigurations.tsx",
    ] {
        let source = front_end(file);
        assert!(
            source.contains("register(save"),
            "{file} collects fields and registers nothing to write them, so its Save \
             does nothing"
        );
        assert!(
            source.contains("readSettings"),
            "{file} opens on empty fields rather than what the daemon holds"
        );
    }
}

#[test]
fn the_time_zone_panel_offers_named_zones_and_no_offsets() {
    let panel = front_end("components/SettingsTimeZone.tsx");
    assert!(panel.contains("supportedValuesOf") && panel.contains("'timeZone'"), "the panel lists no named zones");
    assert!(panel.contains("ZONE_KEY = 'operator.time_zone'"), "the panel does not write the named zone");
    assert!(!panel.contains("UTC+05:30") && !panel.contains("const OFFSETS"), "the panel offers offsets, which are wrong half the year");
    let general = front_end("components/SettingsGeneral.tsx");
    assert!(general.contains("<TimeZoneSetting />"), "the time zone is not on the General tab");
    let configurations = front_end("components/SettingsConfigurations.tsx");
    assert!(!configurations.contains("utc_offset") && !configurations.contains("TimeZoneSetting"), "Configurations offers an offset panel");
}

fn block_of(source: &str, opened: &str) -> String {
    let (_, tail) = source
        .split_once(opened)
        .unwrap_or_else(|| panic!("the panel declares no `{opened}`"));
    tail.split_once("\n]")
        .map(|(held, _)| held.to_string())
        .unwrap_or_else(|| panic!("`{opened}` is opened and never closed"))
}

fn ids_of(block: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = block;
    while let Some(at) = rest.find("id: '") {
        let after = &rest[at + "id: '".len()..];
        let Some(end) = after.find('\'') else { break };
        out.push(after[..end].to_string());
        rest = &after[end + 1..];
    }
    out
}

fn strings_of(block: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = block;
    while let Some(at) = rest.find('\'') {
        let after = &rest[at + 1..];
        let Some(end) = after.find('\'') else { break };
        out.push(after[..end].to_string());
        rest = &after[end + 1..];
    }
    out
}

#[test]
fn the_walk_over_a_panel_list_reads_the_values_and_not_the_labels() {
    let block = block_of(
        "const PROBE: X[] = [\n  { id: 'first', label: 'First' },\n  { id: 'second', label: 'Second' },\n]\n",
        "const PROBE",
    );
    assert_eq!(ids_of(&block), vec!["first", "second"]);
    assert_eq!(
        strings_of(&block),
        vec!["first", "First", "second", "Second"],
        "the bare read drops entries, so a list it is pointed at would compare short \
         and the check above would fail for the wrong reason"
    );
    let plain = block_of("const PLAIN = [\n  'one', 'two',\n]\n", "const PLAIN");
    assert_eq!(strings_of(&plain), vec!["one", "two"]);
    assert!(
        ids_of(&plain).is_empty(),
        "a bare list of values reads as a list of object ids, so the two walks cannot \
         tell the shapes apart"
    );
}

#[test]
fn a_value_outside_the_declared_list_is_refused_rather_than_written_and_dropped() {
    let config = scratch("enum").join("config.toml");
    let refusal = settings::write(&config, "operator.utc_offset", "Pacific/Auckland")
        .expect_err("a value the loader would drop is refused");
    assert!(
        refusal.is_the_callers_fault(),
        "choosing a value that is not on the list is reported as the daemon's fault"
    );
    assert!(
        refusal.message().contains("UTC+00:00"),
        "the refusal does not say what may be typed instead: {}",
        refusal.message()
    );
    assert!(
        reads::absent_or_read(&config).is_empty(),
        "a value the loader drops was written to the configuration anyway"
    );
    settings::write(&config, "operator.utc_offset", "UTC+05:45").expect("a declared value");
    assert!(
        reads::must_read(&config).contains("UTC+05:45"),
        "a value on the list was refused as well, so the field takes nothing"
    );
}

#[test]
fn clearing_a_field_takes_the_setting_out_rather_than_writing_an_empty_one() {
    let config = scratch("cleared").join("config.toml");
    settings::write(&config, "limits.container_build_timeout_secs", "993").expect("a port");
    assert!(reads::must_read(&config).contains("container_build_timeout_secs = 993"));

    let answered = settings::write(&config, "limits.container_build_timeout_secs", "  ")
        .expect("a field an operator emptied");
    assert_eq!(answered["cleared"], true);
    assert!(
        !reads::must_read(&config).contains("container_build_timeout_secs"),
        "emptying a numeric field wrote an empty string into a key the loader reads \
         as a number, so the loader drops it and the operator is told it was saved: {}",
        reads::must_read(&config)
    );
}

#[test]
fn a_mail_credential_is_not_stored_while_there_is_no_email_agent() {
    let home = scratch("secret-set");
    let layout = resolute::storage::Layout::at(&home);
    for (key, credential) in [("agent_email.smtp_password", true), ("agent_email.smtp_server", false)] {
        let refusal = resolute::daemon::mail_config::keep_mail_field(
            &home,
            &layout.secrets(),
            key,
            "probe-mail-value",
            credential,
        )
        .err()
        .unwrap_or_else(|| panic!("`{key}` was stored with no email agent to use it"));
        assert!(
            refusal.is_the_callers_fault() && refusal.message().contains(key),
            "the refusal of `{key}` does not name it as the caller's to change: {}",
            refusal.message()
        );
    }
    for written in [layout.config(), layout.secrets(), home.join("mail.json")] {
        assert!(
            !reads::absent_or_read(&written).contains("probe-mail-value"),
            "a refused mail setting reached {}",
            written.display()
        );
    }
}

#[test]
fn a_credential_is_reported_as_stored_without_being_reported() {
    let home = scratch("secret-read");
    let project = home.join("project");
    let secrets = home.join("secrets.toml");
    std::fs::create_dir_all(project.join(".resolute")).expect("a project directory");
    std::fs::write(
        project.join(".resolute").join("config.toml"),
        format!("secrets_file = \"{}\"\n", secrets.display()),
    )
    .expect("a project configuration");

    let config_file = project.join(".resolute").join("config.toml");
    resolute::config::edit::set_secret(&config_file, &secrets, "model.api_key", "model.api_key", "probe-read-secret").unwrap();
    resolute::config::edit::set(&config_file, "operator.email", resolute::config::edit::Setting::Str("a@example.com".into())).unwrap();

    let config = resolute::config::load(&resolute::config::load::Paths {
        system_dir: home.join("no-system-config"),
        user_dir: project.join(".resolute"),
        project_dir: home.join("no-project-config"),
    })
    .expect("the configuration loads");
    assert_eq!(
        config
            .get("model.api_key")
            .and_then(|entry| entry.node.as_str()),
        Some("probe-read-secret"),
        "the loader did not resolve the stored credential, so this measures nothing"
    );

    let answered = settings::values(Some(&config), &["model.api_key".to_string(), "operator.email".to_string()]);
    let rendered = serde_json::to_string(&answered).unwrap();
    assert!(
        !rendered.contains("probe-read-secret"),
        "a password is handed to whatever asks for the settings: {rendered}"
    );
    assert_eq!(answered[0]["secret"], true);
    assert_eq!(
        answered[0]["held"], true,
        "a page cannot tell a stored password from an absent one, so it cannot say \
         which fields still need filling in"
    );
    assert_eq!(
        answered[1]["value"], "a@example.com",
        "an ordinary setting is withheld along with the credentials"
    );
    assert_eq!(answered[1]["secret"], false);
}

fn slot_for(config_text: &str, name: &str) -> (String, resolute::daemon::settings::OperatorZone) {
    let home = scratch(name);
    let project = home.join("project");
    std::fs::create_dir_all(project.join(".resolute")).expect("a project directory");
    std::fs::write(project.join(".resolute").join("config.toml"), config_text).expect("a configuration");
    let config = resolute::config::load(&resolute::config::load::Paths {
        system_dir: home.join("no-system-config"),
        user_dir: project.join(".resolute"),
        project_dir: home.join("no-project-config"),
    })
    .expect("the configuration loads");
    let zone = settings::operator_zone(Some(&config));
    let slot = resolute::context::system_slot(
        "resolute",
        &resolute::context::Environment {
            model_id: "probe/model".to_string(),
            os: "linux".to_string(),
            working_directory: project.display().to_string(),
            shell: None,
            operator: None,
            agent_name: None,
            time_zone: Some(zone.clone()),
            operator_has_an_address: settings::operator_email_is_set(&config),
            today_utc: None,
            sandbox: None,
            reachable_agents: Vec::new(),
            unavailable: Vec::new(),
        },
    );
    (slot, zone)
}

#[test]
fn the_zone_an_operator_works_in_reaches_the_agent() {
    let (slot, zone) = slot_for("[operator]\ntime_zone = \"Asia/Kolkata\"\n", "time-zone");
    assert_eq!(zone.source, settings::ZoneSource::Chosen);
    assert!(
        slot.contains("Time zone: Asia/Kolkata (the operator's time zone; UTC offset now UTC+05:30)"),
        "the zone an operator chose is not in what the agent reads, so it cannot \
         say what time it is where they are: {slot}"
    );

    let (slot, zone) = slot_for("[operator]\nutc_offset = \"UTC+05:30\"\n", "old-offset");
    assert_eq!(zone.source, settings::ZoneSource::OldOffset);
    assert!(slot.contains("Time zone: UTC+05:30 (a fixed offset") && slot.contains("does not follow daylight saving"), "{slot}");

    let (slot, zone) = slot_for("[operator]\ntime_zone = \"Europe/London\"\nutc_offset = \"UTC+05:30\"\n", "both");
    assert_eq!(zone.name, "Europe/London", "an old offset shadows the named zone chosen after it");
    assert!(!slot.contains("UTC+05:30 ("), "{slot}");

    let (_, zone) = slot_for("[operator]\ntime_zone = \"Mars/Olympus\"\n", "unknown-zone");
    assert!(matches!(zone.source, settings::ZoneSource::Machine | settings::ZoneSource::MachineUnreadable), "an unknown zone was taken as chosen");

    let (slot, zone) = slot_for("[operator]\nname = \"owner\"\n", "no-zone");
    assert!(matches!(zone.source, settings::ZoneSource::Machine | settings::ZoneSource::MachineUnreadable));
    assert!(slot.contains("Time zone: ") && slot.contains("the operator has not chosen one"), "an operator who chose no zone leaves the agent with none: {slot}");

    let source = reads::must_read(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/cli/agent.rs"),
    );
    let builder = source
        .split_once("fn environment(model_id: &str")
        .map(|(_, tail)| tail.split_once("\n}").map(|(body, _)| body).unwrap_or(tail))
        .expect("one function builds the environment a session's prefix describes");
    assert!(
        builder.contains("time_zone: Some(crate::daemon::settings::operator_zone("),
        "the environment a session starts with never reads the zone, so the field \
         is collected, saved and told to nobody"
    );
}

#[test]
fn a_named_zone_is_saved_a_made_up_one_is_refused_and_saving_one_retires_the_old_offset() {
    let config = scratch("zone-write").join("config.toml");
    std::fs::write(&config, "[operator]\nutc_offset = \"UTC+05:30\"\n").expect("an old configuration");
    let refusal = settings::write(&config, "operator.time_zone", "Mars/Olympus").expect_err("a zone that does not exist");
    assert!(refusal.is_the_callers_fault() && refusal.message().contains("America/Denver"), "{}", refusal.message());
    assert!(reads::must_read(&config).contains("utc_offset"), "a refused zone removed the old offset");
    settings::write(&config, "operator.time_zone", "America/Denver").expect("a named zone");
    let written = reads::must_read(&config);
    assert!(written.contains("time_zone = \"America/Denver\""), "{written}");
    assert!(!written.contains("utc_offset"), "the old offset stayed beside the named zone: {written}");
    settings::write(&config, "operator.time_zone", "").expect("choosing this machine's zone again is refused");
    assert!(!reads::must_read(&config).contains("time_zone"), "clearing the zone left it written");
}

#[test]
fn choosing_this_machines_zone_over_an_old_offset_retires_the_offset() {
    let config = scratch("zone-machine-over-offset").join("config.toml");
    std::fs::write(&config, "[operator]\nutc_offset = \"UTC-06:00\"\n").expect("an old configuration");
    settings::write(&config, "operator.time_zone", "").expect("choosing this machine's zone");
    let written = reads::must_read(&config);
    assert!(!written.contains("utc_offset"), "the machine zone was chosen and the old fixed offset stayed in force: {written}");
    assert!(!written.contains("time_zone"), "{written}");
}

#[test]
fn the_name_an_operator_is_called_reaches_the_agent() {
    let home = scratch("operator-name");
    let project = home.join("project");
    std::fs::create_dir_all(project.join(".resolute")).expect("a project directory");
    std::fs::write(
        project.join(".resolute").join("config.toml"),
        "[operator]\nname = \"owner\"\nagent_name = \"Spark\"\n",
    )
    .expect("a configuration");

    let config = resolute::config::load(&resolute::config::load::Paths {
        system_dir: home.join("no-system-config"),
        user_dir: project.join(".resolute"),
        project_dir: home.join("no-project-config"),
    })
    .expect("the configuration loads");
    assert_eq!(
        settings::operator_called(&config).as_deref(),
        Some("owner"),
        "the name an operator typed is not read back"
    );

    let slot = resolute::context::system_slot(
        "resolute",
        &resolute::context::Environment {
            model_id: "probe/model".to_string(),
            os: "linux".to_string(),
            working_directory: project.display().to_string(),
            shell: None,
            operator: settings::operator_called(&config),
            agent_name: settings::agent_name(&config),
            time_zone: Some(settings::operator_zone(Some(&config))),
            operator_has_an_address: settings::operator_email_is_set(&config),
            today_utc: None,
            sandbox: None,
            reachable_agents: Vec::new(),
            unavailable: Vec::new(),
        },
    );
    assert!(
        slot.contains("The operator is called owner.") && slot.contains("Your name is Spark."),
        "the agent is not told the operator's name and its own, so the fields that ask are \
         collected, saved, and read by nothing: {slot}"
    );
}

#[test]
fn the_prefix_a_session_starts_with_reads_the_configured_name() {
    let source = reads::must_read(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/cli/agent.rs"),
    );
    let builder = source
        .split_once("fn environment(model_id: &str")
        .map(|(_, tail)| tail.split_once("\n}").map(|(body, _)| body).unwrap_or(tail))
        .expect("one function builds the environment a session's prefix describes");
    assert!(
        builder.contains("operator_called"),
        "the environment a session starts with never reads the name an operator gave, \
         so the field is collected, saved and told to nobody"
    );
}

#[test]
fn an_operator_who_gave_no_name_is_not_described_to_the_agent() {
    let home = scratch("operator-anonymous");
    let project = home.join("project");
    std::fs::create_dir_all(&project).expect("a project directory");
    let config = resolute::config::load(&resolute::config::load::Paths {
        system_dir: home.join("no-system-config"),
        user_dir: project.join(".resolute"),
        project_dir: home.join("no-project-config"),
    })
    .expect("the configuration loads");
    assert_eq!(settings::operator_called(&config), None);

    let slot = resolute::context::system_slot(
        "resolute",
        &resolute::context::Environment {
            model_id: "probe/model".to_string(),
            os: "linux".to_string(),
            working_directory: project.display().to_string(),
            shell: None,
            operator: None,
            agent_name: None,
            time_zone: None,
            operator_has_an_address: false,
            today_utc: None,
            sandbox: None,
            reachable_agents: Vec::new(),
            unavailable: Vec::new(),
        },
    );
    assert!(
        !slot.contains("The operator is called"),
        "an operator who gave no name is described to the agent anyway: {slot}"
    );
}

#[test]
fn the_name_is_preferred_over_the_one_the_agent_is_told_to_use_only_when_there_is_none() {
    let home = scratch("operator-both");
    let project = home.join("project");
    std::fs::create_dir_all(project.join(".resolute")).expect("a project directory");
    std::fs::write(
        project.join(".resolute").join("config.toml"),
        "[operator]\nname = \"owner group\"\n",
    )
    .expect("a configuration with only a name");
    let config = resolute::config::load(&resolute::config::load::Paths {
        system_dir: home.join("no-system-config"),
        user_dir: project.join(".resolute"),
        project_dir: home.join("no-project-config"),
    })
    .expect("the configuration loads");
    assert_eq!(
        settings::operator_called(&config).as_deref(),
        Some("owner group"),
        "an operator who filled in only their name is described to the agent as \
         nobody"
    );

    std::fs::write(
        project.join(".resolute").join("config.toml"),
        "[operator]\nname = \"owner group\"\nagent_name = \"Spark\"\n",
    )
    .expect("a configuration with both");
    let config = resolute::config::load(&resolute::config::load::Paths {
        system_dir: home.join("no-system-config"),
        user_dir: project.join(".resolute"),
        project_dir: home.join("no-project-config"),
    })
    .expect("the configuration loads");
    assert_eq!(
        settings::operator_called(&config).as_deref(),
        Some("owner group"),
        "the agent's own name was read as the operator's"
    );
    assert_eq!(settings::agent_name(&config).as_deref(), Some("Spark"), "the agent's own name is not read");
}

#[test]
fn the_models_a_chooser_offers_are_the_models_the_daemon_has() {
    let home = scratch("models");
    let layout = resolute::storage::Layout::at(&home);
    let offered = resolute::daemon::models::installed(&layout, None);
    assert!(
        offered["models"]
            .as_array()
            .is_some_and(|held| held.is_empty()),
        "a home with no models in it offered some: {offered}"
    );
    assert_eq!(
        offered["chosen"], "",
        "a home with nothing configured reports a model as chosen"
    );
    assert!(
        offered["problems"].as_array().is_some(),
        "the chooser is told nothing about a model directory that could not be read"
    );

    let project = home.join("project");
    std::fs::create_dir_all(project.join(".resolute")).expect("a project directory");
    std::fs::write(
        project.join(".resolute").join("config.toml"),
        "[model]\nid = \"probe/model\"\n",
    )
    .expect("a configuration naming a model");
    let config = resolute::config::load(&resolute::config::load::Paths {
        system_dir: home.join("no-system-config"),
        user_dir: project.join(".resolute"),
        project_dir: home.join("no-project-config"),
    })
    .expect("the configuration loads");
    let offered = resolute::daemon::models::installed(&layout, Some(&config));
    assert_eq!(
        offered["chosen"], "probe/model",
        "the model an operator chose is not the one the chooser shows as chosen, so \
         it looks as though nothing has been chosen at all: {offered}"
    );
}

#[test]
fn choosing_a_model_records_it_where_a_new_session_reads_it() {
    let source = front_end("components/ModelSelect.tsx");
    assert!(
        source.contains(&format!("'{}'", resolute::cli::models::STARTING_MODEL_KEY)),
        "choosing a model records it nowhere a new session reads first, so the next \
         session opens on whatever was configured before"
    );
    assert!(
        !source.contains("'model.id'"),
        "the chooser rewrites the first-run model's id, leaving its backend and address \
         describing a different model"
    );
    assert!(
        resolute::config::schema::is_declared(resolute::cli::models::STARTING_MODEL_KEY),
        "the chooser writes a key the schema does not declare"
    );

    let handler = source
        .split_once("onClick={oncePick(() => {")
        .map(|(_, tail)| {
            tail.split_once("\n              })}")
                .map(|(body, _)| body)
                .unwrap_or(tail)
        })
        .expect("the chooser has a handler behind each entry");
    let recorded = handler.find("setting.set");
    let shown = handler.find("onChoose(");
    assert!(
        recorded.is_some(),
        "the chooser changes what it shows without recording the choice"
    );
    assert!(
        matches!((recorded, shown), (Some(r), Some(s)) if r < s)
            && handler[recorded.unwrap_or(0)..].contains(".then("),
        "the chooser shows a model as chosen before the daemon has kept it: {handler}"
    );
}

#[test]
fn a_message_typed_with_no_session_starts_one_in_the_folder_the_daemon_gives() {
    let canvas = front_end("components/Canvas.tsx");
    let no_session = canvas
        .split_once("if (session === null) {")
        .map(|(_, tail)| tail.split_once("\n    }\n").map(|(body, _)| body).unwrap_or(tail))
        .expect("the composer decides what a send with no session does");
    assert!(
        no_session.contains("onStartWith(body, taken)"),
        "a message typed with no session open does not start one: {no_session}"
    );
    assert!(
        no_session.contains("say(refused)"),
        "a start the daemon refused is not said in the chat window: {no_session}"
    );

    let app = front_end("App.tsx");
    let starter = app
        .split_once("function start(directory: string, task = '')")
        .map(|(_, tail)| tail.split_once("\n  }").map(|(body, _)| body).unwrap_or(tail))
        .expect("one function starts a session");
    assert!(starter.contains("'session.start'"), "the start never asks the daemon to start a session");
    assert!(starter.contains("task"), "the message typed is not handed to the session it starts");
    assert!(
        starter.contains("attach(id)"),
        "a session is started and nothing attaches to it, so the operator is left \
         looking at the screen they were on"
    );
    assert!(
        app.contains("return start('', task)"),
        "a session started from the chat window names a folder instead of the one the daemon gives a session with no project"
    );
    let rail = front_end("components/Rail.tsx");
    assert!(
        !rail.contains("new-session-directory") && !rail.contains("NewSessionChoices"),
        "New session asks for a directory or for choices"
    );
    assert!(rail.contains("onNewSession()"), "the control failed: New session does not open a blank chat");
}

#[test]
fn saved_mail_configuration_reaches_the_prefix_without_promising_delivery() {
    let home = scratch("mail-reaches");
    let project = home.join("project");
    let secrets = home.join("secrets.toml");
    std::fs::create_dir_all(project.join(".resolute")).expect("a project directory");
    let config_file = project.join(".resolute").join("config.toml");
    std::fs::write(
        &config_file,
        format!("secrets_file = \"{}\"\n", secrets.display()),
    )
    .expect("a project configuration");

    resolute::daemon::mail_config::keep_mail_field(config_file.parent().unwrap(), &secrets, "operator.email", "operator@example.com", false)
        .unwrap_or_else(|refusal| panic!("{}", refusal.message()));
    let config = resolute::config::load(&resolute::config::load::Paths {
        system_dir: home.join("no-system-config"),
        user_dir: project.join(".resolute"),
        project_dir: home.join("no-project-config"),
    })
    .expect("the configuration loads");

    let slot = resolute::context::system_slot(
        "resolute",
        &resolute::context::Environment {
            model_id: "probe/model".to_string(),
            os: "linux".to_string(),
            working_directory: project.display().to_string(),
            shell: None,
            operator: None,
            agent_name: None,
            time_zone: None,
            operator_has_an_address: settings::operator_email_is_set(&config),
            today_utc: None,
            sandbox: None,
            reachable_agents: Vec::new(),
            unavailable: Vec::new(),
        },
    );
    assert!(slot.contains("`operator.email`") && slot.contains("Nothing here sends mail"), "{slot}");
    assert!(!slot.contains("`agent_email`"), "{slot}");
    assert!(
        !slot.contains("operator@example.com") && !slot.contains("agent@example.com"),
        "an address is written into what the model is sent, so every turn carries it \
         to whoever serves the model for a capability used rarely: {slot}"
    );
    assert!(
        !slot.contains("probe-prefix-secret"),
        "the account password is in what the model is sent: {slot}"
    );

    let bare = resolute::context::system_slot(
        "resolute",
        &resolute::context::Environment {
            model_id: "probe/model".to_string(),
            os: "linux".to_string(),
            working_directory: project.display().to_string(),
            shell: None,
            operator: None,
            agent_name: None,
            time_zone: None,
            operator_has_an_address: false,
            today_utc: None,
            sandbox: None,
            reachable_agents: Vec::new(),
            unavailable: Vec::new(),
        },
    );
    for absent in ["`operator.email`", "`agent_email`", "mail account"] {
        assert!(
            !bare.contains(absent),
            "an operator who configured no address and no mail account is told about \
             `{absent}` anyway, so a session that has neither carries the copy for \
             both: {bare}"
        );
    }

    let builder = reads::must_read(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/cli/agent.rs"),
    );
    let environment = builder
        .split_once("fn environment(model_id: &str")
        .map(|(_, tail)| tail.split_once("\n}").map(|(body, _)| body).unwrap_or(tail))
        .expect("one function builds the environment a session's prefix describes");
    {
        let reader = "operator_email_is_set";
        assert!(
            environment.contains(reader),
            "the environment a session starts with never reads `{reader}`, so the \
             field is collected, saved and told to nobody"
        );
    }
}

fn anything_here_opens_a_mail_connection() -> Vec<String> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_sources(&root, &mut files);
    assert!(
        files.len() > 100,
        "the walk read {} source file(s), so a mail client would go unread",
        files.len()
    );
    let mut found = Vec::new();
    for path in files {
        let text = reads::must_read(&path).to_lowercase().replace("\"sendemail.smtpserver\"", "").replace("\"imap.\", \"pop3.\", \"smtp.\"", "");
        for opener in ["smtp", "imap", "pop3"] {
            if text.contains(opener) {
                found.push(format!("{}: {opener}", path.display()));
            }
        }
    }
    found
}

fn rust_sources(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in reads::absent_or_list(dir) {
        let path = entry.path();
        if path.is_dir() {
            rust_sources(&path, out);
        } else if path.extension().is_some_and(|held| held == "rs")
            && !path.ends_with("config/schema.rs")
        {
            out.push(path);
        }
    }
}

#[test]
fn the_mail_panel_says_this_build_has_no_email_agent() {
    let opens = anything_here_opens_a_mail_connection();
    let said = "Resolute has no email agent";
    let panel = front_end("components/SettingsConfigurations.tsx");
    let bundle = reads::must_read(
        &repository_root().join("crates/resolute/assets/dashboard/assets/index.js"),
    );
    assert_eq!(
        panel.contains(said),
        bundle.contains(said),
        "the source and the bundle an operator renders disagree about whether the \
         panel says it, so this holds a sentence nobody sees"
    );
    let says_it_does_not = panel.contains(said) && bundle.contains(said);

    if opens.is_empty() {
        assert!(
            says_it_does_not,
            "nothing in this build opens a connection to a mail server and the mail \
             panel does not say so, so an operator looks for a facility that is not here"
        );
        return;
    }

    assert!(
        !says_it_does_not,
        "this build reaches a mail server at {opens:?} and the panel still tells an \
         operator it does not send mail, so the copy outlived the thing it described"
    );
}

fn front_end_components() -> Vec<(String, String)> {
    let dir = repository_root().join("dashboard").join("src");
    let mut out = Vec::new();
    let mut walk = vec![dir];
    while let Some(here) = walk.pop() {
        for entry in reads::absent_or_list(&here) {
            let path = entry.path();
            if path.is_dir() {
                walk.push(path);
                continue;
            }
            if path.extension().is_none_or(|e| e != "tsx") {
                continue;
            }
            let named = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("?")
                .to_string();
            out.push((named, reads::must_read(&path)));
        }
    }
    out.sort();
    out
}

fn components_of(source: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in source.lines() {
        let opened = line
            .strip_prefix("export default function ")
            .or_else(|| line.strip_prefix("export function "))
            .or_else(|| line.strip_prefix("function "));
        match opened {
            Some(rest) => {
                let named: String = rest
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .collect();
                out.push((named, String::new()));
            }
            None => {
                if let Some(last) = out.last_mut() {
                    last.1.push_str(line);
                    last.1.push('\n');
                }
                if line == "}" {
                    out.push((String::new(), String::new()));
                }
            }
        }
    }
    out
}

fn holds_its_saver_back(body: &str) -> bool {
    body.contains("register(") && body.contains("loaded")
}

#[test]
fn a_panel_that_holds_its_saver_back_until_a_read_lands_says_so_when_the_read_fails() {
    let files = front_end_components();
    assert!(
        files.len() >= 20,
        "only {} component file(s) were read, so this walk sees almost nothing",
        files.len()
    );

    let mut held = 0usize;
    let mut silent = Vec::new();
    for (named, source) in &files {
        for (component, body) in components_of(source) {
            if !holds_its_saver_back(&body) {
                continue;
            }
            held += 1;
            if !body.contains("<CouldNotRead") {
                silent.push(format!("{named}: {component}"));
            }
        }
    }
    assert!(
        held >= 4,
        "only {held} component(s) hold a saver back until a read lands, so this \
         walk is aimed at almost nothing"
    );
    assert!(
        silent.is_empty(),
        "a panel that registers its saver only once its read has landed writes \
         nothing when the read fails, and Save reports success over the fields it \
         dropped. These hold the saver back and tell the operator nothing:\n  {}",
        silent.join("\n  ")
    );
}

#[test]
fn control_a_panel_that_holds_its_saver_back_in_silence_is_reported() {
    let source = "import { CouldNotRead } from './CouldNotRead'\n\
                  function Silent() {\n\
                  \x20 useEffect(() => {\n\
                  \x20   if (!loaded) return\n\
                  \x20   return register(save)\n\
                  \x20 }, [loaded])\n\
                  }\n\
                  function Speaking() {\n\
                  \x20 useEffect(() => {\n\
                  \x20   if (!loaded) return\n\
                  \x20   return register(save)\n\
                  \x20 }, [loaded])\n\
                  \x20 return <CouldNotRead why={couldNotRead} />\n\
                  }\n\
                  function Unconditional() {\n\
                  \x20 useEffect(() => register(save), [save])\n\
                  }\n";
    let named = |source: &str| -> Vec<(String, String)> {
        components_of(source)
            .into_iter()
            .filter(|(name, _)| !name.is_empty())
            .collect()
    };
    let components = named(source);
    assert_eq!(
        components.len(),
        3,
        "the split found {} component(s): {:?}",
        components.len(),
        components.iter().map(|(name, _)| name).collect::<Vec<_>>()
    );
    let silent = |source: &str| -> Vec<String> {
        named(source)
            .into_iter()
            .filter(|(_, body)| holds_its_saver_back(body) && !body.contains("<CouldNotRead"))
            .map(|(name, _)| name)
            .collect()
    };
    assert_eq!(
        silent(source),
        vec!["Silent".to_string()],
        "the walk reports {:?}, so it either misses a panel that says nothing or \
         reports one that speaks",
        silent(source)
    );

    let masked = "function Silent() {\n\
                  \x20 useEffect(() => {\n\
                  \x20   if (!loaded) return\n\
                  \x20   return register(save)\n\
                  \x20 }, [loaded])\n\
                  }\n\
                  const NOTICE = <CouldNotRead why={''} />\n";
    assert_eq!(
        silent(masked),
        vec!["Silent".to_string()],
        "a mention below a component was read as part of it, so anything written \
         after a silent panel excuses it"
    );
}

#[test]
fn a_value_the_daemon_refuses_costs_its_own_key_and_says_which_ones_landed() {
    let source = front_end("components/SettingsFields.ts");
    let writer = source
        .split_once("export async function writeSettings(")
        .map(|(_, tail)| {
            tail.split_once("\n}\n")
                .map(|(body, _)| body)
                .unwrap_or(tail)
        })
        .expect("one function writes the plain settings a panel holds");

    assert!(
        writer.contains("try {") && writer.contains("catch"),
        "the write loop lets the first refusal end it, so every key after the one \
         the daemon refused is never sent and the operator is told only that a save \
         failed"
    );
    assert!(
        writer.contains("refused") && writer.contains("kept"),
        "the write loop does not separate what the daemon refused from what it \
         stored, so an operator cannot tell which fields are on disk"
    );
    assert!(
        writer.contains("throw new Error("),
        "the write loop swallows a refusal, so Save reports success over a value \
         the daemon would not take"
    );

    for (named, applies) in [
        ("App.tsx", "'--chat-font'"),
        ("components/SettingsConfigurations.tsx", "'--chat-font'"),
    ] {
        let source = front_end(named);
        let at = source
            .find(applies)
            .unwrap_or_else(|| panic!("{named} does not apply the conversation font"));
        let statement = &source[at..source.len().min(at + 200)];
        assert!(
            statement.contains(':') || statement.contains('?'),
            "{named} applies the conversation font only from its own list, so a \
             font the daemon holds that this browser does not offer is drawn as \
             something else: {statement}"
        );
    }

    let harness = front_end("components/SettingsPanel.tsx");
    assert!(
        harness.contains("Promise.allSettled("),
        "the harness stops at the first panel that refuses, so the reasons the \
         others gave never reach the operator"
    );
    assert!(
        harness.contains("refused.length === 0") && harness.contains("refused.join("),
        "the harness does not gather every reason it was given, so a save that \
         several panels refused reports one of them"
    );

    let panel = front_end("components/SettingsConfigurations.tsx");
    let mut sanitizing = Vec::new();
    for (at, _) in panel.match_indices("label=\"Port\"") {
        let field = &panel[at..panel.len().min(at + 300)];
        let closed = field.find("/>").unwrap_or(field.len());
        if field[..closed].contains("type=\"number\"") {
            sanitizing.push(panel[..at].lines().count());
        }
    }
    assert!(
        sanitizing.is_empty(),
        "a port field that declares itself numeric hands back an empty string for \
         input the browser cannot parse, and an empty value takes the setting out \
         rather than being refused, so a fumbled keystroke deletes a stored port \
         and the save reports success: SettingsConfigurations.tsx lines \
         {sanitizing:?}"
    );
}

#[test]
fn a_display_choice_the_daemon_would_not_keep_is_not_reported_as_kept() {
    let app = front_end("App.tsx");
    let at = app
        .find("'display.theme': next")
        .expect("the page keeps the theme the operator chose");
    let statement = &app[at..app.len().min(at + 400)];
    let kept = statement.find(".then(");
    let shown = statement.find("setTheme(next)");
    assert!(
        matches!((kept, shown), (Some(k), Some(s)) if k < s),
        "the page shows the theme the operator chose before the daemon has kept it, \
         so a refused change looks kept until the page is reloaded: {statement}"
    );
    assert!(
        !statement.contains("catch(() => undefined)"),
        "the page throws away whether the theme was kept, so an operator sees the \
         theme they chose until they reload and then finds the one the daemon still \
         holds, with nothing having said why"
    );
    assert!(
        statement.contains("setThemeUnkept("),
        "the page has nowhere to put the reason the theme was not kept"
    );

    let rail = front_end("components/Rail.tsx");
    assert!(
        rail.contains("themeUnkept"),
        "the reason the theme was not kept reaches no control the operator can see"
    );
    assert!(
        rail.contains("The theme was not changed: {themeUnkept}"),
        "the control that changes the theme does not say the daemon would not keep \
         the change"
    );
}

#[test]
fn a_key_declared_as_text_keeps_a_value_that_reads_as_a_number() {
    let config = scratch("text").join("config.toml");
    settings::write(&config, "schedule.reminder_destination", "12345")
        .expect("a chat named by its number is written to a key that takes text");
    let written = reads::absent_or_read(&config);
    assert!(
        written.contains("reminder_destination = \"12345\""),
        "a chat named by its number was written as a bare number, which the loader \
         reads as the wrong type: {written}"
    );

    let mut text_keys = Vec::new();
    keys_taking_text(resolute::config::schema::ROOT, "", &mut text_keys);
    assert!(
        text_keys.len() > 20,
        "the walk found {} key(s) that take text, so it is reading less than the \
         schema declares",
        text_keys.len()
    );
    let mut numeric: Vec<String> = Vec::new();
    for key in &text_keys {
        if !matches!(
            settings::setting_for(key, "12345"),
            resolute::config::edit::Setting::Str(_)
        ) {
            numeric.push(key.clone());
        }
    }
    assert!(
        numeric.is_empty(),
        "these keys take text and a value that reads as a number is written as one, \
         so the loader calls the file fatal on the next start: {numeric:?}"
    );
}

fn keys_taking_text(
    fields: &'static [resolute::config::schema::Field],
    prefix: &str,
    out: &mut Vec<String>,
) {
    use resolute::config::schema::Ty;
    for field in fields {
        let dotted = match prefix.is_empty() {
            true => field.key.to_string(),
            false => format!("{prefix}.{}", field.key),
        };
        match &field.ty {
            Ty::Table(inner) => keys_taking_text(inner, &dotted, out),
            Ty::Str | Ty::Enum(_) => out.push(dotted),
            _ => {}
        }
    }
}

#[test]
fn a_value_outside_the_list_a_key_offers_is_refused_rather_than_written() {
    let config = scratch("outside").join("config.toml");
    let refusal = settings::write(&config, "schedule.reminder_delivery", "banana")
        .expect_err("a delivery nothing performs is refused");
    assert!(
        refusal.is_the_callers_fault(),
        "choosing a value outside the list is reported as the daemon's fault"
    );
    assert!(
        reads::absent_or_read(&config).is_empty(),
        "a delivery nothing performs reached the configuration file"
    );
    settings::write(&config, "schedule.reminder_delivery", "telegram")
        .expect("a delivery the schema takes is written");
}
