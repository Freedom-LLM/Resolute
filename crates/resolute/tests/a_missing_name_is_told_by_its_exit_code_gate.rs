use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_resolute");
const NOT_FOUND: i32 = 5;

fn exit_of(args: &[&str]) -> (Option<i32>, String) {
    let root = resolute::storage::scratch::root().join(format!("missing-name-exit-{}", resolute::session::live::new_id()));
    let (home, project) = (root.join("home"), root.join("project"));
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&project).unwrap();
    let out = Command::new(BIN)
        .args(args)
        .env("RESOLUTE_HOME", &home)
        .env("NO_COLOR", "1")
        .current_dir(&project)
        .stdin(Stdio::null())
        .output()
        .expect("the binary runs");
    let _ = std::fs::remove_dir_all(&root);
    (out.status.code(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

#[test]
fn removing_a_signing_key_that_is_not_there_exits_as_not_found() {
    let (code, said) = exit_of(&["keys", "remove", "no-such-key"]);
    assert_eq!(code, Some(NOT_FOUND), "a missing signing key was not told by the not-found exit: {said}");
}

#[test]
fn removing_a_memory_topic_that_is_not_there_exits_as_not_found() {
    let (code, said) = exit_of(&["memory", "remove", "no-such-topic"]);
    assert_eq!(code, Some(NOT_FOUND), "a missing memory topic was not told by the not-found exit: {said}");
}

#[test]
fn control_a_name_that_cannot_be_a_signing_key_is_not_called_missing() {
    let (code, said) = exit_of(&["keys", "remove", "../outside"]);
    assert!(code.is_some_and(|code| code != 0 && code != NOT_FOUND), "a name that cannot be a key was called missing rather than refused: {code:?} {said}");
}

#[test]
fn control_a_name_that_cannot_be_a_memory_topic_is_not_called_missing() {
    let (code, said) = exit_of(&["memory", "remove", "../invalid"]);
    assert_eq!(code, Some(1), "a name that cannot be a topic was called missing rather than refused: {said}");
}
