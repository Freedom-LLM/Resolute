pub static DECIDES_A_CONTROL: &[(&str, &str)] = &[
    ("sandbox", "whether a tool runs confined at all"),
    ("rebel", "which irreversible commands may be run without being refused"),
    ("network", "the hosts a tool may reach"),
    ("plugins", "whether a plugin runs confined, and which plugins run"),
    ("hooks", "which commands run on their own at an event"),
    ("grants", "which calls are permitted without being put to the operator"),
    ("secrets", "which values are taken out of what is written down"),
    ("file_permissions", "how closely what this machine writes is held"),
    (
        "mcp",
        "which MCP servers this machine runs, and the trust level that decides what the \
         operator is asked about",
    ),
    ("mcp_server", "whether this machine listens for MCP clients, and where"),
    ("bash_allowlist", "which commands run with no classifier and no question"),
    ("allowed_tools", "which tools the model is given"),
    ("disallowed_tools", "which tools are kept from the model"),
    ("platforms.allowed_user_ids", "who on a chat platform may drive an agent"),
    ("platforms.allowed_chat_ids", "which chats on a chat platform may drive an agent"),
    ("platforms.allow_permission_prompts", "whether someone on a chat platform may answer a permission question"),
    ("platforms.owner_chat_approvals", "whether the operator's paired private chat may approve the agent's actions"),
    ("dashboard.bind", "the address the page listens on"),
    ("dashboard.port", "the port the page listens on"),
    ("redaction", "which values are left in what is written down"),
];

pub fn decides_a_control(key: &str) -> Option<&'static str> {
    DECIDES_A_CONTROL
        .iter()
        .find(|(named, _)| key == *named || key.starts_with(&format!("{named}.")))
        .map(|(_, why)| *why)
}

pub fn kept_at(layout: &crate::storage::Layout) -> std::path::PathBuf {
    layout.root().join("security-changes.jsonl")
}

#[must_use]
fn keep(layout: &crate::storage::Layout, mut row: serde_json::Map<String, serde_json::Value>) -> Option<String> {
    let path = kept_at(layout);
    for value in row.values_mut() {
        if let Some(text) = value.as_str() {
            *value = serde_json::Value::from(crate::sandbox::redaction::for_the_daemon_log(text));
        }
    }
    row.insert("ts".into(), serde_json::Value::from(crate::events::clock::now_iso8601()));
    let guard = crate::storage::lock::exclusive(&path);
    let written = match guard.was_taken() {
        true => crate::storage::atomic::append_line(&path, &serde_json::Value::Object(row).to_string(), crate::storage::perms::Policy::default()),
        false => Err(std::io::Error::new(std::io::ErrorKind::WouldBlock, "the record is held by another writer. The operator should wait for that writer to finish and retry")),
    };
    let why = written.err()?;
    let said = format!("this change to a security control could not be added to the kept record at {} ({why}), so only the daemon log, which is deleted on its retention schedule, holds it. The operator must repair the kept record file and its parent directory permissions and repeat the change to preserve it", path.display());
    crate::daemon::log::note(layout, &said);
    Some(format!("The change is in force, but {said}."))
}

pub fn tell_whoever_acted_if_unkept(unkept: Option<String>) {
    if let Some(said) = unkept {
        crate::output::tell_whoever_acted(&said);
    }
}

#[must_use]
pub fn note_a_setting(layout: &crate::storage::Layout, key: &str, said: &str) -> Option<String> {
    let why = decides_a_control(key)?;
    crate::daemon::log::note(
        layout,
        &format!("`{key}` {said}, and it decides {why}"),
    );
    let mut row = serde_json::Map::new();
    row.insert("key".into(), serde_json::Value::from(key));
    row.insert("said".into(), serde_json::Value::from(said));
    row.insert("decides".into(), serde_json::Value::from(why));
    keep(layout, row)
}

#[must_use]
pub fn note_a_spending_override(layout: &crate::storage::Layout, agent: &str, amount: f64, day: &str, month: &str) -> Option<String> {
    crate::daemon::log::note(
        layout,
        &format!("`{agent}` was granted a spending override of ${amount:.2} for the day {day} and the month {month}, and it decides how much that agent may spend"),
    );
    let mut row = serde_json::Map::new();
    row.insert("agent".into(), serde_json::Value::from(agent));
    row.insert("amount".into(), serde_json::Value::from(amount));
    row.insert("day".into(), serde_json::Value::from(day));
    row.insert("month".into(), serde_json::Value::from(month));
    row.insert("decides".into(), serde_json::Value::from("how much that agent may spend"));
    keep(layout, row)
}

pub fn value_as_logged(layout: &crate::storage::Layout, key: &str, raw: &str) -> Option<String> {
    let leaf = key.rsplit('.').next().unwrap_or(key);
    if crate::config::is_a_secret(key, leaf) {
        return None;
    }
    let config = crate::config::load_for_the_daemon(layout.root()).ok()?;
    Some(crate::sandbox::redaction::from_config(Some(&config)).redact(raw).0)
}

#[must_use]
pub fn note_a_signing_key(layout: &crate::storage::Layout, name: &str, said: &str) -> Option<String> {
    crate::daemon::log::note(
        layout,
        &format!(
            "publisher key `{name}` was {said}. A package a known key signs installs \
             without the question an unsigned one is put behind"
        ),
    );
    let mut row = serde_json::Map::new();
    row.insert("publisher_key".into(), serde_json::Value::from(name));
    row.insert("said".into(), serde_json::Value::from(said));
    keep(layout, row)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_credential_in_a_control_change_does_not_reach_the_kept_record() {
        let dir = crate::storage::scratch::root().join(format!("trust-redacted-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = crate::storage::Layout::at(&dir);
        assert_eq!(note_a_setting(&layout, "network.egress_allowlist", "was set to `api.example.com token=planted0kept0value0042`"), None);
        let kept = std::fs::read_to_string(kept_at(&layout)).expect("the kept record");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(kept.contains("api.example.com"), "the control failed: the change was not kept: {kept}");
        assert!(!kept.contains("planted0kept0value0042"), "a credential reached the kept record as it came: {kept}");
    }

    #[test]
    fn a_change_to_a_control_is_kept_where_log_retention_does_not_reach() {
        let dir = crate::storage::scratch::root().join(format!("trust-kept-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = crate::storage::Layout::at(&dir);
        assert_eq!(note_a_setting(&layout, "sandbox", "was set to `off`"), None);
        assert_eq!(note_a_setting(&layout, "display.code_theme", "was set to `dark`"), None);
        assert_eq!(note_a_signing_key(&layout, "acme", "added"), None);
        let kept = std::fs::read_to_string(kept_at(&layout)).expect("the kept record");
        let rows: Vec<serde_json::Value> = kept.lines().filter_map(|line| serde_json::from_str(line).ok()).collect();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(rows.len(), 2, "the kept record is not one line per control change: {kept}");
        assert_eq!(rows[0]["key"], "sandbox");
        assert!(rows[0]["said"].as_str().is_some_and(|said| said.contains("`off`")) && rows[0]["ts"].is_string(), "{}", rows[0]);
        assert_eq!(rows[1]["publisher_key"], "acme");
        assert_eq!(rows[1]["said"], "added");
        assert!(!kept.contains("code_theme"), "a setting that decides no control was kept: {kept}");
        assert!(kept_at(&layout) != layout.daemon_log() && kept_at(&layout).parent() == Some(layout.root()), "the kept record is not its own file at the data root: {}", kept_at(&layout).display());
    }

    #[test]
    #[ignore = "run in a child process by a_change_the_kept_record_cannot_take_is_told_to_the_operator"]
    fn change_a_control_with_the_kept_record_as_given() {
        let dir = std::path::PathBuf::from(std::env::var("TRUST_RECORD_ROOT").unwrap());
        tell_whoever_acted_if_unkept(note_a_setting(&crate::storage::Layout::at(&dir), "sandbox", "was set to `off`"));
    }

    #[test]
    fn a_change_the_kept_record_cannot_take_is_told_to_the_operator() {
        let changed = |tag: &str, unwritable: bool| {
            let dir = crate::storage::scratch::root().join(format!("trust-unkept-{tag}-{}-{:?}", std::process::id(), std::thread::current().id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            if unwritable { std::fs::create_dir_all(kept_at(&crate::storage::Layout::at(&dir))).unwrap(); }
            let done = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "security::trust_log::tests::change_a_control_with_the_kept_record_as_given", "--ignored", "--nocapture"])
                .env("TRUST_RECORD_ROOT", &dir).output().unwrap();
            let kept = std::fs::read_to_string(kept_at(&crate::storage::Layout::at(&dir))).ok();
            let _ = std::fs::remove_dir_all(&dir);
            (done.status.success(), String::from_utf8_lossy(&done.stderr).to_string(), kept)
        };
        let (ran, told, _) = changed("unwritable", true);
        let (control_ran, control_told, control_kept) = changed("writable", false);
        assert!(ran && control_ran, "the child change did not run: {told} {control_told}");
        assert!(control_kept.is_some_and(|kept| kept.contains("sandbox")) && !control_told.contains("kept record"), "the control failed: a writable record did not take the change, or the operator was told it did not: {control_told}");
        assert!(told.contains("The change is in force") && told.contains("could not be added to the kept record"), "a security change the kept record could not take was not told to the operator: {told}");
    }

    #[test]
    fn the_keys_that_decide_a_control_are_recognized_whole_and_by_table() {
        assert!(decides_a_control("sandbox").is_some());
        assert!(decides_a_control("network.egress_allowlist").is_some());
        assert!(decides_a_control("plugins.confinement.ledger").is_some());
        assert!(decides_a_control("hooks.custom.watcher.command").is_some());
    }

    #[test]
    fn a_change_to_what_an_mcp_server_may_do_is_written_up() {
        for key in ["mcp.servers.notes.trust_level", "mcp.servers.notes.command", "mcp_server.transports", "mcp_server.port"] {
            assert!(decides_a_control(key).is_some(), "a change to `{key}` is not noted as a control change");
        }
        assert!(decides_a_control("mcp_serverless").is_none(), "the control failed");
    }

    #[test]
    fn a_setting_that_lets_something_happen_without_asking_is_written_up() {
        let unrecorded: Vec<&str> = ["bash_allowlist.commands", "allowed_tools", "disallowed_tools", "platforms.allowed_user_ids", "platforms.allowed_chat_ids", "platforms.allow_permission_prompts", "platforms.owner_chat_approvals", "dashboard.bind", "dashboard.port", "redaction.allow"]
            .into_iter()
            .filter(|key| decides_a_control(key).is_none())
            .collect();
        assert!(unrecorded.is_empty(), "these settings change what runs or who may ask without a line in the kept record: {unrecorded:?}");
        for key in ["platforms.session_resume_timeout_hours", "dashboard.enabled", "bash_allowlisted", "allowed_toolsets"] {
            assert!(decides_a_control(key).is_none(), "the control failed: `{key}` was written up");
        }
    }

    #[test]
    fn a_key_that_decides_nothing_about_a_control_is_not_written_up() {
        assert!(decides_a_control("display.code_theme").is_none());
        assert!(decides_a_control("daemon.log_level").is_none());
        assert!(decides_a_control("sandboxing_elsewhere").is_none());
        assert!(decides_a_control("networking").is_none());
    }

    #[test]
    fn every_row_says_what_the_key_decides() {
        for (key, why) in DECIDES_A_CONTROL {
            assert!(!key.is_empty());
            assert!(
                why.len() > 12,
                "`{key}` is written up without saying what it decides"
            );
        }
    }
}

#[cfg(test)]
mod value_tests {
    #[test]
    fn a_secret_has_no_value_the_log_may_show_and_another_value_is_redacted() {
        let root = crate::storage::scratch::root().join(format!("trust-log-value-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("config.toml"), "[model]\napi_key = \"held0back0kq7Zp2Vx9Lm4Rt8\"\n").unwrap();
        let layout = crate::storage::Layout::at(&root);
        let secret = super::value_as_logged(&layout, "mcp.servers.probe.auth_token", "fresh0token0Yq3Wd8Hn5Ks1");
        let plain = super::value_as_logged(&layout, "mcp_server.unix_socket", "/run/held0back0kq7Zp2Vx9Lm4Rt8.sock");
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(secret, None, "a secret's value is offered to the log");
        let plain = plain.expect("the control failed: an ordinary value has nothing the log may show");
        assert!(plain.starts_with("/run/") && !plain.contains("held0back0kq7Zp2Vx9Lm4Rt8"), "{plain}");
    }
}

#[cfg(test)]
mod fallback_gate {
    #[test]
    fn broken_log_policy_withholds_setting_values() {
        let root = crate::storage::scratch::root().join(format!("trust-policy-failure-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("config.toml"), "sandbox = [\n").unwrap();
        let shown = super::value_as_logged(&crate::storage::Layout::at(&root), "mcp_server.unix_socket", "private-project-phrase");
        std::fs::remove_dir_all(root).unwrap();
        assert!(shown.is_none(), "an unreadable policy disclosed {shown:?}");
    }
}
