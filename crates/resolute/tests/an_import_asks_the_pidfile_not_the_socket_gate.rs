mod common;
#[path = "common/enforcement.rs"]
mod enforcement;

use common::Fixture;
use std::os::unix::process::CommandExt;

fn an_archive_and_an_occupied_destination(tag: &str) -> (Fixture, String, std::path::PathBuf) {
    let fixture = Fixture::new(tag);
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:1\"\n");
    let target = fixture.home().join("bundle.tar.gz");
    let said = fixture.cli(&["export", target.to_str().expect("a target path")]).all();
    assert!(target.is_file(), "the export wrote nothing, so nothing below is about an archive:\n{said}");
    let dest = fixture.root.join("occupied");
    std::fs::create_dir_all(&dest).unwrap();
    std::fs::write(dest.join("config.toml"), "").unwrap();
    (fixture, target.display().to_string(), dest)
}

#[test]
fn an_idle_socket_with_no_daemon_behind_it_lets_the_import_run() {
    let (fixture, archive, dest) = an_archive_and_an_occupied_destination("import-idle-socket");
    let systemd_holds = std::os::unix::net::UnixListener::bind(dest.join("resolute.sock")).expect("a listening socket in place of systemd's");
    let run = fixture.cli(&["import", &archive, "--into", dest.to_str().unwrap(), "--force"]);
    drop(systemd_holds);
    let out = run.all();
    println!("{out}");
    assert!(
        out.contains("Restored"),
        "an idle socket with no daemon behind it was taken for a running daemon, so the import refuses for ever:\n{out}"
    );
    assert_eq!(run.code(), 0, "{out}");
}

#[test]
fn a_live_pidfile_with_no_socket_refuses_the_import() {
    let (fixture, archive, dest) = an_archive_and_an_occupied_destination("import-live-pidfile");
    let mut stand_in = std::process::Command::new("sleep")
        .arg0("resolute-stand-in")
        .arg("60")
        .spawn()
        .expect("a stand-in daemon process");
    std::fs::write(dest.join(resolute::storage::PID_FILE), stand_in.id().to_string()).unwrap();
    let run = fixture.cli(&["import", &archive, "--into", dest.to_str().unwrap(), "--force"]);
    let _ = stand_in.kill();
    let _ = stand_in.wait();
    let out = run.all();
    println!("{out}");
    assert!(out.contains("A daemon") && out.contains("Nothing was imported"), "a live pidfile did not refuse the import:\n{out}");
    assert!(dest.join("config.toml").is_file(), "the refused import still set the destination aside");
    assert_ne!(run.code(), 0, "{out}");
}

#[test]
fn a_socket_systemd_listens_on_refuses_the_import_over_its_data_root() {
    if !std::path::Path::new("/run/systemd/system").is_dir() {
        enforcement::stood_down("an import beside a listening systemd socket unit", Some("this host was not booted with systemd"), "this gate on a host booted with systemd");
        return;
    }
    let (fixture, archive, dest) = an_archive_and_an_occupied_destination("import-systemd-socket");
    let tools = fixture.root.join("tools");
    let config = fixture.root.join("config");
    let units = config.join("systemd").join("user");
    std::fs::create_dir_all(&tools).unwrap();
    std::fs::create_dir_all(&units).unwrap();
    let unit = resolute::setup::systemd::unit_name_for(&resolute::storage::Layout::at(&dest));
    std::fs::write(units.join(format!("{unit}.socket")), "[Socket]\n").unwrap();
    std::fs::write(tools.join("systemctl"), "#!/bin/sh\nexit 0\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(tools.join("systemctl"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let out = common::processes::Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(["import", &archive, "--into", dest.to_str().unwrap(), "--force"])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .env("XDG_CONFIG_HOME", &config)
            .env("PATH", format!("{}:{}", tools.display(), std::env::var("PATH").unwrap_or_default()))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the binary runs"),
    )
    .output()
    .expect("the import finishes");
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    println!("{said}");
    assert!(
        said.contains("Nothing was imported") && said.contains(&format!("{unit}.socket")),
        "an import set aside a data root that systemd's socket unit listens in, and the unit then listens in the set-aside copy:\n{said}"
    );
    assert!(dest.join("config.toml").is_file(), "the refused import still set the destination aside");
    assert_ne!(out.status.code(), Some(0), "{said}");
}

#[test]
fn an_import_refuses_a_data_root_whose_start_lock_is_held() {
    let (fixture, archive, dest) = an_archive_and_an_occupied_destination("import-start-lock");
    let starting = resolute::daemon::pidfile::StartLock::claim_the_start(&dest.join(resolute::storage::PID_FILE)).expect("the start lock");
    let run = fixture.cli(&["import", &archive, "--into", dest.to_str().unwrap(), "--force"]);
    drop(starting);
    let out = run.all();
    println!("{out}");
    assert!(
        out.contains("running or starting") && out.contains("Nothing was imported"),
        "an import set aside a data root while a daemon was starting on it or another import held it:\n{out}"
    );
    assert!(dest.join("config.toml").is_file(), "the refused import still set the destination aside");
    assert_ne!(run.code(), 0, "{out}");
}

#[test]
fn a_second_import_into_an_empty_destination_waits_for_the_first() {
    let (fixture, archive, _) = an_archive_and_an_occupied_destination("import-two-at-once");
    let dest = fixture.root.join("fresh");
    std::fs::create_dir_all(&dest).unwrap();
    let first = resolute::daemon::pidfile::StartLock::claim_the_start(&dest.join(resolute::storage::PID_FILE)).expect("the start lock");
    let run = fixture.cli(&["import", &archive, "--into", dest.to_str().unwrap()]);
    drop(first);
    let out = run.all();
    println!("{out}");
    assert!(
        out.contains("another import into it is under way") && out.contains("Nothing was imported"),
        "a second import into a destination the first was writing was not told another import holds it:\n{out}"
    );
    assert!(!dest.join("config.toml").exists(), "the second import wrote into the destination the first was writing");
    let alone = fixture.cli(&["import", &archive, "--into", dest.to_str().unwrap()]);
    assert_eq!(alone.code(), 0, "the control failed: an import into a destination holding only its start lock did not run:\n{}", alone.all());
}

#[test]
fn an_import_waiting_for_its_confirmation_holds_the_start() {
    let fixture = Fixture::new("import-holds-the-start");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:1\"\n[hooks.custom.imported]\nevent = \"session_start\"\ncommand = \"bash /does/not/need/to/exist.sh\"\n");
    let target = fixture.home().join("bundle.tar.gz");
    let said = fixture.cli(&["export", target.to_str().expect("a target path")]).all();
    assert!(target.is_file(), "the export wrote nothing, so nothing below is about an archive:\n{said}");
    let dest = fixture.root.join("asked");
    std::fs::create_dir_all(&dest).unwrap();
    let mut asking = common::processes::Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(["import", target.to_str().unwrap(), "--into", dest.to_str().unwrap()])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("the binary runs"),
    );
    let typed = asking.take_stdin().expect("the import's input");
    let mut lines = std::io::BufRead::lines(std::io::BufReader::new(asking.take_stdout().expect("the import's output")));
    let asked = lines.by_ref().map_while(Result::ok).any(|line| line.contains("type 'I understand'"));
    assert!(asked, "the control failed: the import did not ask for its confirmation");
    let meanwhile = resolute::daemon::pidfile::StartLock::claim_the_start(&dest.join(resolute::storage::PID_FILE)).map(drop);
    drop(typed);
    let finished = asking.wait().expect("the import finishes");
    assert!(meanwhile.is_err(), "a daemon could start on the destination while the import waited to write it");
    assert!(!finished.success(), "the control failed: an import with no confirmation went ahead");
    assert!(std::fs::read_dir(&dest).unwrap().next().is_none(), "a declined import left its start lock in the destination it found empty");
}

fn an_import_cut_short(tag: &str, limit: libc::rlim_t) -> (std::process::Output, std::path::PathBuf, Fixture) {
    let fixture = Fixture::new(tag);
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:1\"\n");
    std::fs::create_dir_all(fixture.home().join("notes")).unwrap();
    std::fs::write(fixture.home().join("notes").join("long.md"), "a long note\n".repeat(40_000)).unwrap();
    let target = fixture.root.join("bundle.tar.gz");
    let said = fixture.cli(&["export", target.to_str().expect("a target path")]).all();
    assert!(target.is_file(), "the export wrote nothing, so nothing below is about an archive:\n{said}");
    let dest = fixture.root.join("occupied");
    std::fs::create_dir_all(&dest).unwrap();
    std::fs::write(dest.join("config.toml"), "# the operator's own\n").unwrap();
    let mut command = std::process::Command::new(common::BIN);
    command
        .args(["import", target.to_str().unwrap(), "--into", dest.to_str().unwrap(), "--force"])
        .current_dir(fixture.project())
        .env("RESOLUTE_HOME", fixture.home())
        .env("NO_COLOR", "1")
        .stdin(std::process::Stdio::null());
    // SAFETY: signal and setrlimit are async-signal-safe; they cap the size of a file this child may write
    // and turn the signal for crossing it into a write error, as a full disk would.
    unsafe {
        command.pre_exec(move || {
            libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
            let cap = libc::rlimit { rlim_cur: limit, rlim_max: limit };
            libc::setrlimit(libc::RLIMIT_FSIZE, &cap);
            Ok(())
        });
    }
    let out = command.output().expect("the binary runs");
    (out, dest, fixture)
}

#[test]
fn an_import_that_fails_partway_puts_the_data_root_it_replaced_back() {
    let (control, control_dest, _held) = an_import_cut_short("import-whole", libc::RLIM_INFINITY);
    let control_said = format!("{}{}", String::from_utf8_lossy(&control.stdout), String::from_utf8_lossy(&control.stderr));
    assert_eq!(control.status.code(), Some(0), "the control failed: an import with room to write did not succeed:\n{control_said}");
    assert!(control_dest.join("notes").join("long.md").is_file(), "the control failed: the long note was not imported:\n{control_said}");

    let (out, dest, _fixture) = an_import_cut_short("import-cut-short", 64 * 1024);
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert_ne!(out.status.code(), Some(0), "the control failed: the import did not fail partway:\n{said}");
    assert_eq!(
        common::reads::absent_or_read(&dest.join("config.toml")),
        "# the operator's own\n",
        "an import that failed partway left a half-restored data root where the operator's was, and said:\n{said}"
    );
    assert!(said.contains("back where it was"), "an import that failed partway does not say the data root it replaced is back:\n{said}");
}
