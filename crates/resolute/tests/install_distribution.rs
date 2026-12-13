#[path = "common/enforcement.rs"]
mod enforcement;

use std::path::{Path, PathBuf};
use std::process::Command;

use resolute::install::requirements::{Arch, MINIMUM, NO_SANDBOX_WARNING};

fn crate_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn read(relative: &str) -> String {
    let path = crate_root().join(relative);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("{} should be readable: {err}", path.display()))
}

#[test]
fn every_required_artifact_is_present() {
    for artifact in [
        "install/install.sh",
        "ops/build-release.sh",
        "packaging/build-deb.sh",
        "packaging/build-rpm.sh",
        "packaging/systemd/resolute.service",
        "packaging/systemd/resolute.socket",
    ] {
        assert!(
            crate_root().join(artifact).exists(),
            "the distribution requires {artifact}"
        );
    }
}

#[test]
fn the_scripts_are_executable() {
    use std::os::unix::fs::PermissionsExt;
    for script in [
        "install/install.sh",
        "ops/build-release.sh",
        "packaging/build-deb.sh",
        "packaging/build-rpm.sh",
    ] {
        let mode = std::fs::metadata(crate_root().join(script))
            .unwrap()
            .permissions()
            .mode();
        assert!(mode & 0o111 != 0, "{script} should be executable");
    }
}

#[test]
fn the_scripts_are_posix_sh() {
    for script in [
        "install/install.sh",
        "ops/build-release.sh",
        "packaging/build-deb.sh",
        "packaging/build-rpm.sh",
    ] {
        let body = read(script);
        assert!(
            body.starts_with("#!/bin/sh"),
            "{script} should declare #!/bin/sh"
        );

        let checked = Command::new("sh")
            .arg("-n")
            .arg(crate_root().join(script))
            .output()
            .expect("sh should be available");
        assert!(
            checked.status.success(),
            "{script} is not valid POSIX sh: {}",
            String::from_utf8_lossy(&checked.stderr)
        );
    }
}

#[test]
fn the_script_method_installs_where_it_is_declared_to() {
    let body = read("install/install.sh");
    assert!(body.contains("$HOME/.local/bin"));
    assert!(
        !body.contains("systemd/user/") && !body.contains("packaging/systemd"),
        "the script method installs no unit files; only the packages do"
    );
}

#[test]
fn the_package_method_installs_where_it_is_declared_to() {
    assert!(read("packaging/build-deb.sh").contains("/usr/bin"));
    assert!(read("packaging/build-rpm.sh").contains("/usr/bin/resolute"));
}

#[test]
fn all_three_methods_hand_off_to_resolute_setup() {
    assert!(read("install/install.sh").contains("resolute\" setup"));
    assert!(read("packaging/build-deb.sh").contains("resolute setup"));
    assert!(read("packaging/build-rpm.sh").contains("resolute setup"));
}

#[test]
fn no_install_path_runs_first_run_logic_itself() {
    let postinst = read("packaging/build-deb.sh") + &read("packaging/stop-daemons.sh");
    assert!(
        !postinst.contains("systemctl --user enable --now resolute\nEOF"),
        "the postinst must not enable the service on the operator's behalf"
    );
    assert!(
        !postinst.contains("systemctl --global daemon-reload"),
        "the postinst runs `systemctl --global daemon-reload`, which systemd refuses for --global every time"
    );
    assert!(postinst.contains("systemctl --user daemon-reload"));
}

fn directives(unit: &str) -> Vec<String> {
    unit.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_string)
        .collect()
}

fn has_directive(unit: &str, needle: &str) -> bool {
    directives(unit).iter().any(|line| line.contains(needle))
}

#[test]
fn systemd_units_are_user_units_not_system_units() {
    let service = read("packaging/systemd/resolute.service");
    assert!(has_directive(&service, "WantedBy=default.target"));
    assert!(
        !has_directive(&service, "multi-user.target"),
        "multi-user.target would make this a system service"
    );
    assert!(
        !has_directive(&service, "User=") && !has_directive(&service, "Group="),
        "a user unit does not set User= or Group="
    );

    for script in ["packaging/build-deb.sh", "packaging/build-rpm.sh"] {
        assert!(
            read(script).contains("/usr/lib/systemd/user/"),
            "{script} should install user units"
        );
        assert!(
            !read(script).contains("/usr/lib/systemd/system/"),
            "{script} must not install system units"
        );
    }
}

#[test]
fn the_socket_unit_configures_activation() {
    let socket = read("packaging/systemd/resolute.socket");
    assert!(has_directive(&socket, "ListenStream="));
    assert!(has_directive(&socket, ".resolute/resolute.sock"));
    assert!(has_directive(&socket, "SocketMode=0600"));
}

#[test]
fn the_service_does_not_claim_a_readiness_protocol_it_does_not_speak() {
    let service = read("packaging/systemd/resolute.service");
    assert!(has_directive(&service, "Type=exec"));
    assert!(!has_directive(&service, "Type=notify"));
}

#[test]
fn the_service_allows_the_full_shutdown_grace_period() {
    let service = read("packaging/systemd/resolute.service");
    let timeout: u64 = directives(&service)
        .iter()
        .find_map(|line| line.strip_prefix("TimeoutStopSec="))
        .expect("the unit should set TimeoutStopSec")
        .trim()
        .parse()
        .expect("TimeoutStopSec should be a plain number of seconds");
    assert!(
        timeout > 300,
        "TimeoutStopSec={timeout} is shorter than the maximum grace period"
    );
}

#[test]
fn the_release_build_covers_both_shipped_architectures() {
    let build = read("ops/build-release.sh");
    assert!(build.contains("x86_64-unknown-linux-musl"));
    assert!(build.contains("aarch64-unknown-linux-musl"));
    assert!(build.contains("--with-glibc"));
}

#[test]
fn the_release_build_refuses_a_dynamically_linked_musl_artifact() {
    let build = read("ops/build-release.sh");
    assert!(build.contains("assert_static"));
    assert!(build.contains("is not statically linked"));
}

#[test]
fn no_thirty_two_bit_target_is_built() {
    let build = read("ops/build-release.sh");
    for target in ["i686", "i586", "armv7", "arm-unknown"] {
        assert!(
            !build.contains(target),
            "{target} must not be a build target"
        );
    }
}

#[test]
fn the_shell_and_rust_requirement_thresholds_are_the_same_numbers() {
    let script = read("install/install.sh");
    assert!(
        script.contains(&format!("MIN_RAM_GB={}", MINIMUM.ram_gb)),
        "install.sh RAM threshold should be {}GB",
        MINIMUM.ram_gb
    );
    assert!(
        script.contains(&format!("MIN_DISK_GB={}", MINIMUM.disk_gb)),
        "install.sh disk threshold should be {}GB",
        MINIMUM.disk_gb
    );
}

#[test]
fn the_artifact_name_the_script_builds_is_the_one_the_binary_names() {
    let script = read("install/install.sh");

    assert!(
        script.contains(r#"target="${arch}-linux-${LIBC}""#),
        "install.sh must compose the target from the architecture and the libc, or \
         the mapping checked below is not the one the script uses"
    );
    assert!(
        script.contains(r#"LIBC="${RESOLUTE_LIBC:-musl}""#),
        "install.sh must default LIBC to musl: the shipped build is statically \
         linked against musl and no other libc target is published"
    );

    for (machine, arch) in [("x86_64", Arch::X86_64), ("aarch64", Arch::Aarch64)] {
        assert_eq!(
            arch.release_target(),
            Some(format!("{machine}-linux-musl").as_str()),
            "the script would download `resolute-<version>-{machine}-linux-musl` \
             and the binary names something else"
        );
    }

    let shell = with_stubbed_uname("riscv64", "6.1.0", "detect_arch");
    assert!(
        !shell.ok,
        "the script accepted riscv64, for which `release_target` is None: {}",
        shell.report()
    );
    assert_eq!(Arch::Unsupported("riscv64".into()).release_target(), None);
}

#[test]
fn the_shell_and_rust_sandbox_warnings_are_the_same_sentence() {
    let script = read("install/install.sh");
    assert!(
        script.contains(&NO_SANDBOX_WARNING.replace('`', "\\`")),
        "install.sh should carry the sandbox warning verbatim, each backtick escaped: inside \
         double quotes an unescaped one runs the command it names"
    );
}

#[test]
fn requirement_checks_warn_and_never_block() {
    let script = read("install/install.sh");
    for check in [
        "check_ram",
        "check_disk",
        "check_kernel",
        "check_namespaces",
    ] {
        let body = function_body(&script, check);
        assert!(
            !body.contains("die "),
            "{check} must warn, not abort — a requirement never blocks an install"
        );
    }
}

fn function_body<'a>(script: &'a str, name: &str) -> &'a str {
    let header = format!("{name}() {{");
    let start = script
        .find(&header)
        .unwrap_or_else(|| panic!("{name} should be defined in install.sh"));
    let rest = &script[start..];
    let end = rest
        .find("\n}")
        .unwrap_or_else(|| panic!("{name} should close"));
    &rest[..end]
}

struct Shell {
    out: String,
    ok: bool,
    diagnostics: String,
}

impl Shell {
    fn report(&self) -> String {
        format!(
            "{}\n--- what the shell could see ---\n{}",
            self.out, self.diagnostics
        )
    }
}

const STUB_ATTEMPTS: usize = 8;

const STUB_NOT_IN_EFFECT: i32 = 97;

fn with_stubbed_uname(machine: &str, kernel: &str, body: &str) -> Shell {
    let mut why = String::new();
    for attempt in 1..=STUB_ATTEMPTS {
        match one_stubbed_run(machine, kernel, body) {
            Ok(shell) => return shell,
            Err(reason) => why = format!("attempt {attempt} of {STUB_ATTEMPTS}: {reason}"),
        }
    }
    panic!(
        "the stubbed `uname` never took effect in {STUB_ATTEMPTS} attempts, so nothing was \
         measured and this is NOT a failure of the installer. Last: {why}\n\
         The mechanism: a sibling thread's fork holds a write fd on the stub's inode, \
         `execve` returns ETXTBSY, and dash falls through PATH to the host's uname in \
         silence. If this fires repeatedly the machine is under enough load to keep the \
         window open, not the product broken."
    );
}

fn one_stubbed_run(machine: &str, kernel: &str, body: &str) -> Result<Shell, String> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let bin = resolute::storage::scratch::root().join(format!(
        "resolute-install-stub-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&bin);
    std::fs::create_dir_all(&bin).unwrap();

    let uname = bin.join("uname");
    std::fs::write(
        &uname,
        format!(
            "#!/bin/sh\n\
             case \"$1\" in\n\
             \x20 -m) echo {machine} ;;\n\
             \x20 -s) echo Linux ;;\n\
             \x20 -r) echo {kernel} ;;\n\
             \x20 *) echo Linux ;;\n\
             esac\n"
        ),
    )
    .unwrap();
    set_executable(&uname);

    let mut settled = false;
    for _ in 0..STUB_ATTEMPTS {
        if let Ok(probe) = Command::new(&uname).arg("-m").output()
            && String::from_utf8_lossy(&probe.stdout).trim() == machine {
                settled = true;
                break;
            }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    if !settled {
        let _ = std::fs::remove_dir_all(&bin);
        return Err(format!(
            "the stub at {} would not exec and answer {machine} before the shell started",
            uname.display()
        ));
    }

    let script = crate_root().join("install/install.sh");
    let diag = bin.with_extension("diag");
    let program = format!(
        "export PATH=\"{bin}:$PATH\"\n\
         export RESOLUTE_INSTALL_SOURCED=1\n\
         __diag() {{\n\
         \x20 {{\n\
         \x20   echo \"PATH=$PATH\"\n\
         \x20   echo \"uname resolved to: $(command -v uname 2>/dev/null || echo '<nothing on PATH>')\"\n\
         \x20   echo \"uname -m answered: $(uname -m 2>&1 || true)\"\n\
         \x20   echo \"the stub {uname}: $(if [ -x '{uname}' ]; then echo present and executable; \
         elif [ -e '{uname}' ]; then echo present but NOT executable; else echo GONE; fi)\"\n\
         \x20   echo \"the host's own uname -m: $(/usr/bin/uname -m 2>/dev/null || echo unknown)\"\n\
         \x20   echo \"BEFORE the body, uname resolved to: ${{__before-<never set>}}\"\n\
         \x20   echo \"BEFORE the body, uname -m answered: ${{__before_m-<never set>}}\"\n\
         \x20 }} > \"{diag}\" 2>&1\n\
         }}\n\
         trap __diag EXIT\n\
         . \"{script}\"\n\
         __before=\"$(command -v uname 2>/dev/null || echo '<nothing on PATH>')\"\n\
         __before_m=\"$(uname -m 2>&1 || true)\"\n\
         __probe_m=\"$('{uname}' -m 2>/dev/null || true)\"\n\
         if [ \"$__probe_m\" != '{machine}' ]; then exit {sentinel}; fi\n\
         {body}\n",
        bin = bin.display(),
        machine = machine,
        sentinel = STUB_NOT_IN_EFFECT,
        uname = uname.display(),
        diag = diag.display(),
        script = script.display()
    );

    let out = Command::new("sh")
        .arg("-c")
        .arg(&program)
        .output()
        .expect("sh should run");

    let diagnostics = std::fs::read_to_string(&diag)
        .unwrap_or_else(|err| format!("the diagnostics file was never written: {err}"));
    std::fs::remove_dir_all(&bin).ok();
    std::fs::remove_file(&diag).ok();

    if out.status.code() == Some(STUB_NOT_IN_EFFECT) {
        return Err(format!(
            "the shell found the stub answering something other than {machine} \
             immediately before the body ran.\n{diagnostics}"
        ));
    }

    let mut combined = String::from_utf8_lossy(&out.stdout).into_owned();
    combined.push_str(&String::from_utf8_lossy(&out.stderr));
    Ok(Shell {
        out: combined,
        ok: out.status.success(),
        diagnostics,
    })
}

#[test]
fn a_busy_stub_is_walked_past_silently_by_the_path_search_and_caught_by_the_probe() {
    let bin = resolute::storage::scratch::root().join(format!(
        "resolute-etxtbsy-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&bin);
    std::fs::create_dir_all(&bin).unwrap();
    let uname = bin.join("uname");
    std::fs::write(&uname, "#!/bin/sh\necho i386\n").unwrap();
    set_executable(&uname);

    let ask = |program: &str| -> (String, Option<i32>) {
        let out = Command::new("sh")
            .arg("-c")
            .arg(program)
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .output()
            .expect("sh should run");
        (
            String::from_utf8_lossy(&out.stdout).trim().to_string(),
            out.status.code(),
        )
    };
    let by_path = "uname -m".to_string();
    let by_absolute = format!("'{}' -m", uname.display());

    assert_eq!(
        ask(&by_path).0,
        "i386",
        "the stub was not in effect to begin with"
    );
    assert_eq!(
        ask(&by_absolute).0,
        "i386",
        "the stub would not exec directly"
    );

    {
        let _writer = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&uname)
            .expect("the stub should open for writing");

        let host = String::from_utf8_lossy(
            &Command::new("/usr/bin/uname")
                .arg("-m")
                .output()
                .unwrap()
                .stdout,
        )
        .trim()
        .to_string();
        let (walked, code) = ask(&by_path);
        assert_eq!(
            walked, host,
            "the PATH search did not walk past the busy stub and answer with the \
             HOST's uname, so this host does not reproduce that mechanism and \
             the probe below is untested"
        );
        assert_eq!(
            code,
            Some(0),
            "the silence is the defect: dash exited non-zero, so this would \
             never have been mistaken for the installer's own answer"
        );

        let (probed, probe_code) = ask(&by_absolute);
        assert!(
            probed.is_empty(),
            "the probe answered {probed:?} instead of failing. Something resolved \
             the busy stub to another binary, which is precisely what the probe \
             exists to be immune to"
        );
        assert_ne!(
            probe_code,
            Some(0),
            "the probe exited 0 for an exec that could not have run"
        );
    }

    assert_eq!(
        ask(&by_path).0,
        "i386",
        "the stub did not recover once nothing held it, so it was not ETXTBSY"
    );
    let _ = std::fs::remove_dir_all(&bin);
}

fn set_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = std::fs::metadata(path).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(path, perms).unwrap();
}

#[test]
fn sourcing_the_installer_installs_nothing() {
    let shell = with_stubbed_uname("x86_64", "6.1.0", "echo SOURCED_CLEANLY");
    assert!(shell.ok, "sourcing should succeed: {}", shell.report());
    assert!(shell.out.contains("SOURCED_CLEANLY"), "{}", shell.report());
    assert!(
        !shell.out.contains("Downloading"),
        "sourcing must not run main: {}",
        shell.report()
    );
}

#[test]
fn architecture_detection_maps_the_shipped_machines() {
    for (machine, expected) in [
        ("x86_64", "x86_64"),
        ("amd64", "x86_64"),
        ("aarch64", "aarch64"),
        ("arm64", "aarch64"),
    ] {
        let shell = with_stubbed_uname(machine, "6.1.0", "detect_arch");
        assert!(
            shell.ok,
            "detect_arch should succeed for {machine}: {}",
            shell.report()
        );
        assert_eq!(
            shell.out.trim(),
            expected,
            "uname -m {machine}: {}",
            shell.report()
        );
    }
}

#[test]
fn thirty_two_bit_machines_are_refused_by_name() {
    for machine in ["i386", "i686", "armv7l", "armv6l"] {
        let shell = with_stubbed_uname(machine, "6.1.0", "detect_arch");
        assert!(
            !shell.ok,
            "detect_arch should fail for {machine}, and the stubbed uname is the \
             only thing that decides that: {}",
            shell.report()
        );
        assert!(
            shell.out.contains("32-bit"),
            "{machine}: {}",
            shell.report()
        );
    }
}

#[test]
fn unknown_architectures_are_refused() {
    let shell = with_stubbed_uname("riscv64", "6.1.0", "detect_arch");
    assert!(
        !shell.ok,
        "detect_arch accepted riscv64, which the stub is the only source of: {}",
        shell.report()
    );
    assert!(shell.out.contains("not supported"), "{}", shell.report());
    assert!(shell.out.contains("x86-64 and ARM64"), "{}", shell.report());
}

#[test]
fn an_old_kernel_warns_but_does_not_stop_the_install() {
    for release in ["3.10.0-1160.el7", "5.10.0-28-amd64", "5.11.22"] {
        let shell = with_stubbed_uname("x86_64", release, "check_kernel; echo REACHED");
        assert!(shell.ok, "check_kernel must not abort on {release}: {}", shell.report());
        assert!(shell.out.contains("older than 5.12"), "{release} is below the floor the sandbox needs and was not warned about: {}", shell.report());
        assert!(shell.out.contains("REACHED"), "{}", shell.report());
    }
}

#[test]
fn the_kernel_floor_the_sandbox_needs_says_nothing() {
    for release in ["5.12.0", "5.15.0-91-generic", "6.1.0-18-amd64"] {
        let shell = with_stubbed_uname("x86_64", release, "check_kernel; echo REACHED");
        assert!(shell.ok, "{}", shell.report());
        assert!(!shell.out.contains("older than"), "{release} meets the floor and was warned about: {}", shell.report());
        assert!(shell.out.contains("REACHED"), "the install stopped at the kernel check on {release}, which meets the floor: {}", shell.report());
    }
}

#[test]
fn a_supported_kernel_says_nothing() {
    let shell = with_stubbed_uname("x86_64", "6.1.0-18-amd64", "check_kernel; echo REACHED");
    assert!(shell.ok, "{}", shell.report());
    assert!(!shell.out.contains("older than"), "{}", shell.report());
    assert!(shell.out.contains("REACHED"), "{}", shell.report());
}

#[test]
fn an_unfilled_signing_key_fails_closed() {
    let shell = with_stubbed_uname(
        "x86_64",
        "6.1.0",
        "verify_signature /dev/null /dev/null; echo REACHED",
    );
    assert!(
        !shell.ok,
        "verification must abort on a placeholder key: {}",
        shell.report()
    );
    assert!(
        shell.out.contains("no signing key embedded"),
        "{}",
        shell.report()
    );
    assert!(
        !shell.out.contains("REACHED"),
        "it must not continue: {}",
        shell.report()
    );
}

#[test]
fn verification_failure_has_no_override_flag() {
    let script = read("install/install.sh");
    for escape in ["--force", "--skip-verify", "--no-verify", "SKIP_VERIFY"] {
        assert!(
            !script.contains(escape),
            "{escape} would be a verification bypass"
        );
    }
}

fn a_resolute_process(scratch: &std::path::Path) -> std::process::Child {
    let home = scratch.join("running-daemon-home");
    std::fs::create_dir_all(&home).unwrap();
    let child = std::process::Command::new(env!("CARGO_BIN_EXE_resolute"))
        .args(["daemon", "start"])
        .env("RESOLUTE_HOME", &home)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(500));
    child
}

#[test]
fn a_running_daemon_blocks_an_overwrite() {
    let home = resolute::storage::scratch::root()
        .join(format!("resolute-install-home-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let mut daemon = a_resolute_process(&home);
    std::fs::write(
        home.join("resolute.pid"),
        format!("{}\n", daemon.id()),
    )
    .unwrap();

    let shell = with_stubbed_uname(
        "x86_64",
        "6.1.0",
        &format!(
            "existing_install() {{ :; }}; RESOLUTE_HOME={} refuse_if_daemon_running; echo REACHED",
            home.display()
        ),
    );
    let _ = daemon.kill();
    let _ = daemon.wait();
    std::fs::remove_dir_all(&home).ok();

    assert!(
        !shell.ok,
        "a running daemon should stop the install: {}",
        shell.report()
    );
    assert!(
        shell.out.contains("Daemon is running"),
        "{}",
        shell.report()
    );
    assert!(!shell.out.contains("REACHED"), "{}", shell.report());
}

#[test]
fn a_daemon_running_under_the_system_data_root_blocks_an_overwrite() {
    let dir = resolute::storage::scratch::root()
        .join(format!("resolute-install-data-root-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let root = dir.join("data root");
    let home = dir.join("home");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(home.join(".resolute")).unwrap();
    let mut daemon = a_resolute_process(&dir);
    std::fs::write(root.join("resolute.pid"), format!("{}\n", daemon.id())).unwrap();
    let system = dir.join("config.toml");
    std::fs::write(
        &system,
        format!("data_root = \"{}\"  # where the daemon writes\n\n[daemon]\ndata_root = \"/nowhere\"\n", root.display()),
    )
    .unwrap();
    let layout = resolute::storage::Layout::resolve(
        None,
        resolute::config::load::system_data_root_in(&dir).unwrap().as_deref(),
        Some(&home),
    );

    let shell = with_stubbed_uname(
        "x86_64",
        "6.1.0",
        &format!(
            "existing_install() {{ :; }}; unset RESOLUTE_HOME; HOME='{}'; SYSTEM_CONFIG='{}'; echo \"HOME OF THE DAEMON: $(home_of_the_daemon)\"; refuse_if_daemon_running; echo REACHED",
            home.display(),
            system.display()
        ),
    );
    let _ = daemon.kill();
    let _ = daemon.wait();
    std::fs::remove_dir_all(&dir).ok();

    assert_eq!(layout.root(), root.as_path(), "the control failed: the binary does not put its home at the system data root");
    assert!(
        !shell.ok && shell.out.contains("Daemon is running") && !shell.out.contains("REACHED"),
        "a daemon running under the system data root did not stop the install: {}",
        shell.report()
    );
    assert!(
        shell.out.contains(&format!("HOME OF THE DAEMON: {}", root.display())),
        "the installer looks for the daemon somewhere other than where the binary puts it ({}): {}",
        root.display(),
        shell.report()
    );
}

#[test]
fn a_daemon_whose_pid_file_the_configuration_moved_blocks_an_overwrite() {
    let dir = resolute::storage::scratch::root()
        .join(format!("resolute-install-pid-path-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let home = dir.join("home");
    let bin = dir.join("bin");
    std::fs::create_dir_all(home.join("run")).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(home.join("config.toml"), "[daemon]\npid_path = \"run/elsewhere.pid\"\nshutdown_grace_secs = 1\n").unwrap();
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_resolute"), bin.join("resolute")).unwrap();
    let daemon_says = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_resolute"))
            .args(args)
            .env("RESOLUTE_HOME", &home)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap()
    };
    let mut daemon = Command::new(env!("CARGO_BIN_EXE_resolute"))
        .args(["daemon", "start"])
        .env("RESOLUTE_HOME", &home)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !home.join("run/elsewhere.pid").is_file() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let control = String::from_utf8_lossy(&daemon_says(&["--json", "daemon", "status"]).stdout).into_owned();
    let default_pid_file = home.join("resolute.pid").exists();

    let shell = with_stubbed_uname(
        "x86_64",
        "6.1.0",
        &format!(
            "export RESOLUTE_HOME='{}'; PATH='{}':$PATH; refuse_if_daemon_running; echo REACHED",
            home.display(),
            bin.display()
        ),
    );
    let _ = daemon_says(&["daemon", "stop"]);
    let _ = daemon.kill();
    let _ = daemon.wait();
    std::fs::remove_dir_all(&dir).ok();

    assert!(
        control.contains(&format!("\"pid\":{}", daemon.id())) && !default_pid_file,
        "the control failed: the daemon is not running under the pid file its configuration names: {control}"
    );
    assert!(
        !shell.ok && shell.out.contains("Daemon is running") && !shell.out.contains("REACHED"),
        "a daemon whose pid file daemon.pid_path moved did not stop the install: {}",
        shell.report()
    );
}

#[test]
fn a_stale_pid_file_does_not_block_an_install() {
    let home = resolute::storage::scratch::root()
        .join(format!("resolute-install-stale-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("resolute.pid"), "4194304\n").unwrap();

    let shell = with_stubbed_uname(
        "x86_64",
        "6.1.0",
        &format!(
            "existing_install() {{ :; }}; RESOLUTE_HOME={} refuse_if_daemon_running; echo REACHED",
            home.display()
        ),
    );
    std::fs::remove_dir_all(&home).ok();

    assert!(
        shell.ok,
        "a stale pid file should not block: {}",
        shell.report()
    );
    assert!(shell.out.contains("REACHED"), "{}", shell.report());
}

#[test]
fn the_download_is_https_only() {
    let script = read("install/install.sh");
    assert!(script.contains("--proto '=https'"));
    assert!(!script.contains("http://"));
}

#[test]
fn the_glibc_alternative_is_reachable_from_the_script() {
    assert!(read("install/install.sh").contains("RESOLUTE_LIBC"));
}

#[test]
fn the_disk_warning_measures_where_the_data_goes() {
    let script = read("install/install.sh");
    let measured: Vec<&str> = function_body(&script, "main")
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with("check_disk"))
        .collect();
    assert!(!measured.is_empty(), "the control failed: the installer's main checks no disk, so nothing here is measured");
    let scratch = resolute::storage::scratch::root().join(format!("install-disk-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    let data = scratch.join("small-disk").join("home");
    let bin = scratch.join("roomy").join("bin");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    let body = format!(
        "df() {{\n\
         \x20 printf 'Filesystem 1024-blocks Used Available Capacity Mounted\\n'\n\
         \x20 case \"$2\" in\n\
         \x20   *small-disk*) printf 'stub 1 1 1048576 1%% /small\\n' ;;\n\
         \x20   *) printf 'stub 1 1 104857600 1%% /roomy\\n' ;;\n\
         \x20 esac\n\
         }}\n\
         INSTALL_DIR='{bin}'\n\
         RESOLUTE_HOME='{data}'\n\
         {lines}\n\
         echo MEASURED\n",
        bin = bin.display(),
        data = data.display(),
        lines = measured.join("\n"),
    );
    let shell = with_stubbed_uname("x86_64", "6.1.0", &body);
    let _ = std::fs::remove_dir_all(&scratch);
    assert!(shell.ok && shell.out.contains("MEASURED"), "{}", shell.report());
    assert!(
        shell.out.contains("1GB free") && shell.out.contains(&data.display().to_string()),
        "the data root sits on a disk with 1GB free and the installer did not warn about it, because it measured the install folder: {}",
        shell.report()
    );
    let control = with_stubbed_uname("x86_64", "6.1.0", &body.replace("small-disk", "roomy-too"));
    assert!(!control.out.contains("GB free"), "the control failed: a data root with room was warned about: {}", control.report());
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() { copy_tree(&entry.path(), &target) } else { std::fs::copy(entry.path(), &target).unwrap(); }
    }
}

#[test]
fn a_deb_built_under_a_private_umask_installs_folders_everyone_can_read() {
    let Some(dpkg) = ["/usr/bin/dpkg-deb", "/bin/dpkg-deb"].into_iter().map(Path::new).find(|path| path.exists()) else {
        enforcement::may_stand_down(enforcement::REQUIRE_PACKAGES, "building a deb under umask 077", "dpkg-deb is not installed on this host", "a host with the dpkg package and RESOLUTE_REQUIRE_PACKAGES=1");
        return;
    };
    let root = resolute::storage::scratch::root().join(format!("deb-umask-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for name in ["VERSION", "LICENSE", "THIRD-PARTY-LICENSES", "README.md"] {
        std::fs::create_dir_all(&root).unwrap();
        std::fs::copy(crate_root().join(name), root.join(name)).unwrap();
    }
    copy_tree(&crate_root().join("packaging"), &root.join("packaging"));
    let named = Command::new("sh").arg("-c").arg(". packaging/artifact.sh && artifact_name \"$(cat VERSION)\" amd64").current_dir(&root).output().unwrap();
    let artifact = String::from_utf8(named.stdout).unwrap().trim().to_string();
    assert!(named.status.success() && !artifact.is_empty(), "the artifact name could not be read: {}", String::from_utf8_lossy(&named.stderr));
    let dist = root.join("dist");
    std::fs::create_dir_all(&dist).unwrap();
    std::fs::write(dist.join(&artifact), "stand-in for the release binary\n").unwrap();
    std::fs::write(dist.join(format!("{artifact}.minisig")), "stand-in signature\n").unwrap();
    assert!(Command::new("sh").arg("-c").arg(format!("sha256sum {artifact} > {artifact}.sha256")).current_dir(&dist).status().unwrap().success());
    let built = Command::new("sh").arg("-c").arg("umask 077 && sh packaging/build-deb.sh amd64")
        .current_dir(&root)
        .env("RESOLUTE_MINISIGN_PUBKEY", "stand-in key")
        .env("RESOLUTE_PACKAGE_VERIFIER", "/bin/true")
        .output().unwrap();
    assert!(built.status.success(), "a release owner whose umask is 077 cannot build the deb: {}", String::from_utf8_lossy(&built.stderr));
    let deb = std::fs::read_dir(&dist).unwrap().map(|entry| entry.unwrap().path()).find(|path| path.extension().is_some_and(|ext| ext == "deb")).expect("the deb that was built");
    let listed = Command::new(dpkg).arg("--contents").arg(&deb).output().unwrap();
    let listing = String::from_utf8_lossy(&listed.stdout).to_string();
    let folders: Vec<&str> = listing.lines().filter(|line| line.starts_with('d')).collect();
    assert!(folders.iter().any(|line| line.ends_with("./usr/share/resolute/")), "the control failed: the package lists no /usr/share/resolute folder: {listing}");
    let private: Vec<&&str> = folders.iter().filter(|line| !line.starts_with("drwxr-xr-x")).collect();
    assert!(private.is_empty(), "the deb installs folders other users cannot enter: {private:?}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_target_in_the_toolchains_sysroot_counts_as_installed_without_rustup() {
    let script = read("ops/build-release.sh");
    let (_, rest) = script.split_once("target_installed() {").expect("build-release.sh decides whether a target is installed in one place");
    let (body, _) = rest.split_once("\n}\n").expect("the function ends");
    let root = resolute::storage::scratch::root().join(format!("sysroot-target-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(root.join("sysroot/lib/rustlib/x86_64-unknown-linux-musl/lib")).unwrap();
    use std::os::unix::fs::PermissionsExt;
    let rustc = bin.join("rustc");
    std::fs::write(&rustc, format!("#!/bin/sh\necho {}\n", root.join("sysroot").display())).unwrap();
    std::fs::set_permissions(&rustc, std::fs::Permissions::from_mode(0o755)).unwrap();
    let asks = |target: &str| {
        Command::new("/bin/sh")
            .args(["-c", &format!("rustup() {{ return 127; }}\ntarget_installed() {{{body}\n}}\ntarget_installed {target}")])
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .status().unwrap().success()
    };
    let installed = asks("x86_64-unknown-linux-musl");
    let missing = asks("aarch64-unknown-linux-musl");
    let _ = std::fs::remove_dir_all(&root);
    assert!(!missing, "the control failed: a target absent from the sysroot is called installed");
    assert!(installed, "a toolchain without rustup whose sysroot carries the musl target is told the target is not installed");
}
