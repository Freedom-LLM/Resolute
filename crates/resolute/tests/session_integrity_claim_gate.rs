mod common;

use std::os::unix::fs::PermissionsExt;

use common::Fixture;

const ID: &str = "s_verify1234";

fn plant(fixture: &Fixture) -> std::path::PathBuf {
    let dir = fixture.home().join("sessions").join(ID);
    std::fs::create_dir_all(&dir).expect("the test creates the session directory");
    std::fs::write(
        dir.join("events.jsonl"),
        format!("{}\n", serde_json::json!({"seq":0,"ts":resolute::events::clock::iso8601(0),"session":ID,"type":"session_start","payload":{"project_path":"/w","model_id":"m","config_snapshot":{},"pid":1}})),
    )
    .expect("the test writes the log");
    dir
}

fn shut(path: &std::path::Path) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o000))
        .expect("the test sets permissions");
}

fn open_again(path: &std::path::Path) {
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
}

fn claims_no_loss(screen: &str, what: &str) {
    for lie in [
        "is gone",
        "no log left",
        "kept no event log",
        "There is no session",
    ] {
        assert!(
            !screen.contains(lie),
            "{what}: the record is present and could not be examined, and the \
             operator was told `{lie}` on the one command whose job is to say \
             whether the record is intact:\n{screen}"
        );
    }
    assert!(
        screen.contains("could not be examined"),
        "{what}: the refusal does not say the record could not be examined, so \
         it says nothing an operator can act on:\n{screen}"
    );
    assert!(
        screen.contains("Whether the record"),
        "{what}: the refusal does not say what is unanswered, which is the whole \
         of what this command is for:\n{screen}"
    );
    assert!(
        !screen.contains("Nothing sent with this call"),
        "{what}: an operator at a terminal was told about a call they did not \
         send, in words written for an MCP client:\n{screen}"
    );
}

#[test]
fn a_session_that_cannot_be_examined_is_not_reported_as_one_that_kept_no_log() {
    let fixture = Fixture::new("verifydir");
    let dir = plant(&fixture);
    shut(&dir);

    let run = fixture.cli(&["sessions", "verify", ID]);
    let screen = run.all();
    let code = run.code();
    open_again(&dir);

    claims_no_loss(&screen, "the session directory at mode 000");
    assert_eq!(
        code,
        i32::from(resolute::cli::Exit::PermissionDenied.code()),
        "a script cannot tell `checked, and the record is absent` from `never got \
         to look`, because both exit the same way:\n{screen}"
    );
}

#[test]
fn a_sessions_directory_that_cannot_be_examined_is_not_reported_as_no_such_session() {
    let fixture = Fixture::new("verifyparent");
    let dir = plant(&fixture);
    let parent = fixture.home().join("sessions");
    shut(&parent);

    let run = fixture.cli(&["sessions", "verify", ID]);
    let screen = run.all();
    let code = run.code();
    open_again(&parent);
    open_again(&dir);

    claims_no_loss(&screen, "the sessions directory at mode 000");
    assert_eq!(
        code,
        i32::from(resolute::cli::Exit::PermissionDenied.code()),
        "an unanswered integrity question exited as an answered one:\n{screen}"
    );
}

#[test]
fn a_session_that_genuinely_kept_no_log_is_still_told_so() {
    let fixture = Fixture::new("verifyempty");
    let dir = fixture.home().join("sessions").join(ID);
    std::fs::create_dir_all(&dir).expect("the test creates the session directory");

    let run = fixture.cli(&["sessions", "verify", ID]);
    let screen = run.all();
    assert!(
        screen.contains("kept no event log"),
        "a session that really has no log was not told so, so the fix has \
         swallowed the true case with the false one:\n{screen}"
    );
    assert!(
        run.ok,
        "a complete and correct answer exited as a failure, so a loop over every \
         session reports one that is fine as broken:\n{screen}"
    );
    assert!(
        run.stdout.contains("kept no event log"),
        "the answer went to the error stream:\n{screen}"
    );
}

#[test]
fn a_session_that_does_not_exist_is_still_told_so() {
    let fixture = Fixture::new("verifynosuch");
    std::fs::create_dir_all(fixture.home().join("sessions"))
        .expect("the test creates the sessions directory");

    let run = fixture.cli(&["sessions", "verify", "s_nosuch00000"]);
    let screen = run.all();
    assert!(
        screen.contains("There is no session"),
        "a session that really is absent was not reported absent:\n{screen}"
    );
    assert_eq!(
        run.code(),
        i32::from(resolute::cli::Exit::NotFound.code()),
        "a session the caller named wrongly is not told apart from a machine \
         that could not answer:\n{screen}"
    );
}
