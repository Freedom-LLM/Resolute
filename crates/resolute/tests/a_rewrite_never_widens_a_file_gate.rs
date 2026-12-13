use std::os::unix::fs::PermissionsExt;

fn scratch(tag: &str) -> std::path::PathBuf {
    let dir = resolute::storage::scratch::root().join(format!(
        "rewrite-mode-{tag}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a working directory");
    dir
}

fn mode_of(path: &std::path::Path) -> u32 {
    std::fs::metadata(path)
        .expect("the file is there to read a mode from")
        .permissions()
        .mode()
        & 0o7777
}

fn write_at(path: &std::path::Path, body: &str, mode: u32) {
    std::fs::write(path, body).expect("a file to rewrite");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
        .expect("the mode an operator chose");
}

#[test]
fn a_setting_written_into_a_configuration_leaves_its_mode_alone() {
    let dir = scratch("set");
    let config = dir.join("config.toml");
    write_at(&config, "max_turns = 3\n", 0o600);

    resolute::config::edit::set(
        &config,
        "dashboard.port",
        resolute::config::edit::Setting::Int(1776),
    )
    .expect("the key is written");

    assert!(
        std::fs::read_to_string(&config)
            .expect("the rewritten file")
            .contains("1776"),
        "the walk below measures a file the rewrite never touched"
    );
    assert_eq!(
        mode_of(&config),
        0o600,
        "writing a setting replaced the file with one the process umask decided, so \
         a configuration an operator closed to their own account is readable by \
         every account on the machine afterwards"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_configuration_an_operator_opened_is_closed_when_it_is_rewritten() {
    let dir = scratch("keep");
    let config = dir.join("config.toml");
    write_at(&config, "max_turns = 3\n", 0o644);

    resolute::config::edit::set(
        &config,
        "max_turns",
        resolute::config::edit::Setting::Int(9),
    )
    .expect("the key is written");

    assert_eq!(
        mode_of(&config),
        0o600,
        "rewriting configuration authority left it readable by other accounts"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_credential_written_into_a_file_left_open_closes_it() {
    let dir = scratch("secret");
    let config = dir.join("config.toml");
    let secrets = dir.join("secrets.toml");
    write_at(&config, "max_turns = 3\n", 0o600);
    write_at(&secrets, "", 0o644);

    resolute::config::edit::set_secret(
        &config,
        &secrets,
        "model.api_key",
        "model.api_key",
        "a-value-nobody-else-may-read",
    )
    .expect("the credential is written");

    assert_eq!(
        mode_of(&secrets),
        0o600,
        "a credential was written into a file every account on the machine can \
         read, because the rewrite kept the mode it found instead of taking the \
         narrower one it was asked for"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_rule_takes_whichever_mode_is_narrower() {
    use resolute::config::edit::narrower_of;
    assert_eq!(narrower_of(Some(0o600), Some(0o644)), Some(0o600));
    assert_eq!(narrower_of(Some(0o644), Some(0o600)), Some(0o600));
    assert_eq!(
        narrower_of(Some(0o600), None),
        Some(0o600),
        "a file that does not exist yet is created at the mode it was asked for"
    );
    assert_eq!(
        narrower_of(None, Some(0o600)),
        Some(0o600),
        "a rewrite with no mode of its own keeps the one the file already had"
    );
    assert_eq!(
        narrower_of(None, None),
        None,
        "a new file nobody named a mode for is left to the process default"
    );
}

#[test]
fn a_configuration_written_for_the_first_time_is_not_left_to_the_umask() {
    let dir = scratch("fresh");
    let config = dir.join("config.toml");
    assert!(
        !config.exists(),
        "the walk below measures a file that was already there"
    );

    resolute::config::edit::set(
        &config,
        "max_turns",
        resolute::config::edit::Setting::Int(5),
    )
    .expect("the key is written");

    let written = mode_of(&config);
    assert_eq!(
        written & 0o022,
        0,
        "a configuration written for the first time came out group- or \
         world-writable at {written:o}, so on a host whose accounts share a group \
         another account can decide this one's sandbox, its hooks and its \
         allowlists"
    );
    assert_eq!(
        written,
        0o600,
        "a configuration written for the first time takes a mode the daemon's own \
         sweep does not agree with, so the same file has two answers depending on \
         which of them wrote it"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_credential_file_written_for_the_first_time_is_closed() {
    let dir = scratch("freshsecret");
    let config = dir.join("config.toml");
    let secrets = dir.join("secrets.toml");

    resolute::config::edit::set_secret(
        &config,
        &secrets,
        "model.api_key",
        "model.api_key",
        "a-value-nobody-else-may-read",
    )
    .expect("the credential is written");

    assert_eq!(
        mode_of(&secrets),
        0o600,
        "a credential file created by this write is open to accounts other than \
         the operator's"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn configuration_authority_is_private_even_without_a_credential() {
    use resolute::storage::perms::{Class, class_for_a_configuration};

    let dir = scratch("openedconfig");
    let config = dir.join("config.toml");
    std::fs::write(&config, "sandbox = true\n").unwrap();
    assert_eq!(
        class_for_a_configuration(&config),
        Class::Private,
        "configuration authority was treated as shareable"
    );
    std::fs::write(&config, "[model]\napi_key = \"sk-typed-by-hand-0001\"\n").unwrap();
    assert_eq!(
        class_for_a_configuration(&config),
        Class::Private,
        "a configuration an operator typed a credential into is left readable by every \
         account on the machine"
    );
}

#[test]
fn a_credential_written_into_a_configuration_closes_it_as_it_is_written() {
    let dir = scratch("freshcred");
    let config = dir.join("config.toml");
    assert!(
        !config.exists(),
        "the walk measures a file that was already there"
    );

    resolute::config::edit::set(
        &config,
        "model.api_key",
        resolute::config::edit::Setting::Str("a-value-nobody-else-may-read".into()),
    )
    .expect("the key is written");

    assert_eq!(
        mode_of(&config),
        0o600,
        "a configuration written with a credential in it is created readable by \
         every account on the machine, and nothing closes it until something else \
         sweeps the directory"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
