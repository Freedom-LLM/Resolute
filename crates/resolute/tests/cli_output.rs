mod common;
#[path = "common/enforcement.rs"]
mod enforcement;

use common::Fixture;

fn escaped_lines(text: &str) -> usize {
    text.lines().filter(|line| line.contains('\u{1b}')).count()
}

fn fixture_with_room(tag: &str) -> Option<Fixture> {
    if let Some(reason) = enforcement::scratch_short_of(8 * 1024 * 1024) {
        enforcement::stood_down("terminal color", Some(&reason), "cargo test --test cli_output -- --nocapture");
        return None;
    }
    Some(Fixture::new(tag))
}

fn colored_lines(text: &str) -> usize {
    let color = regex::Regex::new(r"\x1b\[38;2;[0-9;]+m").unwrap();
    text.lines().filter(|line| color.is_match(line)).count()
}

fn sgr_lines(text: &str) -> usize {
    let color = regex::Regex::new(r"\x1b\[[0-9;:]*m").unwrap();
    text.lines().filter(|line| color.is_match(line)).count()
}

fn terminal_with(fixture: &Fixture, env: &[(&str, &str)], args: &[&str]) -> String {
    let _daemon = fixture.start_daemon();
    let (leader, follower) = common::terminal::a_terminal();
    let mut command = std::process::Command::new(common::BIN);
    command.args(args).current_dir(fixture.project()).env("RESOLUTE_HOME", fixture.home())
        .env_remove("NO_COLOR").env("TERM", "xterm")
        .stdin(std::process::Stdio::from(follower.try_clone().unwrap()))
        .stdout(std::process::Stdio::from(follower.try_clone().unwrap()))
        .stderr(std::process::Stdio::from(follower));
    for (key, value) in env { command.env(key, value); }
    let child = common::processes::Owned::adopt(command.spawn().unwrap());
    drop(command);
    let mut terminal = common::terminal::Screen::on(leader);
    let complete = terminal.wait_for("No model backend", std::time::Duration::from_secs(25));
    child.kill_hard();
    assert!(complete, "the terminal did not reach the configured-model prerequisite: {}", terminal.said);
    assert!(terminal.said.contains("RESOLUTE"), "the terminal did not show its banner: {}", terminal.said);
    terminal.said
}

fn run_with(fixture: &Fixture, env: &[(&str, &str)], args: &[&str]) -> String {
    let mut command = std::process::Command::new(common::BIN);
    command
        .args(args)
        .current_dir(fixture.project())
        .env("RESOLUTE_HOME", fixture.home())
        .env_remove("NO_COLOR")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    for (key, value) in env {
        command.env(key, value);
    }
    let out = command.output().expect("the binary did not run");
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

#[test]
fn color_is_on_by_default_so_the_tests_below_are_measuring_something() {
    let Some(fixture) = fixture_with_room("coloron") else { return; };
    let plain = terminal_with(&fixture, &[], &["run", "--no-setup", "hello"]);
    assert!(colored_lines(&plain) > 0, "terminal control output was present but no color was measured: {plain}");
    assert!(
        escaped_lines(&plain) > 0,
        "nothing was colored at all, so the NO_COLOR tests prove nothing:\n{plain}"
    );
}

#[test]
fn no_color_in_the_environment_turns_terminal_color_off() {
    let Some(fixture) = fixture_with_room("nocolorenv") else { return; };
    let quiet = terminal_with(&fixture, &[("NO_COLOR", "1")], &["run", "--no-setup", "hello"]);
    assert_eq!(
        sgr_lines(&quiet),
        0,
        "NO_COLOR=1 still emitted color:\n{quiet}"
    );
}

#[test]
fn the_value_of_no_color_carries_no_meaning_but_empty_means_unset() {
    let Some(fixture) = fixture_with_room("nocolorvalue") else { return; };
    for value in ["0", "false", "no"] {
        let out = terminal_with(&fixture, &[("NO_COLOR", value)], &["run", "--no-setup", "hello"]);
        assert_eq!(
            sgr_lines(&out),
            0,
            "NO_COLOR={value} did not disable color"
        );
    }
    let empty = terminal_with(&fixture, &[("NO_COLOR", "")], &["run", "--no-setup", "hello"]);
    assert!(colored_lines(&empty) > 0, "an empty color setting suppressed terminal color: {empty}");
    assert!(
        escaped_lines(&empty) > 0,
        "an empty NO_COLOR means nothing was asked for:\n{empty}"
    );
}

#[test]
fn run_accepts_the_global_no_color_flag_rather_than_refusing_it() {
    let Some(fixture) = fixture_with_room("nocolorflag") else { return; };
    let out = terminal_with(&fixture, &[], &["run", "--no-setup", "--no-color", "hello"]);
    assert!(
        !out.contains("does not take `--no-color`"),
        "the global flag was refused:\n{out}"
    );
    assert_eq!(
        sgr_lines(&out),
        0,
        "--no-color still emitted color:\n{out}"
    );
}

#[test]
fn the_other_globals_are_accepted_by_run_too_and_do_not_eat_the_task() {
    let fixture = Fixture::new("globals");
    let out = run_with(
        &fixture,
        &[],
        &["run", "--verbose", "--no-color", "--project", "/tmp", "hello"],
    );
    assert!(
        !out.contains("does not take"),
        "a global was refused:\n{out}"
    );
    assert!(
        !out.contains("takes one task"),
        "a flag value was read as the task:\n{out}"
    );
}

#[test]
fn a_terminal_color_control_makes_each_no_color_value_observable() {
    let Some(fixture) = fixture_with_room("terminalcolor") else { return; };
    let control = terminal_with(&fixture, &[], &["run", "--no-setup", "hello"]);
    assert!(colored_lines(&control) > 0, "the terminal color control was absent: {control}");
    for value in ["1", "0", "false", "no"] {
        let shown = terminal_with(&fixture, &[("NO_COLOR", value)], &["run", "--no-setup", "hello"]);
        assert_eq!(sgr_lines(&shown), 0, "NO_COLOR={value} left color on the terminal: {shown}");
    }
}

#[test]
fn piped_runs_stay_plain_with_unset_empty_and_nonempty_color_settings() {
    let Some(fixture) = fixture_with_room("pipecolor") else { return; };
    let unset = run_with(&fixture, &[], &["run", "hello"]);
    assert!(unset.contains("RESOLUTE") && unset.contains("No model backend"), "the pipe control did not reach the run: {unset}");
    assert_eq!(escaped_lines(&unset), 0, "an unset setting painted a pipe: {unset}");
    for value in ["", "1", "0", "false", "no"] {
        let shown = run_with(&fixture, &[("NO_COLOR", value)], &["run", "hello"]);
        assert!(shown.contains("RESOLUTE") && shown.contains("No model backend"), "the pipe control did not reach the run: {shown}");
        assert_eq!(escaped_lines(&shown), 0, "NO_COLOR={value} painted a pipe: {shown}");
    }
}

#[test]
fn no_test_helper_invents_its_own_scratch_location() {
    let needle = format!("std::env::{}()", "temp_dir");
    let production = [
        "src/cli/promptdrawer.rs",
        "src/sandbox/spawn.rs",
        "src/acceptance/checklist.rs",
        "src/cli/catalog_cmd.rs",
    ];
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut offenders = Vec::new();
    let mut read = 0usize;
    for dir in ["src", "tests"] {
        walk(&root.join(dir), &mut |path: &std::path::Path| {
            if path.extension().is_none_or(|e| e != "rs") {
                return;
            }
            let body = common::reads::must_read(path);
            read += 1;
            let shown = path.display().to_string();
            if body.contains(&needle) && !production.iter().any(|ok| shown.ends_with(ok)) {
                offenders.push(shown);
            }
        });
    }
    assert!(
        read > 200,
        "the walk read {read} files across the source and the suite, so it is \
         reading nothing and would report clean over a tree it never opened"
    );
    assert!(
        offenders.is_empty(),
        "these build scratch paths themselves instead of calling \
         resolute::storage::scratch::root():\n  {}",
        offenders.join("\n  ")
    );
}

fn walk(dir: &std::path::Path, visit: &mut dyn FnMut(&std::path::Path)) {
    for entry in common::reads::absent_or_list(dir) {
        let path = entry.path();
        if path.is_dir() {
            walk(&path, visit);
        } else {
            visit(&path);
        }
    }
}
