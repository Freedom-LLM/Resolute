use crate::cli::Exit;
use crate::config::value::{Node, Scalar};

use std::path::Path;
use std::process::ExitCode;

pub const USAGE: &str = "usage: resolute config show [--secrets] | defaults | check\n\
     \x20      resolute config get <key>\n\
     \x20      resolute config set <key> <value>\n\
     \x20      resolute config unset <key>";

pub fn get(key: &str) -> ExitCode {
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let config = match crate::config::load_for_cwd(&cwd) {
        Ok(config) => config,
        Err(_) => {
            return Exit::Config.into();
        }
    };
    let Some(entry) = config.get(key) else {
        if crate::config::schema::is_declared(key) {
            println!("`{key}` is not set. Default: resolute config defaults");
            return Exit::Success.into();
        }
        eprintln!(
            "`{key}` is not a configuration key. Keys: resolute config defaults"
        );
        return Exit::Config.into();
    };
    let leaf = key.rsplit('.').next().unwrap_or(key);
    if crate::config::is_a_secret(key, leaf) || entry.reference.is_some() {
        if let Some(named) = &entry.reference {
            let holds = match entry.node.as_str().is_some_and(str::is_empty) {
                true => {
                    "Resolves to empty. Why: resolute config show"
                }
                false => {
                    "Value not printed; change it where the reference points."
                }
            };
            println!("{key} = {}\n  Reference. {holds}", crate::config::shown_reference(&entry.node, named));
            return Exit::Success.into();
        }
        if entry.node.as_str().is_some_and(str::is_empty) {
            println!(
                "{key} = <empty> (a `secrets:` reference to nothing, or an unset `${{VAR}}`). Why: resolute config show"
            );
            return Exit::Success.into();
        }
        println!("{key} = <configured, value hidden>");
        return Exit::Success.into();
    }
    match &entry.node {
        Node::Table(_) => {
            eprintln!(
                "`{key}` is a section, not a value. Show all: resolute config show"
            );
            Exit::General.into()
        }
        node => {
            println!("{}", crate::sandbox::redaction::from_config(Some(&config)).redact(&render(node, std::io::IsTerminal::is_terminal(&std::io::stdout()))).0);
            Exit::Success.into()
        }
    }
}

fn what_is_in_force_here(key: &str, written: &Path) -> String {
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let Ok(config) = crate::config::load_for_cwd(&cwd) else {
        return "In force here: unknown (configuration does not load). Why: resolute config check"
            .to_string();
    };
    let Some(entry) = config.get(key) else {
        return "In force here: built-in default.".to_string();
    };
    let from = match &entry.origin.file {
        Some(file) if file == written => return String::new(),
        Some(file) => format!("{} at {}", entry.origin.describe(), file.display()),
        None => entry.origin.describe(),
    };
    let leaf = key.rsplit('.').next().unwrap_or(key);
    let value = match crate::config::is_a_secret(key, leaf) {
        true => "a hidden value".to_string(),
        false if entry.reference.is_some() => "a hidden referenced value".to_string(),
        false => format!("`{}`", crate::sandbox::redaction::from_config(Some(&config)).redact(&render(&entry.node, true)).0),
    };
    format!("In force here: {value}, from the {from}.")
}

fn render(node: &Node, read_by_a_person: bool) -> String {
    match node {
        Node::Scalar(Scalar::String(text)) if read_by_a_person => shown_to_a_person(text),
        Node::Scalar(Scalar::String(text)) => text.clone(),
        Node::Scalar(Scalar::Integer(n)) => n.to_string(),
        Node::Scalar(Scalar::Float(n)) => n.to_string(),
        Node::Scalar(Scalar::Boolean(b)) => b.to_string(),
        Node::Scalar(Scalar::Datetime(text)) => text.clone(),
        Node::Array(items) => items.iter().map(|item| render(item, read_by_a_person)).collect::<Vec<_>>().join(", "),
        Node::Table(_) => String::new(),
    }
}

pub fn clear_key_under(
    config_path: &Path,
    key: &str,
    layout: Option<&crate::storage::Layout>,
) -> ExitCode {
    let retired = key == crate::config::RETIRED_MAIL_TABLE;
    if crate::daemon::settings::a_backup_setting(key) {
        eprintln!("{}", crate::daemon::settings::BACKUP_SETTINGS_NEED_THE_PASSWORD);
        return Exit::Config.into();
    }
    if !crate::config::schema::is_declared(key) && !retired {
        return match crate::config::edit::the_file_holds_the_key(config_path, key) {
            Ok(true) => match crate::config::edit::unset(config_path, key) {
                Ok(()) => {
                    println!("{key} is not a key this build reads; removed it from {}.", config_path.display());
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("{err}");
                    Exit::Config.into()
                }
            },
            Ok(false) => {
                eprintln!("`{key}` is not a configuration key; nothing removed. Keys: resolute config defaults");
                Exit::Config.into()
            }
            Err(err) => {
                eprintln!("{err}");
                Exit::Config.into()
            }
        };
    }
    let fallback = crate::storage::Layout::at(config_path.parent().unwrap_or_else(|| Path::new(".")));
    let target = layout.unwrap_or(&fallback);
    let mail = crate::daemon::mail_config::accepts_mail_field(key);
    let result = if mail {
        crate::daemon::settings::write_where_it_belongs(target, config_path, key, "")
            .map(|answer| {
                std::path::PathBuf::from(
                    answer["written_to"].as_str().unwrap_or_default().to_string(),
                )
            })
            .map_err(|refusal| refusal.message().to_string())
    } else {
        crate::config::edit::unset(config_path, key)
            .map(|()| config_path.to_path_buf())
            .map_err(|err| err.to_string())
    };
    let path = result.clone().unwrap_or_else(|_| config_path.to_path_buf());
    match result {
        Ok(_) => {
            if retired {
                println!("[agent_email] and its stored passwords: absent from {}.", path.display());
            } else {
                println!(
                    "{key} is unset\n  Removed from {}.\n  {}",
                    path.display(),
                    when_it_applies(key)
                );
            }
            let in_force = what_is_in_force_here(key, &path);
            if !in_force.is_empty() {
                println!("  {in_force}");
            }
            if let Some(layout) = layout {
                crate::security::trust_log::tell_whoever_acted_if_unkept(crate::security::trust_log::note_a_setting(layout, key, "was unset"));
            }
            Exit::Success.into()
        }
        Err(err) => {
            eprintln!(
                "{key} could not be removed from {}: {err}",
                path.display()
            );
            Exit::Config.into()
        }
    }
}

pub fn set(config_path: &Path, key: &str, raw: &str) -> ExitCode {
    set_under(config_path, key, raw, None)
}


pub fn when_it_applies(key: &str) -> &'static str {
    if crate::daemon::settings::read_when_the_daemon_starts(key) {
        "Applies: when the daemon restarts, because it reads this key only at start. Apply now: `resolute daemon restart`"
    } else {
        "Applies: grant, shell, network and sandbox restrictions before the next action; the rest at the next session."
    }
}

fn notes_for(key: &str, raw: &str) -> Vec<String> {
    let mut notes = Vec::new();
    if key == "display.code_theme"
        && let Some(note) = crate::cli::ui::markdown::unknown_theme_notice(raw)
    {
        notes.push(note);
    }
    if let Some(hook_key) = key.strip_prefix("hooks.builtin.")
        && let Some(hook) = crate::hooks::HOOKS.iter().find(|hook| hook.key == hook_key)
        && !crate::hooks::switch_is_read(hook)
    {
        notes.push(format!(
            "This build does not read `{key}`; no effect on `{hook_key}`. Why: resolute hooks show {hook_key}"
        ));
    }
    notes
}

pub fn set_under(
    config_path: &Path,
    key: &str,
    raw: &str,
    layout: Option<&crate::storage::Layout>,
) -> ExitCode {
    let notes = notes_for(key, raw);
    let fallback = crate::storage::Layout::at(config_path.parent().unwrap_or_else(|| Path::new(".")));
    let target = layout.unwrap_or(&fallback);
    let redactor = crate::sandbox::redaction::from_the_files(&crate::config::load::Paths::for_the_daemon(target.root()));
    let shown = redactor.redact(raw).0;
    let before = held_in_the_file(config_path, key);
    match crate::daemon::settings::write_where_it_belongs(target, config_path, key, raw) {
        Ok(answer) => {
            let written = answer["written_to"].as_str().unwrap_or_default().to_string();
            match raw.is_empty() {
                true => println!(
                    "{key} is unset\n  Removed from {written} (an empty value removes the key).\n  {}",
                    when_it_applies(key)
                ),
                false => println!(
                    "{key} = {shown}\n  Written to {written}.\n  {}",
                    when_it_applies(key)
                ),
            }
            let in_force = what_is_in_force_here(key, Path::new(&written));
            if !in_force.is_empty() {
                println!("  {in_force}");
            }
            let file_named_for_this_run = std::env::var_os(crate::config::load::CONFIG_OVERRIDE_VAR).is_some();
            let leaf = key.rsplit('.').next().unwrap_or(key);
            if before.is_none() && !raw.is_empty() && !crate::config::is_a_secret(key, leaf) {
                println!("{}", what_it_was_when_unset(key, config_path, file_named_for_this_run));
            }
            if let Some(before) = &before {
                let (previous, changed) = redactor.redact(before);
                if changed.count == 0 {
                    println!("{}", what_it_was(key, &previous, std::io::IsTerminal::is_terminal(&std::io::stdout()), config_path, file_named_for_this_run));
                } else {
                    println!("  Was: <credential, withheld>. Undo: restore it from its secret reference.");
                }
            }
            for note in &notes {
                println!("  {}", redactor.redact(note).0);
            }
            if let Some(layout) = layout {
                crate::security::trust_log::tell_whoever_acted_if_unkept(crate::security::trust_log::note_a_setting(
                    layout,
                    key,
                    &match &before {
                        Some(before) => format!("was set to `{}`, from `{}`", shown_to_a_person(&shown), shown_to_a_person(&redactor.redact(before).0)),
                        None => format!("was set to `{}`", shown_to_a_person(&shown)),
                    },
                ));
            }
            Exit::Success.into()
        }
        Err(refusal) => {
            eprintln!("{}", redactor.redact(refusal.message()).0);
            Exit::Config.into()
        }
    }
}

fn shown_to_a_person(text: &str) -> String {
    crate::cli::ui::sanitize::strip_control(text).replace('\n', "?")
}

fn what_it_was(key: &str, previous: &str, read_by_a_person: bool, config_path: &Path, file_named_for_this_run: bool) -> String {
    let shown = match read_by_a_person { true => shown_to_a_person(previous), false => previous.to_string() };
    if previous.trim().is_empty() {
        let file = shown_to_a_person(&config_path.display().to_string());
        let written = format!("= \"{}\"", as_a_toml_string(previous));
        let place = match key.rsplit_once('.') {
            Some((table, leaf)) => format!("in {file}, in the {table} table wherever it is defined, set `{leaf} {written}`"),
            None => format!("at the top of {file}, before any [table] header, add `{key} {written}`"),
        };
        let was = if previous.is_empty() { "empty" } else { "only whitespace" };
        return format!("  Was: {was}. Undo by hand: {place}; `resolute config set` with an empty or blank value removes the key instead.");
    }
    let (word, shell) = as_a_shell_word(previous);
    let after_the_key = if previous.starts_with('-') { "-- " } else { "" };
    let (file, file_shell) = the_file_named_for_this_run(config_path, file_named_for_this_run);
    let shell = if shell.is_empty() { file_shell } else { shell };
    format!("  Was: {shown}. Undo{shell}: resolute {file}config set {key} {after_the_key}{word}")
}

fn what_it_was_when_unset(key: &str, config_path: &Path, file_named_for_this_run: bool) -> String {
    let (file, shell) = the_file_named_for_this_run(config_path, file_named_for_this_run);
    format!("  Was: not set in {}. Undo{shell}: resolute {file}config unset {key}", shown_to_a_person(&config_path.display().to_string()))
}

fn the_file_named_for_this_run(config_path: &Path, file_named_for_this_run: bool) -> (String, &'static str) {
    if !file_named_for_this_run {
        return (String::new(), "");
    }
    let absolute = std::path::absolute(config_path).unwrap_or_else(|_| config_path.to_path_buf());
    let (file, shell) = as_a_shell_word(&absolute.display().to_string());
    (format!("--config {file} "), shell)
}

fn as_a_toml_string(text: &str) -> String {
    text.chars().map(|c| match c {
        ' ' => " ".to_string(),
        '\t' => "\\t".to_string(),
        '\n' => "\\n".to_string(),
        '\r' => "\\r".to_string(),
        '"' => "\\\"".to_string(),
        '\\' => "\\\\".to_string(),
        c if c.is_ascii_graphic() => c.to_string(),
        c => format!("\\u{:04X}", c as u32),
    }).collect()
}

fn as_a_shell_word(text: &str) -> (String, &'static str) {
    let escaped = |c: char| c.is_control() || crate::cli::ui::sanitize::reorders_or_hides(c);
    if !text.is_empty() && !text.starts_with(['-', '=']) && text.chars().all(|c| c.is_ascii_alphanumeric() || "._/:@%+=,-".contains(c)) {
        return (text.to_string(), "");
    }
    if !text.chars().any(escaped) {
        return (crate::cli::shell_quote(text), "");
    }
    let mut word = String::from("$'");
    for c in text.chars() {
        match c {
            '\\' => word.push_str("\\\\"),
            '\'' => word.push_str("\\'"),
            '\n' => word.push_str("\\n"),
            '\t' => word.push_str("\\t"),
            c if escaped(c) && c.is_ascii() => word.push_str(&format!("\\x{:02x}", c as u32)),
            c if escaped(c) => word.push_str(&format!("\\u{:04x}", c as u32)),
            c => word.push(c),
        }
    }
    word.push('\'');
    (word, " (bash or zsh)")
}

fn held_in_the_file(config_path: &Path, key: &str) -> Option<String> {
    let leaf = key.rsplit('.').next().unwrap_or(key);
    if crate::config::is_a_secret(key, leaf) {
        return None;
    }
    let document = crate::storage::atomic::read_regular_text(config_path).ok()?.parse::<toml_edit::DocumentMut>().ok()?;
    let mut item = document.as_item();
    for part in key.split('.') {
        item = item.get(part)?;
    }
    let value = item.as_value()?;
    Some(match value.as_str() {
        Some(text) => text.to_string(),
        None => value.to_string().trim().to_string(),
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_configured_text_value_is_shown_without_its_control_characters() {
        let shown = super::render(&crate::config::value::Node::Scalar(crate::config::value::Scalar::String("probe\u{1b}[2J\nmodel = \"other\"".into())), true);
        assert!(shown.contains("probe"), "the control failed: {shown}");
        assert!(!shown.chars().any(char::is_control), "`config get` printed a value with its control characters: {shown:?}");
    }

    #[test]
    fn the_value_a_set_replaced_is_shown_without_its_control_characters_on_a_terminal() {
        let previous = "probe\u{1b}[2J\nmodel = \"other\"";
        let (person, program) = (super::what_it_was("model", previous, true, std::path::Path::new("config.toml"), false), super::what_it_was("model", previous, false, std::path::Path::new("config.toml"), false));
        assert!(program.contains(previous), "the control failed: the replaced value a program reads was changed: {program:?}");
        assert!(person.contains("probe") && !person.chars().any(char::is_control), "`config set` replayed the value it replaced to the terminal with its control characters: {person:?}");
    }

    #[test]
    fn the_undo_a_set_offers_sets_the_value_it_replaced() {
        let restored_by = |line: &str| {
            let word = line.split_once(": resolute config set model ").map(|(_, word)| word.strip_prefix("-- ").unwrap_or(word).to_string()).unwrap_or_default();
            let ran = std::process::Command::new("bash").args(["-c", &format!("printf %s {word}")]).output().unwrap();
            String::from_utf8_lossy(&ran.stdout).into_owned()
        };
        let plain = super::what_it_was("model", "z-ai/glm-5.2", true, std::path::Path::new("config.toml"), false);
        assert!(plain.ends_with("Undo: resolute config set model z-ai/glm-5.2"), "the control failed: a plain value lost its plain Undo command: {plain:?}");
        let mut wrong = Vec::new();
        for previous in ["z-ai/glm-5.2", "two words, it's quoted", "probe\u{1b}[2J\nmodel = \"other\"", "tab\tand\u{202e}hidden\\slash $HOME `x`", "=ls", "--json", "-x"] {
            for read_by_a_person in [true, false] {
                let line = super::what_it_was("model", previous, read_by_a_person, std::path::Path::new("config.toml"), false);
                let undo = line.split_once(". Undo").map(|(_, undo)| undo).unwrap_or_default();
                if restored_by(&line) != previous || undo.chars().any(|c| c.is_control() || crate::cli::ui::sanitize::reorders_or_hides(c)) { wrong.push((previous, read_by_a_person, line)); }
            }
        }
        assert!(wrong.is_empty(), "`config set` offered an Undo command that does not set the value it replaced, or that prints control characters: {wrong:?}");
    }

    #[test]
    fn an_undo_word_no_shell_rewrites_and_no_flag_reader_takes() {
        let undo = |previous: &str| super::what_it_was("model", previous, false, std::path::Path::new("/fixture/config.toml"), false);
        let equals = undo("=ls");
        let flag = undo("--json");
        let empty = undo("");
        let plain = undo("z-ai/glm-5.2");
        assert!(plain.ends_with("Undo: resolute config set model z-ai/glm-5.2"), "the control failed: a plain value lost its plain Undo command: {plain:?}");
        assert!(!equals.contains("set model =ls"), "a replaced value starting with = was offered bare, and zsh replaces a leading =word with a program path: {equals:?}");
        assert!(flag.contains("Undo: resolute config set model -- "), "a replaced value that is a global flag was offered where the global flag reader takes it: {flag:?}");
        assert!(!empty.contains("config set model ''") && empty.contains("by hand") && empty.contains("/fixture/config.toml"), "an empty replaced value was offered as a set that removes the key: {empty:?}");
        let in_a_table = super::what_it_was("display.chat_font", "", false, std::path::Path::new("/fixture/config.toml"), false);
        assert!(in_a_table.contains("in /fixture/config.toml, in the display table wherever it is defined, set `chat_font = \"\"`"), "the hand restore of an empty value in a table named the dotted key, or a [display] header that an inline table or dotted keys make invalid: {in_a_table:?}");
        let blank = super::what_it_was("display.chat_font", " \t", false, std::path::Path::new("/fixture/config.toml"), false);
        assert!(blank.contains("Undo by hand") && blank.contains("set `chat_font = \" \\t\"`") && !blank.contains("config set display"), "a replaced value of only whitespace was offered as a set, which removes the key: {blank:?}");
        let relative = super::what_it_was("model", "z-ai/glm-5.2", false, std::path::Path::new("trial.toml"), true);
        let absolute = std::env::current_dir().unwrap().join("trial.toml");
        assert!(relative.contains(&format!("--config {} ", absolute.display())), "a relative --config file went into the Undo as typed, which writes another file when pasted elsewhere: {relative:?}");
        let unset = super::what_it_was_when_unset("display.chat_font", std::path::Path::new("/fixture/config.toml"), false);
        assert!(unset.ends_with("Undo: resolute config unset display.chat_font"), "a set of a key the file did not hold offered no unset: {unset:?}");
        let named = super::what_it_was("model", "z-ai/glm-5.2", false, std::path::Path::new("/tmp/trial dir/x.toml"), true);
        assert!(named.ends_with("Undo: resolute --config '/tmp/trial dir/x.toml' config set model z-ai/glm-5.2"), "a set into a file named with --config offered an Undo that writes the default config instead: {named:?}");
    }

    #[test]
    fn a_configured_text_value_a_program_reads_is_the_value_as_written() {
        let written = "first line\nsecond line\ttabbed";
        let node = crate::config::value::Node::Scalar(crate::config::value::Scalar::String(written.into()));
        let (person, program) = (super::render(&node, true), super::render(&node, false));
        assert!(!person.contains('\n'), "the control failed: the value shown on a terminal kept its newline: {person:?}");
        assert_eq!(program, written, "`config get` into a pipe or file changed the value a script reads");
    }

    #[test]
    fn a_key_read_at_daemon_start_is_said_to_apply_at_the_restart_and_nowhere_else() {
        let restart = super::when_it_applies("dashboard.bind");
        assert!(restart.contains("resolute daemon restart") && !restart.contains("next session"), "a key the daemon reads only at start is said to apply at the next session: {restart}");
        let session = super::when_it_applies("model.id");
        assert!(session.contains("next session") && !session.contains("daemon restart"), "the control failed: {session}");
    }

    use super::*;

    #[test]
    fn a_setting_the_daemon_reads_when_it_starts_says_how_it_reaches_a_running_one() {
        for key in ["dashboard.port", "daemon.max_concurrent_sessions"] {
            assert!(
                super::when_it_applies(key).contains("resolute daemon restart"),
                "`{key}` is read when the daemon starts, and setting it does not say a running daemon keeps the old value"
            );
        }
        assert!(
            super::notes_for("context_management.pin_threshold", "3").is_empty(),
            "the control failed: a setting each session reads was told to restart the daemon"
        );
    }

    #[test]
    fn a_built_in_switch_this_build_does_not_read_is_said_to_change_nothing() {
        let unread = super::notes_for("hooks.builtin.staleness_guard", "false");
        assert!(
            unread.iter().any(|note| note.contains("does not read") && note.contains("hooks show staleness_guard")),
            "a switch that changes nothing was written without a word: {unread:?}"
        );
        assert!(
            super::notes_for("hooks.builtin.skill_loaded", "false").is_empty(),
            "the control failed: the one switch this build reads was said to change nothing"
        );
    }

    #[test]
    fn the_value_a_set_replaces_is_read_from_the_file_and_a_secret_is_not() {
        let dir = crate::storage::scratch::root().join(format!("config-before-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "max_tool_calls_per_turn = 12\n\n[dashboard]\nbind = \"127.0.0.1\"\n\n[model]\napi_key = \"sk-held\"\n").unwrap();
        let number = held_in_the_file(&path, "max_tool_calls_per_turn");
        let text = held_in_the_file(&path, "dashboard.bind");
        let secret = held_in_the_file(&path, "model.api_key");
        let absent = held_in_the_file(&path, "dashboard.port");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(number.as_deref(), Some("12"));
        assert_eq!(text.as_deref(), Some("127.0.0.1"));
        assert_eq!(secret, None, "a credential's old value would be printed");
        assert_eq!(absent, None, "the control: an unset key has nothing to put back");
    }

    #[test]
    fn the_usage_names_every_verb() {
        for verb in ["show", "defaults", "check", "get", "set", "unset"] {
            assert!(USAGE.contains(verb), "usage does not name `{verb}`");
        }
    }

    #[test]
    fn a_word_becomes_the_toml_value_it_looks_like() {
        use crate::config::edit::Setting;
        use crate::daemon::settings::parse_setting;
        assert!(matches!(parse_setting("true"), Setting::Bool(true)));
        assert!(matches!(parse_setting("false"), Setting::Bool(false)));
        assert!(matches!(parse_setting("8080"), Setting::Int(8080)));
        assert!(matches!(parse_setting("-3"), Setting::Int(-3)));
        assert!(matches!(parse_setting("1.2.3"), Setting::Str(_)));
        assert!(matches!(parse_setting("openrouter"), Setting::Str(_)));
    }

    #[test]
    fn a_credential_key_is_refused_by_name() {
        let path = crate::storage::scratch::root().join(format!(
            "resolute-configset-{}-{:?}.toml",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_file(&path);
        assert_ne!(
            set(&path, "model.api_key", "tk-live-key"),
            Exit::Success.into()
        );
        assert!(
            !path.exists(),
            "a refused `config set` must not have written the file"
        );
    }

    #[test]
    fn an_undeclared_key_is_refused_because_the_loader_would_drop_it() {
        let path = crate::storage::scratch::root().join(format!(
            "resolute-configundeclared-{}-{:?}.toml",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_file(&path);
        assert_ne!(set(&path, "not.a.real.key", "value"), Exit::Success.into());
        assert!(!path.exists());
    }
}

#[cfg(test)]
mod census_regular_file_gate {
    use super::*;

    #[test]
    fn displayed_configuration_finishes_on_a_fifo() {
        crate::storage::atomic::regular_file_tests::check_outcome(b"value = 1\n", |path, fifo| {
            assert_eq!(held_in_the_file(path, "value"), if fifo { None } else { Some("1".into()) });
        });
    }
}
