mod common;

use common::{FakeProvider, Fixture, Reply};

fn config(provider: &FakeProvider) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"tk-gate-bashprompt-0001\"\n",
        provider.base_url()
    )
}

fn prompt_for(tag: &str, command: &str) -> String {
    let fixture = Fixture::new(tag);
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &format!("{{\"command\":\"{command}\"}}")),
        Reply::text("Finished."),
    ]);
    fixture.write_config(&config(&provider));
    let run = fixture.cli_stdin(&["run", "do the thing"], "n\n");
    let screen = format!("{}{}", run.stdout, run.stderr);
    assert!(
        screen.contains("PERMISSION REQUIRED"),
        "no prompt was raised for `{command}`, so this gate measured nothing: {screen}"
    );
    screen
}

fn sandbox_row(screen: &str) -> String {
    screen
        .lines()
        .find(|line| line.trim_start().starts_with("Sandbox:"))
        .unwrap_or_else(|| panic!("the prompt has no sandbox row: {screen}"))
        .trim()
        .to_string()
}

#[test]
fn a_bash_write_prompt_names_the_target_it_is_asking_about() {
    let screen = prompt_for("bash-prompt-target", "echo hello > notes.txt");
    let row = sandbox_row(&screen);

    assert!(
        row.contains("notes.txt"),
        "the prompt did not name the file being written: {row}"
    );
    assert!(
        !row.contains("no filesystem path"),
        "the prompt claimed there was no path while enforcing on one: {row}"
    );
}

#[test]
fn a_bash_command_with_no_visible_target_says_that_and_not_that_there_is_none() {
    let screen = prompt_for("bash-prompt-invisible", "echo hello > $OUT");
    let row = sandbox_row(&screen);

    assert!(
        row.contains("no path this check can read from the command text"),
        "the prompt did not say the target was invisible rather than absent: {row}"
    );
}

#[test]
fn a_bash_command_that_names_the_file_it_deletes_has_it_on_the_prompt() {
    let screen = prompt_for("bash-prompt-operand", "rm ./notes.txt");
    let row = sandbox_row(&screen);

    assert!(
        row.contains("./notes.txt"),
        "the prompt did not name the file the command deletes, so the operator is \
         deciding about a command whose target the screen does not show: {row}"
    );
}

#[test]
fn a_bare_name_a_command_deletes_is_on_the_prompt() {
    let screen = prompt_for("bash-prompt-bare", "rm notes.txt");
    let row = sandbox_row(&screen);

    assert!(
        row.contains("notes.txt") && !row.contains("no path this check can read"),
        "`rm` deletes every operand it is given, so a bare name is the file it deletes, \
         and the prompt did not show it: {row}"
    );
}

#[test]
fn a_path_taking_tool_still_shows_its_own_resolved_path() {
    let fixture = Fixture::new("bash-prompt-control");
    let outside = fixture.root.join("outside");
    std::fs::create_dir_all(&outside).expect("the directory");
    let file = outside.join("secrets.txt");
    std::fs::write(&file, "value = 1\n").expect("the file");

    let provider = FakeProvider::start(vec![
        Reply::tool("Read", &format!("{{\"path\":\"{}\"}}", file.display())),
        Reply::text("Read it."),
    ]);
    fixture.write_config(&config(&provider));
    let run = fixture.cli_stdin(&["run", "read the file"], "n\n");
    let screen = format!("{}{}", run.stdout, run.stderr);
    assert!(
        screen.contains("PERMISSION REQUIRED"),
        "no prompt for the read, so the control measured nothing: {screen}"
    );
    let row = sandbox_row(&screen);
    assert!(
        row.contains("secrets.txt"),
        "a path-taking tool stopped showing its path: {row}"
    );
}

#[test]
fn the_session_grant_line_does_not_repeat_its_own_duration() {
    let fixture = Fixture::new("bash-prompt-scope");
    let outside = fixture.root.join("outside");
    std::fs::create_dir_all(&outside).expect("the directory");
    let file = outside.join("secrets.txt");
    std::fs::write(&file, "value = 1\n").expect("the file");

    let provider = FakeProvider::start(vec![
        Reply::tool("Read", &format!("{{\"path\":\"{}\"}}", file.display())),
        Reply::text("Read it."),
    ]);
    fixture.write_config(&config(&provider));
    let run = fixture.cli_stdin(&["run", "read the file"], "n\n");
    let screen = format!("{}{}", run.stdout, run.stderr);

    let line = screen
        .lines()
        .find(|line| line.contains("Allow for this session"))
        .unwrap_or_else(|| panic!("a tool that names a path offers no session grant: {screen}"))
        .trim()
        .to_string();

    assert_eq!(
        line.matches("for this session").count(),
        1,
        "the grant line says `for this session` more than once: {line}"
    );
    assert!(
        line.contains("evidence:"),
        "the grant line does not say the scope that would be kept: {line}"
    );
}

#[test]
fn a_prompt_offers_a_session_grant_only_where_one_can_be_kept() {
    let screen = prompt_for("bash-prompt-session", "echo hello > notes.txt");
    assert!(
        !screen.contains("Grant for this session") && !screen.contains("Allow for this session"),
        "the prompt for a tool that names no path offers to keep a grant for the \
         session, and answering that way keeps nothing, so the operator is asked \
         again next turn having been told otherwise:\n{screen}"
    );
    assert!(
        screen.contains("y   Allow once"),
        "the prompt does not offer the answer that does work:\n{screen}"
    );
    assert!(
        screen.contains("N   Deny"),
        "the prompt does not offer the default:\n{screen}"
    );
}

#[test]
fn the_front_end_offers_the_same_answers_the_terminal_does() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("the crate sits two levels below the repository root");
    let page = std::fs::read_to_string(root.join("dashboard/src/components/PermissionAsk.tsx"))
        .expect("the page that puts a permission question to an operator");

    assert!(
        page.contains("ask.grantScope.length > 0"),
        "the page does not read whether a grant can be kept, so it offers to keep \
         one whatever the daemon said"
    );
    assert!(
        page.contains("!grantable"),
        "the page reads whether a grant can be kept and does not act on it"
    );
    assert!(
        !page.contains("No path named"),
        "the page explains a missing session answer with commentary the operator does not need"
    );

    let bundle =
        std::fs::read_to_string(root.join("crates/resolute/assets/dashboard/assets/index.js"))
            .expect("the bundle the daemon serves");
    assert!(
        bundle.contains("grantScope.length>0") || bundle.contains("grantScope.length > 0"),
        "the interface the daemon actually serves does not read whether a grant can \
         be kept, so what an operator receives is not what the source says"
    );
    assert!(
        !bundle.contains("No path named"),
        "the interface the daemon actually serves carries commentary about a missing answer"
    );
}

#[test]
fn a_session_answer_is_refused_where_there_is_no_scope_to_keep() {
    let source = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/daemon/perm.rs"),
    )
    .expect("the daemon's permission broker");
    assert!(
        source.contains("entry.grant_scope.is_empty() && answer == Answer::Session"),
        "the daemon takes a session answer for a call that has no scope to keep, so \
         a client that does not draw the page's own controls can send one and be \
         told it was kept"
    );
    assert!(
        source.contains("no scope to keep"),
        "the refusal does not name what is missing, so an operator reading it beside a \
         prompt that shows the path the command writes is told two things that cannot \
         both be true"
    );

    let prompt = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/cli/ui/permission.rs"),
    )
    .expect("the terminal prompt");
    assert!(
        prompt.contains("(Some(PromptAnswer::Session | PromptAnswer::Folder), false, _) => Some(PromptAnswer::Once)"),
        "the terminal takes a key it does not draw, so typing it answers something \
         the prompt never offered"
    );
}
