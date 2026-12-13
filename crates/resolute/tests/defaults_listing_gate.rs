mod common;

use common::Fixture;

use resolute::config::schema::{Field, Ty};

fn declared(fields: &'static [Field], prefix: &str, out: &mut Vec<String>) {
    for field in fields {
        let dotted = match prefix.is_empty() {
            true => field.key.to_string(),
            false => format!("{prefix}.{}", field.key),
        };
        match &field.ty {
            Ty::Table(inner) => declared(inner, &dotted, out),
            Ty::MapOf(_) => out.push(format!("{dotted}.<name>")),
            _ => out.push(dotted),
        }
    }
}

fn listed() -> String {
    let fixture = Fixture::new("defaults-listing");
    let run = fixture.cli(&["config", "defaults"]);
    assert!(
        run.ok,
        "`resolute config defaults` did not run:\n{}",
        run.all()
    );
    run.stdout
}

#[test]
fn every_key_the_loader_declares_is_on_the_list() {
    let mut names = Vec::new();
    declared(resolute::config::schema::ROOT, "", &mut names);
    assert!(
        names.len() > 150,
        "only {} keys were walked, so this gate is reading the wrong thing",
        names.len()
    );

    let text = listed();
    let missing: Vec<&String> = names
        .iter()
        .filter(|name| {
            !text.contains(&format!("\n{name} = ")) && !text.starts_with(&format!("{name} = "))
        })
        .collect();
    assert!(
        missing.is_empty(),
        "these keys can be set and the only place that lists them says nothing about \
         them, so an operator has no way to learn they exist:\n  {}",
        missing
            .iter()
            .map(|name| name.as_str())
            .collect::<Vec<_>>()
            .join("\n  ")
    );
}

#[test]
fn a_key_with_no_default_says_so_rather_than_being_left_out() {
    let text = listed();
    assert!(
        text.contains("max_turns = (no default)"),
        "a key the schema gives no default is not marked as one:\n{text}"
    );
    assert!(
        text.contains("allowed_tools = (no default)"),
        "a list key with no default is not marked as one:\n{text}"
    );
}

#[test]
fn every_row_says_what_the_key_will_take() {
    let text = listed();
    for (row, expected) in [
        ("sandbox = true", "true or false"),
        ("model_timeout_sec = (no default)", "whole number from 1 to 4294967295"),
        ("max_turns = (no default)", "0 means no limit"),
        ("allowed_tools = (no default)", "list of strings"),
        (
            "daemon.log_level = \"info\"",
            "one of: trace, debug, info, warn, error",
        ),
    ] {
        let line = text
            .lines()
            .position(|line| line.starts_with(row))
            .unwrap_or_else(|| panic!("`{row}` is not in the listing:\n{text}"));
        let held: String = text
            .lines()
            .skip(line)
            .take(4)
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            held.contains(expected),
            "`{row}` does not say it takes `{expected}`, so a value that will be \
             refused or clamped reads as one that will be kept:\n{held}"
        );
    }
}

#[test]
fn a_default_the_build_uses_is_the_default_the_listing_reports() {
    let text = listed();
    for (dotted, value) in [
        ("daemon.socket_path", "resolute.sock"),
        ("daemon.log_path", "daemon.log"),
        ("daemon.pid_path", "resolute.pid"),
        ("file_permissions", "0600"),
    ] {
        assert!(
            text.contains(&format!("{dotted} = {value:?}")),
            "`{dotted}` reads as having no default while the build uses `{value}`, so \
             the only listing an operator has is wrong about it:\n{text}"
        );
    }
}

#[test]
fn the_daemon_puts_its_own_files_under_the_data_root_it_was_given() {
    let fixture = Fixture::new("defaults-daemon-paths");
    fixture.write_config("[daemon]\nlog_path = \"logs/named.log\"\n");
    let held = resolute::config::load(&resolute::config::load::Paths {
        system_dir: fixture.root.join("nothing-here"),
        user_dir: fixture.home(),
        project_dir: fixture.root.join("nothing-here"),
    })
    .unwrap_or_else(|err| panic!("the configuration must load:\n{err}"));

    let settings = resolute::daemon::DaemonSettings::from_config(&held, &fixture.home());
    assert_eq!(
        settings.layout.socket(),
        fixture.home().join("resolute.sock"),
        "the socket goes somewhere other than the declared default under the data root"
    );
    assert_eq!(
        settings.layout.pid(),
        fixture.home().join("resolute.pid"),
        "the pid file goes somewhere other than the declared default under the data root"
    );
    assert_eq!(
        settings.layout.daemon_log(),
        fixture.home().join("logs/named.log"),
        "a relative path an operator names is resolved against something other than \
         the data root, so where the daemon writes depends on where it was started"
    );
}

#[test]
fn control_an_absolute_path_an_operator_names_is_left_alone() {
    let fixture = Fixture::new("defaults-absolute-path");
    let named = fixture.root.join("elsewhere.log");
    fixture.write_config(&format!(
        "[daemon]\nlog_path = {:?}\n",
        named.display().to_string()
    ));
    let held = resolute::config::load(&resolute::config::load::Paths {
        system_dir: fixture.root.join("nothing-here"),
        user_dir: fixture.home(),
        project_dir: fixture.root.join("nothing-here"),
    })
    .unwrap_or_else(|err| panic!("the configuration must load:\n{err}"));

    let settings = resolute::daemon::DaemonSettings::from_config(&held, &fixture.home());
    assert_eq!(
        settings.layout.daemon_log(),
        named,
        "an absolute path is joined to the data root, so the daemon writes somewhere \
         the operator did not name"
    );
}
