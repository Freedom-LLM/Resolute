mod common;
use common::Fixture;
use std::io::Write;

fn piped_at_once(fixture: &Fixture, args: &[&str], answers: &str) -> String {
    let mut child = common::processes::Owned::adopt(std::process::Command::new(common::BIN)
        .args(common::answering_on_stdin(args))
        .current_dir(fixture.project())
        .env("RESOLUTE_HOME", fixture.home())
        .env("NO_COLOR", "1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("the binary runs"));
    child.take_stdin().expect("its input").write_all(answers.as_bytes()).expect("the answers are written");
    let out = child.output().expect("setup finishes once its input ends");
    format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

#[test]
fn a_key_piped_after_other_answers_is_read_from_the_same_input() {
    let fixture = Fixture::new("piped-key");
    let said = piped_at_once(&fixture, &["setup", "model"], "1\n1\n2\npiped-key-0123456789abcdef\nsome/model\nn\n");
    assert!(
        !said.contains("No terminal to answer from"),
        "a key piped into setup after the answers before it was not read, so a scripted install cannot configure a model: {said}"
    );
    let secrets = common::reads::must_read(&fixture.home().join("secrets.toml"));
    assert!(secrets.contains("piped-key-0123456789abcdef"), "the piped key was not stored in the secrets file: {said}");
    assert!(!said.contains("piped-key-0123456789abcdef"), "the piped key was shown: {said}");
}

#[test]
fn a_user_password_reset_refuses_piped_input() {
    let fixture = Fixture::new("piped-password");
    let said = piped_at_once(&fixture, &["setup", "credentials"], "a long enough passphrase\na long enough passphrase\n");
    assert!(said.contains("TTY") && said.contains("operator"), "{said}");
    assert!(!fixture.home().join("admin_password.json").exists());
}
