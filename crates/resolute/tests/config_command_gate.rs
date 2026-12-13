#[path = "common/mod.rs"]
mod common;

use common::Fixture;

#[test]
fn the_wall_a_group_prints_names_every_subcommand_it_declares() {
    let fixture = Fixture::new("group-help");
    for (group, subcommands) in resolute::cli::SUBCOMMANDS {
        let wall = fixture.cli(&[group, "zzq-no-such-subcommand"]).all();
        for sub in *subcommands {
            let offered: String = wall
                .lines()
                .skip_while(|line| !line.contains(&format!("resolute {group}")))
                .collect::<Vec<_>>()
                .join(" ");
            let names_it = offered
                .split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
                .any(|word| word == *sub);
            assert!(
                names_it,
                "`SUBCOMMANDS` declares `{sub}` under `{group}`, and the usage \
                 `resolute
                 {group}` prints when it does not understand you never names it. \
                 Completion offers one list and the operator reads the other, and the \
                 wall is the one they reach by getting it wrong:\n{wall}"
            );
        }
    }
}

#[test]
fn control_a_subcommand_missing_from_the_wall_is_reported() {
    let fixture = Fixture::new("group-help-control");
    let wall = fixture.cli(&["config", "zzq-no-such-subcommand"]).all();
    assert!(
        !wall.contains("resolute config zzq-no-such-subcommand"),
        "the usage wall names whatever it was handed, so the walk above would credit \
         any subcommand at all:\n{wall}"
    );
    assert!(
        wall.contains("resolute config set"),
        "the usage wall names no subcommand this binary routes, so the walk above is \
         reading something other than the wall:\n{wall}"
    );
}

#[test]
fn unsetting_a_key_removes_it_and_leaves_the_layer_below() {
    let fixture = Fixture::new("config-unset");
    fixture.write_config("[daemon]\nlog_level = \"debug\"\n");

    let written = fixture.cli(&["config", "get", "daemon.log_level"]).all();
    assert!(
        written.contains("debug"),
        "the key was not set to begin with: {written}"
    );

    let cleared = fixture.cli(&["config", "unset", "daemon.log_level"]);
    assert!(cleared.ok, "unset did not succeed: {}", cleared.all());

    let after = fixture.cli(&["config", "get", "daemon.log_level"]).all();
    assert!(
        !after.contains("debug"),
        "the key survived being unset, so the command reports success and changes \
         nothing: {after}"
    );
}

#[test]
fn unsetting_a_key_the_loader_does_not_declare_is_refused_rather_than_ignored() {
    let fixture = Fixture::new("config-unset-unknown");
    fixture.write_config("[daemon]\nlog_level = \"debug\"\n");
    let run = fixture.cli(&["config", "unset", "daemon.not_a_key"]);
    assert!(
        !run.ok,
        "removing a key the loader never declares reported success: {}",
        run.all()
    );
    assert!(
        run.all().contains("config defaults"),
        "the refusal does not name where the declared keys are listed: {}",
        run.all()
    );
}

#[test]
fn a_value_the_loader_would_choke_on_is_refused_at_the_point_of_writing() {
    let fixture = Fixture::new("config-shape");
    fixture.write_config("[daemon]\nlog_level = \"debug\"\n");

    for (key, bad) in [
        ("daemon.max_concurrent_sessions", "abc"),
        ("daemon.max_concurrent_sessions", "0"),
        ("platforms.telegram.webhook_port", "not-a-port"),
        ("platforms.allowed_chat_ids", "123456"),
        ("platforms.telegram.webhook_secret", "123456"),
    ] {
        let run = fixture.cli(&["config", "set", key, bad]);
        assert!(
            !run.ok,
            "`{key} = {bad}` was written. The loader either refuses the whole file \
             for a value of the wrong type or quietly clamps one out of range, so the \
             value that runs is not the value that was typed: {}",
            run.all()
        );
    }

    let good = fixture.cli(&["config", "set", "daemon.max_concurrent_sessions", "4"]);
    assert!(
        good.ok,
        "a value inside the declared bounds was refused, so the check is refusing \
         everything rather than the wrong shape: {}",
        good.all()
    );
}

#[test]
fn a_credential_is_refused_with_a_surface_that_stores_it() {
    let fixture = Fixture::new("config-credential");
    fixture.write_config("[daemon]\nlog_level = \"debug\"\n");
    let run = fixture.cli(&["config", "set", "platforms.telegram.token", "abc123"]);
    assert!(
        !run.ok,
        "a credential was written to config.toml: {}",
        run.all()
    );
    let said = run.all();
    assert!(
        !said.contains("config set"),
        "the refusal sends the operator back to the command that just refused them: \
         {said}"
    );
    assert!(
        said.contains("dashboard"),
        "the refusal does not name a surface that does store it, so an operator is \
         told no and given nowhere to go: {said}"
    );
}

#[test]
fn checking_the_config_asks_the_loader_what_it_found() {
    let fixture = Fixture::new("config-check-loader");
    fixture.write_config("modle = \"probe\"\n");
    let run = fixture.cli(&["config", "check"]);
    let out = run.all();

    assert!(
        out.lines()
            .any(|line| line.starts_with("warning:") && line.contains("modle")),
        "the loader is dropping a key the operator wrote and the command whose \
         whole job is checking the configuration never asks it:\n{out}"
    );
    assert!(
        !out.contains("Config is up to date"),
        "a setting the operator wrote is not in force and the check calls the \
         configuration up to date:\n{out}"
    );
    assert!(
        out.contains("not in force"),
        "the notices are printed and nothing tells the operator what they add \
         up to:\n{out}"
    );
    assert_eq!(
        run.code(),
        resolute::cli::Exit::Config.code() as i32,
        "a check that found a setting doing nothing exits as though it found \
         nothing:\n{out}"
    );
}

#[test]
fn checking_the_config_reports_a_declared_key_whose_value_does_nothing() {
    let fixture = Fixture::new("config-check-declared-value");
    fixture.write_config("[network]\negress_allowlist = [\"typo-no-port\"]\n");
    let run = fixture.cli(&["config", "check"]);
    let out = run.all();

    assert!(
        out.lines()
            .any(|line| line.starts_with("warning:") && line.contains("typo-no-port")),
        "the key is one this binary declares, so nothing reading the file for \
         schema drift has anything to say about it, and the value still does \
         nothing:\n{out}"
    );
    assert!(
        !out.contains("Config is up to date"),
        "a declared key carrying a value that does nothing reads as a \
         configuration with nothing wrong with it:\n{out}"
    );
    assert_eq!(
        run.code(),
        resolute::cli::Exit::Config.code() as i32,
        "a check that found a declared key doing nothing exits as though it \
         found nothing:\n{out}"
    );
}

#[test]
fn control_a_configuration_the_loader_is_content_with_still_checks_out() {
    let fixture = Fixture::new("config-check-loader-control");
    fixture.write_config("default_mode = \"none\"\n");
    let run = fixture.cli(&["config", "check"]);
    let out = run.all();

    assert!(
        out.contains("Config is up to date"),
        "a configuration with nothing wrong with it is being reported as \
         wrong, so the gate above would fail over any configuration at \
         all:\n{out}"
    );
    assert_eq!(run.code(), 0, "{out}");
}

#[test]
fn a_setting_a_project_overrides_says_what_sessions_here_will_use() {
    let fixture = Fixture::new("config-project-wins");
    std::fs::create_dir_all(fixture.project().join(".resolute")).unwrap();
    std::fs::write(fixture.project().join(".resolute/config.toml"), "max_turns = 10\n").unwrap();
    let before = fixture.cli(&["config", "get", "max_turns"]).all();
    assert!(before.contains("10"), "the control failed: the project's value is not in force here: {before}");

    let set = fixture.cli(&["config", "set", "max_turns", "50"]).all();
    assert!(
        set.contains("`10`") && set.contains("project config"),
        "set reports a change the project layer overrides without saying so: {set}"
    );
    let unset = fixture.cli(&["config", "unset", "max_turns"]).all();
    assert!(
        unset.contains("`10`") && unset.contains("project config") && !unset.contains("layer below"),
        "unset names the wrong layer as what applies now: {unset}"
    );
    let emptied = fixture.cli(&["config", "set", "max_turns", ""]).all();
    assert!(emptied.contains("removes the key"), "an empty set reads as setting an empty value: {emptied}");
}

#[test]
fn the_undo_a_set_prints_restores_a_value_that_reads_as_a_global_flag() {
    let fixture = Fixture::new("config-undo-flag");
    let mut wrong = Vec::new();
    for previous in ["plain-control", "--json", "--quiet"] {
        fixture.write_config(&format!("[display]\nchat_font = \"{previous}\"\n"));
        let set = fixture.cli(&["config", "set", "display.chat_font", "Georgia"]).all();
        let undo = set.lines().find_map(|line| line.split_once("Undo: resolute ").map(|(_, undo)| undo.to_string())).unwrap_or_default();
        let words = std::process::Command::new("bash").args(["-c", &format!("printf '%s\\0' {undo}")]).output().unwrap();
        let words: Vec<String> = String::from_utf8_lossy(&words.stdout).split('\0').filter(|word| !word.is_empty()).map(str::to_string).collect();
        let undone = fixture.cli(&words.iter().map(String::as_str).collect::<Vec<_>>());
        let held = common::reads::must_read(&fixture.home().join("config.toml"));
        if undo.is_empty() || !undone.ok || !held.contains(&format!("chat_font = \"{previous}\"")) { wrong.push(format!("{previous}: the set printed {set:?}, offered `{undo}`, running it printed {:?}, the file now holds {held:?}", undone.all())); }
    }
    assert!(!wrong.iter().any(|said| said.starts_with("plain-control")), "the control failed: a plain value did not round-trip through the Undo command, so this row cannot see a flag value fail: {wrong:#?}");
    assert!(wrong.is_empty(), "the Undo command `config set` offered did not put the replaced value back: {wrong:#?}");
}

#[test]
fn the_undo_a_set_into_a_named_file_writes_that_file_back() {
    let fixture = Fixture::new("config-undo-named-file");
    fixture.write_config("[display]\nchat_font = \"home-value\"\n");
    let trial = fixture.home().parent().unwrap().join("trial config.toml");
    std::fs::write(&trial, "[display]\nchat_font = \"trial-value\"\n").unwrap();
    let set = fixture.cli(&["--config", &trial.display().to_string(), "config", "set", "display.chat_font", "Georgia"]).all();
    let undo = set.lines().find_map(|line| line.split_once("Undo: resolute ").map(|(_, undo)| undo.to_string())).unwrap_or_default();
    let words = std::process::Command::new("bash").args(["-c", &format!("printf '%s\\0' {undo}")]).output().unwrap();
    let words: Vec<String> = String::from_utf8_lossy(&words.stdout).split('\0').filter(|word| !word.is_empty()).map(str::to_string).collect();
    let undone = fixture.cli(&words.iter().map(String::as_str).collect::<Vec<_>>());
    let home = common::reads::must_read(&fixture.home().join("config.toml"));
    let named = common::reads::must_read(&trial);
    let _ = std::fs::remove_file(&trial);
    assert!(set.contains("chat_font = Georgia") && undone.ok, "the control failed: the set into the named file or its Undo did not run: {set}\n{}", undone.all());
    assert!(named.contains("chat_font = \"trial-value\"") && home.contains("chat_font = \"home-value\""), "the Undo of a set made with --config wrote a different file than the set did: offered `{undo}`, named file {named:?}, default config {home:?}");
}

#[test]
fn a_set_with_nothing_after_the_separator_saves_nothing() {
    let fixture = Fixture::new("config-set-bare-separator");
    fixture.write_config("[display]\nchat_font = \"kept\"\n");
    let bare = fixture.cli(&["config", "set", "display.chat_font", "--"]);
    let after_the_refusal = common::reads::must_read(&fixture.home().join("config.toml"));
    let hidden = fixture.cli(&["config", "set", "display.chat\u{1b}[2Jfont", "--"]);
    let given = fixture.cli(&["config", "set", "display.chat_font", "--", "--json"]);
    let held = common::reads::must_read(&fixture.home().join("config.toml"));
    assert!(given.ok && held.contains("chat_font = \"--json\""), "the control failed: a value after the separator was not saved: {}\n{held}", given.all());
    assert!(!bare.ok && bare.all().contains("no value after `--`") && bare.all().contains("config unset"), "a set with nothing after `--` was not refused with its repair: {}", bare.all());
    assert_eq!(after_the_refusal, "[display]\nchat_font = \"kept\"\n", "a refused set with nothing after `--` changed the config file");
    assert!(!hidden.ok && !hidden.all().contains('\u{1b}'), "a refused set printed a key's terminal control sequence raw: {:?}", hidden.all());
}

fn the_undo_it_offers(said: &str) -> Vec<String> {
    let undo = said.lines().find_map(|line| line.split_once("Undo: resolute ").map(|(_, undo)| undo.to_string())).unwrap_or_default();
    let words = std::process::Command::new("bash").args(["-c", &format!("printf '%s\\0' {undo}")]).output().unwrap();
    String::from_utf8_lossy(&words.stdout).split('\0').filter(|word| !word.is_empty()).map(str::to_string).collect()
}

#[test]
fn the_undo_of_a_set_of_a_key_the_file_did_not_hold_removes_it_again() {
    let fixture = Fixture::new("config-undo-absent-key");
    fixture.write_config("[display]\ncode_theme = \"kept-theme\"\n");
    let set = fixture.cli(&["config", "set", "display.chat_font", "Georgia"]).all();
    let words = the_undo_it_offers(&set);
    let undone = fixture.cli(&words.iter().map(String::as_str).collect::<Vec<_>>());
    let held = common::reads::must_read(&fixture.home().join("config.toml"));
    assert!(set.contains("chat_font = Georgia"), "the control failed: the set did not run: {set}");
    assert_eq!(words, ["config", "unset", "display.chat_font"], "a set of a key the file did not hold offered no Undo, or one that does not remove it: {set}");
    assert!(undone.ok && !held.contains("chat_font") && held.contains("code_theme = \"kept-theme\""), "running the offered Undo did not leave the file as it was: {}\n{held}", undone.all());
}

#[test]
fn the_undo_of_a_set_over_a_value_of_only_whitespace_does_not_remove_the_key() {
    let fixture = Fixture::new("config-undo-blank-value");
    fixture.write_config("[display]\nchat_font = \"  \"\n");
    let set = fixture.cli(&["config", "set", "display.chat_font", "Georgia"]).all();
    assert!(set.contains("chat_font = Georgia"), "the control failed: the set did not run: {set}");
    assert!(the_undo_it_offers(&set).is_empty() && set.contains("Undo by hand") && set.contains("chat_font = \"  \""), "a set over a value of only whitespace offered a `config set` Undo, which removes the key instead of restoring it: {set}");
}
