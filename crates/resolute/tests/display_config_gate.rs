mod common;

use common::{FakeProvider, Fixture, Reply};

const FENCED: &str = "Here it is:\n\n```rust\nfn one() {}\nfn two() {}\nfn three() {}\n```\n";

fn config(fixture: &Fixture, provider: &FakeProvider, extra: &str) {
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{url}\"\n\
         api_key = \"tk-gate-display-0001\"\n\n\
         [providers.testprov]\nbase_url = \"{url}\"\napi_key = \"operator-key\"\n\n{extra}",
        url = provider.base_url(),
    ));
}

fn has_gutter(screen: &str) -> bool {
    screen.contains("1 fn one") && screen.contains("3 fn three")
}

fn terminal_screen(fixture: &Fixture) -> String {
    let _daemon = fixture.start_daemon();
    let (leader, follower) = common::terminal::a_terminal();
    let mut command = std::process::Command::new(common::BIN);
    command
        .args(["run", "--no-setup", "show me some rust"])
        .current_dir(fixture.project())
        .env("RESOLUTE_HOME", fixture.home())
        .env("NO_COLOR", "1")
        .env("TERM", "xterm")
        .stdin(std::process::Stdio::from(follower.try_clone().unwrap()))
        .stdout(std::process::Stdio::from(follower.try_clone().unwrap()))
        .stderr(std::process::Stdio::from(follower));
    let child = common::processes::Owned::adopt(command.spawn().unwrap());
    drop(command);
    let mut terminal = common::terminal::Screen::on(leader);
    let seen = terminal.wait_for("fn three() {}", std::time::Duration::from_secs(25));
    child.kill_hard();
    assert!(seen, "the code block never reached the terminal, so this gate saw nothing:\n{}", terminal.said);
    terminal.said
}

#[test]
fn gate_display_line_numbers_true_puts_a_gutter_on_a_code_block() {
    let fixture = Fixture::new("display-numbers-on");
    let provider = FakeProvider::start(vec![Reply::text(FENCED), Reply::text(FENCED)]);
    config(&fixture, &provider, "[display]\nline_numbers = true\n");

    let screen = terminal_screen(&fixture);
    assert!(
        has_gutter(&screen),
        "`display.line_numbers = true` drew no gutter on a terminal:\n{screen}"
    );

    let piped = fixture.cli_stdin(&["run", "show me some rust"], "").all();
    assert!(
        piped.contains("```rust") && !has_gutter(&piped),
        "a pipe should carry the block as plain Markdown without a gutter:\n{piped}"
    );
}

#[test]
fn control_the_same_block_has_no_gutter_when_the_key_is_off() {
    let fixture = Fixture::new("display-numbers-off");
    let provider = FakeProvider::start(vec![Reply::text(FENCED)]);
    config(&fixture, &provider, "[display]\nline_numbers = false\n");

    let screen = terminal_screen(&fixture);

    assert!(
        !has_gutter(&screen),
        "`display.line_numbers = false` numbered the block anyway:\n{screen}"
    );
}

#[test]
fn gate_an_unknown_code_theme_is_named_and_the_installed_ones_are_listed() {
    let fixture = Fixture::new("display-theme-unknown");
    let provider = FakeProvider::start(vec![Reply::text("Fine.")]);
    config(
        &fixture,
        &provider,
        "[display]\ncode_theme = \"dracula-but-misspelled\"\n",
    );

    let run = fixture.cli_stdin(&["run", "hello"], "");
    let screen = run.all();

    assert!(
        screen.contains("dracula-but-misspelled"),
        "the operator's own value was not quoted back:\n{screen}"
    );
    assert!(
        screen.contains("is not an installed theme, so code blocks are drawn with `base16-ocean.dark`"),
        "the operator was not told the name is unknown and what is drawn instead:\n{screen}"
    );
    assert!(
        screen.contains("base16-mocha.dark"),
        "the operator was told the name was wrong and not what the installed ones \
         are:\n{screen}"
    );
    assert!(
        screen.contains("resolute config set display.code_theme"),
        "no way out was given:\n{screen}"
    );
    assert!(
        run.ok && screen.contains("Fine."),
        "an unknown theme stopped the session instead of falling back to the default:\n{screen}"
    );
    assert_eq!(
        screen.matches("is not an installed theme").count(),
        1,
        "the notice was said more than once:\n{screen}"
    );
    let notice = screen.lines().find(|line| line.contains("is not an installed theme")).unwrap_or_default();
    assert!(
        notice.contains("Set one with") && !notice.contains('?'),
        "the notice reached the screen broken, its line breaks drawn as `?`: {notice}"
    );
}

#[test]
fn control_an_installed_theme_draws_no_notice_at_all() {
    let fixture = Fixture::new("display-theme-known");
    let provider = FakeProvider::start(vec![Reply::text("Fine.")]);
    config(
        &fixture,
        &provider,
        "[display]\ncode_theme = \"base16-mocha.dark\"\n",
    );

    let run = fixture.cli_stdin(&["run", "hello"], "");
    let screen = run.all();

    assert!(
        screen.contains("Fine."),
        "the session did not run:\n{screen}"
    );
    assert!(
        !screen.contains("is not an installed theme"),
        "an installed theme was reported as unknown:\n{screen}"
    );
    assert!(
        resolute::cli::ui::markdown::theme_names().contains(&"base16-mocha.dark"),
        "the fixture named a theme that is not installed, so the control is \
         checking the wrong thing: {:?}",
        resolute::cli::ui::markdown::theme_names()
    );
}
