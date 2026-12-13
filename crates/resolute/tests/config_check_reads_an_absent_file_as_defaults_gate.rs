fn scratch(tag: &str) -> std::path::PathBuf {
    let dir = resolute::storage::scratch::root().join(format!(
        "config-check-{tag}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    dir
}

struct Answer {
    code: i32,
    out: String,
    err: String,
}

impl Answer {
    fn all(&self) -> String {
        format!("{}{}", self.out, self.err)
    }
}

fn config_check(home: &std::path::Path, cwd: &std::path::Path) -> Answer {
    let run = std::process::Command::new(env!("CARGO_BIN_EXE_resolute"))
        .args(["config", "check"])
        .current_dir(cwd)
        .env("RESOLUTE_HOME", home)
        .env("NO_COLOR", "1")
        .stdin(std::process::Stdio::null())
        .output()
        .expect("the binary did not run");
    Answer {
        code: run.status.code().expect("a signal ended `config check`"),
        out: String::from_utf8_lossy(&run.stdout).to_string(),
        err: String::from_utf8_lossy(&run.stderr).to_string(),
    }
}

#[test]
fn a_machine_with_no_configuration_file_is_told_the_defaults_are_in_force() {
    let dir = scratch("absent");
    let home = dir.join("home");
    let cwd = dir.join("work");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&cwd).unwrap();

    let answer = config_check(&home, &cwd);
    assert_eq!(
        answer.code,
        0,
        "a configuration file nobody has written yet ends `config check` with {}:\n{}",
        answer.code,
        answer.all()
    );
    assert!(
        !answer.all().contains("error:"),
        "a file that is legitimately absent is reported as an error:\n{}",
        answer.all()
    );
    assert!(
        answer.out.contains("no configuration file")
            && answer.out.contains(&home.join("config.toml").display().to_string()),
        "the answer does not say the file is absent and name where it would go:\n{}",
        answer.out
    );
}

#[test]
fn a_configuration_file_that_cannot_be_read_is_an_error_that_names_it() {
    let dir = scratch("unreadable");
    let home = dir.join("home");
    let cwd = dir.join("work");
    std::fs::create_dir_all(home.join("config.toml")).unwrap();
    std::fs::create_dir_all(&cwd).unwrap();

    let answer = config_check(&home, &cwd);
    assert_ne!(
        answer.code, 0,
        "a configuration file that cannot be read ends `config check` with success:\n{}",
        answer.all()
    );
    assert!(
        answer.err.contains("error:")
            && answer
                .err
                .contains(&home.join("config.toml").display().to_string()),
        "the refusal does not name the file it could not read:\n{}",
        answer.err
    );
}

#[test]
fn a_setting_held_back_with_no_configuration_file_points_at_the_warning() {
    let dir = scratch("held");
    let home = dir.join("home");
    let cwd = dir.join("work");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(cwd.join(".resolute")).unwrap();
    std::fs::write(cwd.join(".resolute/config.toml"), b"sandbox = false\n").unwrap();

    let answer = config_check(&home, &cwd);
    assert_eq!(
        answer.code,
        resolute::cli::Exit::Config.code() as i32,
        "a held-back setting ends `config check` with {}:\n{}",
        answer.code,
        answer.all()
    );
    assert!(
        answer.err.contains("Each warning names the file that set it"),
        "the verdict sends the operator to a file that is not there:\n{}",
        answer.err
    );
    assert!(
        !answer
            .err
            .contains(&format!("in {}", home.join("config.toml").display())),
        "the verdict names a file that does not exist:\n{}",
        answer.err
    );
}
