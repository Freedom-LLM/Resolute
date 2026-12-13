#[path = "common/enforcement.rs"]
mod enforcement;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::os::unix::fs::{PermissionsExt, symlink};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let path = resolute::storage::scratch::root().join(format!("unit-refresh-{}-{}", std::process::id(), resolute::session::live::new_id()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.0.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }
    fn script(&self, name: &str, text: &str) {
        let path = self.write(name, text);
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    fn command(&self, program: &str) -> Command {
        let mut command = Command::new(program);
        command.env("PATH", format!("{}:{}", self.0.display(), std::env::var("PATH").unwrap()))
            .env("CALLS", self.0.join("calls")).env("UNITS", self.0.join("units"));
        command
    }
    fn calls(&self) -> String {
        match std::fs::read_to_string(self.0.join("calls")) {
            Ok(text) => text,
            Err(why) if why.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(why) => panic!("the record of calls could not be read: {why}"),
        }
    }
}
impl Drop for Fixture { fn drop(&mut self) { std::fs::remove_dir_all(&self.0).ok(); } }
fn passed(output: Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "{stderr}");
    stderr
}
fn root() -> &'static Path { Path::new(env!("CARGO_MANIFEST_DIR")) }

#[test]
fn an_upgrade_refreshes_units_without_enabling_disabled_services() {
    for binary in ["/usr/bin/resolute", env!("CARGO_BIN_EXE_resolute")] {
        let f = Fixture::new();
        let text = format!("[Unit]\nDescription=operator\n[Service]\nExecStart={binary} daemon start\nEnvironment=RESOLUTE_HOME=/data/custom\nRestrictSUIDSGID=true\n[Install]\nWantedBy=default.target\n");
        for name in ["resolute", "resolute-0123abcd", "resolute-custom", "unrelated"] { f.write(&format!("units/{name}.service"), &text); }
        f.script("systemctl", "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$CALLS\"\ncase \"$*\" in\n *list-unit-files*) printf 'resolute.service enabled\\nresolute-0123abcd.service disabled\\nresolute-custom.service disabled\\nunrelated.service enabled\\n';;\n *FragmentPath*) for a; do case \"$a\" in *.service) printf '%s/%s\\n' \"$UNITS\" \"$a\";; esac; done;;\n *is-enabled*resolute.service) exit 0;;\n *is-enabled*) exit 1;;\nesac\n");
        let output = if binary == "/usr/bin/resolute" {
            f.command("sh").arg(root().join("packaging/refresh-user-units.sh")).arg(binary).output().unwrap()
        } else { f.command(binary).args(["setup", "systemd-refresh"]).output().unwrap() };
        passed(output);
        let service = f.0.join("units/resolute.service");
        let body = std::fs::read_to_string(&service).unwrap();
        assert!(!body.contains("RestrictSUIDSGID"));
        for retained in ["NotifyAccess=main", "FileDescriptorStoreMax=4", "Environment=RESOLUTE_UNIT=%N", "Environment=RESOLUTE_HOME=/data/custom", "Description=operator"] { assert!(body.contains(retained), "{body}"); }
        assert!(f.calls().contains("--user restart resolute.service --no-block"));
        assert!(!f.calls().contains("restart resolute-0123abcd") && !f.calls().contains("enable "));
        assert!(std::fs::read_to_string(f.0.join("units/unrelated.service")).unwrap().contains("RestrictSUIDSGID"));
        let backup = std::fs::read(service.with_extension("service.before-refresh")).unwrap();
        std::fs::write(&service, body.replace("NotifyAccess=main", "NotifyAccess=all").replace("FileDescriptorStoreMax=4", "FileDescriptorStoreMax=16") + "\n").unwrap();
        passed(f.command("sh").arg(root().join("packaging/refresh-user-units.sh")).args([binary, "resolute"]).output().unwrap());
        let kept = std::fs::read_to_string(&service).unwrap();
        assert!(kept.contains("NotifyAccess=all") && kept.contains("FileDescriptorStoreMax=16"));
        assert_eq!(std::fs::read(service.with_extension("service.before-refresh")).unwrap(), backup);
        let restarts = f.calls().matches("--user restart").count();
        passed(f.command("sh").arg(root().join("packaging/refresh-user-units.sh")).args([binary, "resolute-custom"]).output().unwrap());
        assert_eq!(f.calls().matches("--user restart").count(), restarts);
        let backup_path = service.with_extension("service.before-refresh");
        std::fs::remove_file(&backup_path).unwrap();
        std::fs::create_dir(&backup_path).unwrap();
        std::fs::write(&service, &text).unwrap();
        let blocked = f.command("sh").arg(root().join("packaging/refresh-user-units.sh")).arg(binary).output().unwrap();
        assert!(!blocked.status.success());
        assert!(String::from_utf8_lossy(&blocked.stderr).contains("not a regular backup"));
        assert_eq!(std::fs::read_to_string(&service).unwrap(), text);
        std::fs::write(&service, "[Service]\nExecStart=/moved/resolute daemon start\n").unwrap();
        let mismatch = f.command("sh").arg(root().join("packaging/refresh-user-units.sh")).arg(binary).output().unwrap();
        assert!(!mismatch.status.success());
        assert!(String::from_utf8_lossy(&mismatch.stderr).contains("ExecStart differs"));
    }
    println!("measured current unit migration, preserved operator settings and first backup, disabled services, no premature updater restart, and explicit moved-binary refusal");
}

#[test]
fn account_refresh_continues_after_failure_or_timeout_and_skips_uninstalled_accounts() {
    use std::os::unix::net::UnixListener;
    let f = Fixture::new();
    let uid = std::os::unix::fs::MetadataExt::uid(&std::fs::metadata(&f.0).unwrap());
    let runtime = f.0.join(format!("runtime/{uid}"));
    std::fs::create_dir_all(&runtime).unwrap();
    let _bus = UnixListener::bind(runtime.join("bus")).unwrap();
    let mut passwd = String::new();
    symlink(&f.0, f.0.join("home-prefix")).unwrap();
    for user in ["failed", "hung", "healthy", "empty", "empty-foreign", "linked", "linked-config", "foreign", "vendor"] {
        let home = if user == "healthy" { f.0.join("home-prefix/healthy") } else { f.0.join(user) };
        std::fs::create_dir_all(&home).unwrap();
        let account_uid = if matches!(user, "foreign" | "empty-foreign") { uid + 1 } else { uid };
        passwd.push_str(&format!("{user}:x:{account_uid}:{uid}::{}:/bin/sh\n", home.display()));
        if matches!(user, "failed" | "hung" | "healthy" | "foreign") { f.write(&format!("{user}/.config/systemd/user/resolute.service"), "[Service]\nExecStart=/usr/bin/resolute daemon start\n"); }
    }
    symlink(f.0.join("healthy/.config"), f.0.join("linked-config/.config")).unwrap();
    f.write("outside", "outside-value-must-stay-unread");
    std::fs::create_dir_all(f.0.join("linked/.config/systemd/user")).unwrap();
    symlink(f.0.join("outside"), f.0.join("linked/.config/systemd/user/resolute.service")).unwrap();
    std::fs::create_dir_all(f.0.join("vendor/.config/systemd/user/sockets.target.wants")).unwrap();
    symlink("/usr/lib/systemd/user/resolute.socket", f.0.join("vendor/.config/systemd/user/sockets.target.wants/resolute.socket")).unwrap();
    f.script("getent", &format!("#!/bin/sh\ncat <<'PASSWD'\n{passwd}PASSWD\n"));
    f.script("runuser", "#!/bin/sh\nprintf '[%s]' \"$@\" >> \"$CALLS\"\nprintf '\\n' >> \"$CALLS\"\ncase \"$2\" in failed) exit 1;; hung) exec sleep 60;; esac\n");
    let start = std::time::Instant::now();
    let output = f.command("sh").args(["-c", ". \"$1\"; restart_enabled_user_daemons \"$2\" \"$3\" 0.2s", "gate"])
        .arg(root().join("packaging/user-units.sh")).arg(f.0.join("runtime")).arg(env!("CARGO_BIN_EXE_resolute")).output().unwrap();
    let said = passed(output);
    assert!(start.elapsed() < std::time::Duration::from_secs(4));
    let calls = f.calls();
    assert_eq!(calls.lines().count(), 4, "{calls}");
    for name in ["failed", "hung", "healthy", "vendor"] {
        let line = calls.lines().find(|line| line.contains(&format!("[-u][{name}]"))).expect("an eligible account was not dispatched");
        let home = if name == "healthy" { f.0.join("home-prefix/healthy") } else { f.0.join(name) };
        assert!(line.starts_with(&format!("[-u][{name}][--][env][-i][HOME={}]", home.display())), "{line}");
        assert!(line.contains(&format!("[USER={name}][LOGNAME={name}][PATH=/usr/bin:/bin][XDG_RUNTIME_DIR={}]", runtime.display())), "{line}");
        assert!(line.contains(&format!("[DBUS_SESSION_BUS_ADDRESS=unix:path={}/bus]", runtime.display())), "{line}");
        assert!(line.ends_with("[/usr/bin/resolute][setup][systemd-refresh]"), "{line}");
    }
    for name in ["empty", "empty-foreign", "linked", "linked-config", "foreign"] { assert!(!calls.contains(&format!("[-u][{name}]"))); }
    assert!(said.contains("failed") && said.contains("hung") && said.contains("linked") && said.contains("foreign"));
    assert!(said.contains("Account linked-config:"), "the linked-config account was skipped silently: {said}");
    assert!(!said.contains("empty-foreign"), "a system account with no unit produced an ownership warning: {said}");
    assert_eq!(std::fs::read_to_string(f.0.join("outside")).unwrap(), "outside-value-must-stay-unread");
    let output = f.command("sh").args(["-c", ". \"$1\"; restart_enabled_user_daemons \"$2\" \"$3\"", "gate"])
        .arg(root().join("packaging/user-units.sh")).arg(f.0.join("offline")).arg(env!("CARGO_BIN_EXE_resolute")).output().unwrap();
    let said = passed(output);
    assert!(said.contains("healthy is offline") && said.contains("next daemon start"));
    assert_eq!(f.calls(), calls);
    println!("measured failing and hanging accounts, continued dispatch, vendor-unit enablement, offline notice, empty and unsafe homes without user execution");
}

#[test]
fn a_logged_out_users_own_start_repairs_the_unit_once() {
    let f = Fixture::new();
    let binary = env!("CARGO_BIN_EXE_resolute");
    let unit = f.write(".config/systemd/user/resolute.service", &format!("[Service]\nExecStart={binary} daemon start\nRestrictSUIDSGID=true\n"));
    f.script("systemctl", "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$CALLS\"\ncase \"$*\" in *InvocationID*) printf 'own-invocation\\n';; esac\n");
    passed(f.command("timeout").args(["-k", "1s", "10s", binary, "daemon", "start"])
        .env("HOME", &f.0).env("RESOLUTE_HOME", f.0.join(".resolute"))
        .env("XDG_CONFIG_HOME", f.0.join(".config"))
        .env("INVOCATION_ID", "own-invocation").env("RESOLUTE_UNIT", "resolute").output().unwrap());
    assert!(!std::fs::read_to_string(&unit).unwrap().contains("RestrictSUIDSGID"));
    assert!(f.calls().contains("daemon-reload") && f.calls().contains("restart resolute.service --no-block"), "{}", f.calls());
    let before = f.calls();
    passed(f.command("sh").arg(root().join("packaging/refresh-user-units.sh")).args([binary, "resolute"]).arg(&unit).output().unwrap());
    assert_eq!(f.calls(), before);
    let current = format!("[Service]\nExecStart={binary} daemon start\nEnvironment=RESOLUTE_UNIT=%N\nNotifyAccess=main\nFileDescriptorStoreMax=4\n[Install]\nWantedBy=default.target\n");
    std::fs::write(&unit, &current).unwrap();
    passed(f.command("sh").arg(root().join("packaging/refresh-user-units.sh")).args([binary, "resolute"]).arg(&unit).output().unwrap());
    assert_eq!(std::fs::read_to_string(&unit).unwrap(), current, "a current unit was rewritten and would restart unnecessarily");
    println!("measured the real daemon first-start path, user-owned migration and one queued restart; current units need no restart");
}

#[test]
fn a_mismatched_unit_does_not_prevent_later_enabled_units_from_restarting() {
    let f = Fixture::new();
    f.write("units/resolute.service", "[Service]\nExecStart=/old/resolute daemon start\nRestrictSUIDSGID=true\n");
    let healthy = "[Service]\nExecStart=/usr/bin/resolute daemon start\nRestrictSUIDSGID=true\n";
    let path = f.write("units/resolute-0123abcd.service", healthy);
    f.script("systemctl", "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$CALLS\"\ncase \"$*\" in *list-unit-files*) printf 'resolute.service enabled\\nresolute-0123abcd.service enabled\\n';; *FragmentPath*) for a; do case \"$a\" in *.service) printf '%s/%s\\n' \"$UNITS\" \"$a\";; esac; done;; esac\n");
    let result = f.command("sh").arg(root().join("packaging/refresh-user-units.sh")).arg("/usr/bin/resolute").output().unwrap();
    assert!(!result.status.success(), "the mismatched unit was reported as refreshed");
    assert!(String::from_utf8_lossy(&result.stderr).contains("ExecStart differs"));
    assert!(!std::fs::read_to_string(path).unwrap().contains("RestrictSUIDSGID"));
    assert!(f.calls().contains("restart resolute-0123abcd.service --no-block"), "the later enabled unit was left stopped: {}", f.calls());
    assert!(!f.calls().contains("restart resolute.service"));
}

#[test]
fn a_daemon_start_never_replaces_a_linked_unit() {
    let f = Fixture::new();
    let binary = env!("CARGO_BIN_EXE_resolute");
    let text = format!("[Service]\nExecStart={binary} daemon start\nRestrictSUIDSGID=true\n");
    let target = f.write("linked-target", &text);
    let unit = f.0.join("units/resolute.service");
    std::fs::create_dir_all(unit.parent().unwrap()).unwrap();
    symlink(&target, &unit).unwrap();
    let result = f.command("sh").arg(root().join("packaging/refresh-user-units.sh")).args([binary, "resolute"]).arg(&unit).output().unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("linked user unit"));
    assert!(std::fs::symlink_metadata(&unit).unwrap().file_type().is_symlink(), "daemon start replaced the link");
    assert_eq!(std::fs::read_to_string(target).unwrap(), text);
}

fn account_fixture() -> (Fixture, std::os::unix::net::UnixListener, u32) {
    let f = Fixture::new();
    let uid = std::os::unix::fs::MetadataExt::uid(&std::fs::metadata(&f.0).unwrap());
    let runtime = f.0.join(format!("runtime/{uid}"));
    std::fs::create_dir_all(&runtime).unwrap();
    let bus = std::os::unix::net::UnixListener::bind(runtime.join("bus")).unwrap();
    f.script("checker", "#!/bin/sh\nexit 0\n");
    (f, bus, uid)
}

#[test]
fn an_account_failure_is_distinguished_from_an_account_timeout() {
    let (f, _bus, uid) = account_fixture();
    f.script("getent", &format!("#!/bin/sh\nprintf 'failed:x:{uid}:{uid}::{}:/bin/sh\\n'\n", f.0.display()));
    f.script("runuser", "#!/bin/sh\nexit 7\n");
    let result = f.command("sh").args(["-c", ". \"$1\"; restart_enabled_user_daemons \"$2\" \"$3\"", "gate"])
        .arg(root().join("packaging/user-units.sh")).arg(f.0.join("runtime")).arg(f.0.join("checker")).output().unwrap();
    let said = passed(result);
    assert!(said.contains("failed with exit 7"), "{said}");
    assert!(!said.contains("timed out") && !said.contains("within 15s"), "a refusal was called a timeout: {said}");
}

#[test]
fn a_partial_account_lookup_is_discarded_before_the_local_fallback() {
    let (f, _bus, uid) = account_fixture();
    let passwd = std::fs::read_to_string("/etc/passwd").unwrap();
    let Some(row) = passwd.lines().find(|row| row.split(':').nth(2) == Some(uid.to_string().as_str())) else {
        enforcement::stood_down("partial local-account fallback", Some("the test's uid has no local password entry"), "this gate on a host with a local test account");
        return;
    };
    f.script("getent", &format!("#!/bin/sh\nprintf '%s\\n' '{row}'\nexec sleep 60\n"));
    f.script("timeout", "#!/bin/sh\nfor a; do if [ \"$a\" = getent ]; then exec /usr/bin/timeout --foreground -k 1s 0.2s getent passwd; fi; done\nexec /usr/bin/timeout \"$@\"\n");
    f.script("runuser", "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$CALLS\"\n");
    passed(f.command("sh").args(["-c", ". \"$1\"; restart_enabled_user_daemons \"$2\" \"$3\"", "gate"])
        .arg(root().join("packaging/user-units.sh")).arg(f.0.join("runtime")).arg(f.0.join("checker")).output().unwrap());
    assert_eq!(f.calls().lines().count(), 1, "the partial lookup and local fallback refreshed an account twice: {}", f.calls());
}

#[test]
fn the_complete_account_walk_has_one_overall_deadline() {
    let (f, _bus, uid) = account_fixture();
    f.script("getent", &format!("#!/bin/sh\nprintf 'slow:x:{uid}:{uid}::{}:/bin/sh\\n'\n", f.0.display()));
    f.script("checker", "#!/bin/sh\nexec sleep 60\n");
    let start = std::time::Instant::now();
    let result = f.command("timeout").args(["-k", "1s", "3s", "sh", "-c", ". \"$1\"; restart_enabled_user_daemons \"$2\" \"$3\" 15s 0.25s", "gate"])
        .arg(root().join("packaging/user-units.sh")).arg(f.0.join("runtime")).arg(f.0.join("checker")).output().unwrap();
    let said = passed(result);
    assert!(start.elapsed() < std::time::Duration::from_secs(2), "{said}");
    assert!(said.contains("0.25s overall limit"), "the whole walk has no reported bound: {said}");
    println!("measured one overall account-walk deadline in {:?}", start.elapsed());
}

#[test]
fn a_moved_managing_unit_is_refreshed_and_still_requests_restart() {
    use resolute::update::apply::Service;
    if std::env::var_os("UNIT_RESTART_CHILD").is_some() {
        let home = PathBuf::from(std::env::var_os("RESOLUTE_HOME").unwrap());
        let mut installed = resolute::update::service::Installed { layout: resolute::storage::Layout::at(&home), home, exe: PathBuf::from(env!("CARGO_BIN_EXE_resolute")), stop_within: std::time::Duration::from_secs(1) };
        let restarted = installed.restart();
        assert_eq!(restarted.is_ok(), std::env::var_os("FAIL_RESTART").is_none(), "{restarted:?}");
        return;
    }
    if !Path::new("/run/systemd/system").is_dir() {
        enforcement::stood_down("moved managing-unit update", Some("this host does not expose the systemd user-service detection directory"), "this gate on a systemd host");
        return;
    }
    for fail in [false, true] {
        let f = Fixture::new();
        let unit = f.write(".config/systemd/user/resolute.service", "[Service]\nExecStart=/old/resolute daemon start\nRestrictSUIDSGID=true\n");
        std::fs::create_dir_all(f.0.join(".resolute")).unwrap();
        f.script("systemctl", "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$CALLS\"\ncase \"$*\" in *list-unit-files*) printf 'resolute.service enabled\\n';; *FragmentPath*) printf '%s\\n' \"$UNIT\";; *restart*) if [ -n \"${FAIL_RESTART:-}\" ]; then echo 'restart refused' >&2; exit 1; fi;; esac\n");
        let mut command = f.command(std::env::current_exe().unwrap().to_str().unwrap());
        command.args(["--exact", "a_moved_managing_unit_is_refreshed_and_still_requests_restart", "--nocapture"])
            .env("UNIT_RESTART_CHILD", "1").env("UNIT", &unit).env("HOME", &f.0)
            .env("XDG_CONFIG_HOME", f.0.join(".config")).env("RESOLUTE_HOME", f.0.join(".resolute"));
        if fail { command.env("FAIL_RESTART", "1"); } else { command.env_remove("FAIL_RESTART"); }
        passed(command.output().unwrap());
        let text = std::fs::read_to_string(unit).unwrap();
        assert!(text.contains("ExecStart=/old/resolute daemon start") && !text.contains("RestrictSUIDSGID"), "{text}");
        assert!(f.calls().contains("restart resolute.service"), "the updater gave up before requesting restart: {}", f.calls());
    }
}
