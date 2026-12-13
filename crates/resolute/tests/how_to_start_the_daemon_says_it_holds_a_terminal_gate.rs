mod common;

use common::Fixture;

#[test]
fn gate_the_way_to_start_the_daemon_says_it_holds_the_terminal_it_runs_in() {
    let fixture = Fixture::new("daemon-start-advice");
    fixture.write_config("[dashboard]\nenabled = false\n");
    let out = std::process::Command::new(common::BIN)
        .args(["automations"])
        .current_dir(fixture.project())
        .env("RESOLUTE_HOME", fixture.home())
        .env("XDG_CONFIG_HOME", fixture.root.join("no-units"))
        .env("NO_COLOR", "1")
        .stdin(std::process::Stdio::null())
        .output()
        .expect("the binary runs");
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    println!("{said}");
    assert!(said.contains("resolute daemon start"), "the advice is not given at all: {said}");
    assert!(
        said.contains("second terminal") && said.contains("foreground"),
        "the operator is not told the daemon takes the terminal it is started in: {said}"
    );
    assert!(
        said.contains("`resolute run` starts it in the background"),
        "the operator is not told a run starts the daemon by itself: {said}"
    );
}

#[test]
fn a_daemon_a_run_starts_works_from_the_home_directory_as_the_unit_does_not_from_the_project() {
    let provider = common::FakeProvider::start(vec![common::Reply::text("On it.")]);
    let fixture = Fixture::new("daemon-start-workdir");
    fixture.write_config(&format!(
        "[dashboard]\nenabled = false\n\n[daemon]\nshutdown_grace_secs = 1\n\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
    let user_home = fixture.root.join("user-home");
    std::fs::create_dir_all(&user_home).unwrap();
    let out = std::process::Command::new(common::BIN)
        .args(["run", "--detach", "--no-setup"])
        .current_dir(fixture.project())
        .env("RESOLUTE_HOME", fixture.home())
        .env("HOME", &user_home)
        .env("NO_COLOR", "1")
        .stdin(std::process::Stdio::null())
        .output()
        .expect("the binary runs");
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let pid: i32 = common::reads::absent_or_read(&resolute::storage::Layout::at(fixture.home()).pid())
        .trim()
        .parse()
        .unwrap_or_else(|_| panic!("the run started no daemon to look at: {said}"));
    let workdir = std::fs::read_link(format!("/proc/{pid}/cwd")).expect("the daemon's working directory");
    let _ = std::process::Command::new(common::BIN)
        .args(["daemon", "stop"])
        .env("RESOLUTE_HOME", fixture.home())
        .stdin(std::process::Stdio::null())
        .output();
    assert_ne!(
        std::fs::canonicalize(fixture.project()).unwrap(),
        std::fs::canonicalize(&user_home).unwrap(),
        "the control failed: the project and the home directory are the same place"
    );
    assert_eq!(
        std::fs::canonicalize(&workdir).unwrap(),
        std::fs::canonicalize(&user_home).unwrap(),
        "the daemon a run started works from the project it was typed in, so an agent a platform message or a schedule wakes works there, and from the home directory when systemd starts it"
    );
}
