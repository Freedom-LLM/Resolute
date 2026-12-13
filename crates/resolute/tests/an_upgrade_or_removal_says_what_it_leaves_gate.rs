#[path = "common/enforcement.rs"]
mod enforcement;

#[path = "common/reads.rs"]
mod reads;
#[path = "common/release_key.rs"]
mod release_key;

#[path = "common/containers.rs"]
mod containers;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const DEBIAN_IMAGE: &str = "docker.io/library/debian:stable-slim";
const RPM_IMAGE: &str = "docker.io/library/fedora:latest";

fn crate_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn run(command: &mut Command) -> (bool, String) {
    let output = command.stdin(Stdio::null()).output().expect("the command starts");
    let body = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    println!("exit: {:?}\n{body}", output.status.code());
    (output.status.success(), body)
}

fn on_path(tool: &str) -> bool {
    Command::new("sh").args(["-c", &format!("command -v {tool}")]).stdout(Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
}

fn container_runtime() -> Result<PathBuf, String> {
    containers::a_runtime_that_runs_an_image(DEBIAN_IMAGE, containers::A_PROBE_ANSWERS_WITHIN).map_err(|unanswered| unanswered.why)
}

struct Staged {
    root: PathBuf,
    runtime: PathBuf,
    half: String,
}

fn bounded_step(half: &str, command: &mut Command) -> Option<(bool, String)> {
    match containers::bounded(command, containers::A_STEP_ANSWERS_WITHIN) {
        Ok(answered) => {
            println!("{}", answered.said);
            Some((answered.ok, answered.said))
        }
        Err(why) => {
            enforcement::may_stand_down(enforcement::REQUIRE_PACKAGES, half, &why, "this gate on a host with podman that answers");
            None
        }
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn staged(tag: &str, half: &str) -> Option<Staged> {
    for tool in ["dpkg-deb", "rpmbuild", "rpm2cpio", "cpio"] {
        if !on_path(tool) {
            enforcement::may_stand_down(enforcement::REQUIRE_PACKAGES, half, &format!("{tool} is not on this host"), "this gate on a host with dpkg-deb, rpmbuild and podman");
            return None;
        }
    }
    let runtime = match container_runtime() {
        Ok(runtime) => runtime,
        Err(why) => {
            enforcement::may_stand_down(enforcement::REQUIRE_PACKAGES, half, &why, "this gate on a host with podman that answers");
            return None;
        }
    };
    let root = resolute::storage::scratch::root().join(format!("upgrade-removal-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let packaging: Vec<String> = reads::absent_or_list(&crate_root().join("packaging"))
        .into_iter()
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .map(|path| format!("packaging/{}", path.file_name().expect("a name").to_string_lossy()))
        .collect();
    for file in packaging.iter().map(String::as_str).chain(["packaging/systemd/resolute.service", "packaging/systemd/resolute.socket", "packaging/apparmor/resolute", "packaging/apparmor/manage.sh", "install/install.sh", "LICENSE", "THIRD-PARTY-LICENSES", "VERSION"]) {
        let to = root.join(file);
        std::fs::create_dir_all(to.parent().expect("a parent")).expect("a directory");
        std::fs::copy(crate_root().join(file), &to).expect("a copy");
    }
    let version = reads::must_read(&root.join("VERSION")).trim().to_string();
    let dist = root.join("dist");
    std::fs::create_dir_all(&dist).expect("dist");
    let artifact = format!("resolute-v{version}-x86_64-linux-musl");
    std::fs::write(dist.join(&artifact), "#!/bin/sh\necho \"resolute $0 $*\"\n").expect("an artifact");
    let key = release_key::signed_by_a_test_key(&dist.join(&artifact), "staged");
    let (ok, out) = run(Command::new("sh").arg("-c").arg(format!("sha256sum '{artifact}' > '{artifact}.sha256'")).current_dir(&dist));
    assert!(ok, "the control failed: {out}");
    for (script, arch) in [("build-deb.sh", "amd64"), ("build-rpm.sh", "x86_64")] {
        let (ok, out) = run(Command::new("sh").arg(root.join("packaging").join(script)).arg(arch).env("RESOLUTE_BUILD_HOST", "packager").env("RESOLUTE_MINISIGN_PUBKEY", &key));
        assert!(ok, "the control failed: {script} did not build: {out}");
    }
    Some(Staged { root, runtime, half: half.to_string() })
}

fn package(dist: &Path, suffix: &str) -> String {
    reads::absent_or_list(dist)
        .into_iter()
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .find(|name| name.ends_with(suffix))
        .unwrap_or_else(|| panic!("no {suffix} was built"))
}

fn in_container(staged: &Staged, image: &str, script: &str) -> Option<String> {
    let (_, out) = bounded_step(&staged.half, Command::new(&staged.runtime).args([
        "run",
        "--rm",
        "-v",
        &format!("{}:/pkg:ro", staged.root.join("dist").display()),
        "-v",
        &format!("{}:/src:ro", staged.root.join("install").display()),
        image,
        "sh",
        "-c",
        script,
    ]))?;
    Some(out)
}

fn installs(staged: &Staged) -> [(&'static str, String, &'static str); 2] {
    let dist = staged.root.join("dist");
    [
        (DEBIAN_IMAGE, format!("dpkg -i /pkg/{} >/dev/null", package(&dist, ".deb")), "dpkg -r resolute"),
        (RPM_IMAGE, format!("rpm --define '_pkgverify_level digest' -i /pkg/{} >/dev/null", package(&dist, ".rpm")), "rpm -e resolute"),
    ]
}

#[test]
fn the_curl_installer_does_not_replace_a_binary_a_package_owns() {
    let half = "the curl installer run over a package install";
    let Some(staged) = staged("curl-over-package", half) else { return };
    let mut wrong = Vec::new();
    for (image, install, _) in installs(&staged) {
        let Some(out) = in_container(
            &staged,
            image,
            &format!(
                "{install} && echo \"PACKAGED=$(command -v resolute)\" && RESOLUTE_INSTALL_SOURCED=1 . /src/install.sh && INSTALL_DIR=\"$HOME/.local/bin\" && (choose_install_path </dev/null && echo \"REACHED TARGET=$INSTALL_DIR\")"
            ),
        ) else { return };
        if !out.contains("PACKAGED=/usr/bin/resolute") && !out.contains("PACKAGED=/usr/sbin/resolute") {
            wrong.push(format!("control, {image}: the package did not put resolute on PATH:\n{out}"));
            continue;
        }
        if out.contains("REACHED TARGET=/usr/bin") || out.contains("REACHED TARGET=/usr/sbin") {
            wrong.push(format!("{image}: the curl installer goes on to replace /usr/bin/resolute, which the package owns and will delete or replace on its next removal or upgrade, and says nothing of that:\n{out}"));
        }
        if !out.contains("REACHED") && !out.contains("package") {
            wrong.push(format!("{image}: the installer stopped without naming the package that owns the binary:\n{out}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

#[test]
fn removing_the_package_names_each_user_unit_that_still_starts_the_binary_it_deletes() {
    let half = "a package removal and the user units it leaves";
    let Some(staged) = staged("removal-units", half) else { return };
    let unit = "/home/op/.config/systemd/user/resolute.service";
    let mut wrong = Vec::new();
    for (image, install, remove) in installs(&staged) {
        let written = format!(
            "(useradd -m op 2>/dev/null || adduser -D op 2>/dev/null || true) && mkdir -p /home/op/.config/systemd/user && sed 's|^ExecStart=.*|ExecStart=/usr/bin/resolute daemon start|' /usr/lib/systemd/user/resolute.service > {unit} && chown -R op /home/op/.config"
        );
        let Some(plain) = in_container(&staged, image, &format!("{install} && echo REMOVING && {remove}")) else { return };
        let Some(left) = in_container(&staged, image, &format!("{install} && {written} && echo REMOVING && {remove} && echo \"LEFT=$(ls {unit})\"")) else { return };
        if plain.split_once("REMOVING").is_none_or(|(_, said)| said.contains(unit)) {
            wrong.push(format!("control, {image}: with no user unit the removal did not run or named one anyway:\n{plain}"));
        }
        if !left.contains(&format!("LEFT={unit}")) {
            wrong.push(format!("control, {image}: the user unit was not there after the removal to be named:\n{left}"));
            continue;
        }
        let said = left.split_once("REMOVING").map(|(_, said)| said.to_string()).unwrap_or_default();
        if !said.contains(unit) || !said.contains("systemctl --user disable") {
            wrong.push(format!("{image}: the removal deletes /usr/bin/resolute and says nothing of {unit}, which still starts it:\n{said}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

#[test]
fn removing_the_package_names_a_unit_written_for_another_data_root_by_its_own_name() {
    let half = "a package removal and the user units setup wrote for a data root of its own";
    let Some(staged) = staged("removal-hashed-units", half) else { return };
    let units = "/home/op/.config/systemd/user";
    let service = format!("{units}/resolute-1a2b3c4d.service");
    let mut wrong = Vec::new();
    for (image, install, remove) in installs(&staged) {
        let written = format!(
            "(useradd -m op 2>/dev/null || adduser -D op 2>/dev/null || true) && mkdir -p {units} && sed -e 's|^ExecStart=.*|ExecStart=/usr/bin/resolute daemon start|' -e '/^ExecStart=/a Environment=RESOLUTE_HOME=/srv/op-resolute' -e 's|resolute.socket|resolute-1a2b3c4d.socket|g' /usr/lib/systemd/user/resolute.service > {service} && sed 's|^ListenStream=.*|ListenStream=/srv/op-resolute/resolute.sock|' /usr/lib/systemd/user/resolute.socket > {units}/resolute-1a2b3c4d.socket && printf '%s\\n' '[Service]' 'ExecStart=/usr/local/bin/other daemon start' > {units}/resolute-ffffffff.service && printf '%s\\n' '[Service]' 'ExecStart=/usr/bin/resolute daemon start' > {units}/resolute-nightly.service && chown -R op /home/op/.config"
        );
        let Some(left) = in_container(&staged, image, &format!("{install} && {written} && echo REMOVING && {remove} && echo \"LEFT=$(ls {service})\"")) else { return };
        if !left.contains(&format!("LEFT={service}")) {
            wrong.push(format!("control, {image}: the unit was not there after the removal to be named:\n{left}"));
            continue;
        }
        let said = left.split_once("REMOVING").map(|(_, said)| said.to_string()).unwrap_or_default();
        if !said.contains(&service) || !said.contains("systemctl --user disable --now resolute-1a2b3c4d.socket resolute-1a2b3c4d.service") {
            wrong.push(format!("{image}: the removal deletes /usr/bin/resolute and says nothing of {service}, which setup wrote for a data root of its own and which still starts it:\n{said}"));
        }
        if said.contains("resolute-ffffffff") {
            wrong.push(format!("control, {image}: a unit that starts another program was named as starting the deleted binary:\n{said}"));
        }
        if said.contains("resolute-nightly") {
            wrong.push(format!("{image}: resolute-nightly.service, a unit the operator wrote and named, is one setup never writes, and the removal tells them to disable it:\n{said}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

const MUSL: &str = "x86_64-unknown-linux-musl";

fn static_binary(half: &str) -> Option<PathBuf> {
    let installed = Command::new("rustup").args(["target", "list", "--installed"]).output();
    if std::env::consts::ARCH != "x86_64" || !installed.map(|out| String::from_utf8_lossy(&out.stdout).lines().any(|line| line.trim() == MUSL)).unwrap_or(false) || !on_path("minisign") {
        enforcement::may_stand_down(enforcement::REQUIRE_PACKAGES, half, "no static x86-64 binary can be built here (musl target or minisign missing)", "this gate on an x86-64 host with the musl target and minisign");
        return None;
    }
    let home = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("keyed-package-release");
    std::fs::create_dir_all(&home).expect("a directory for the static build");
    let key = home.join("test.key");
    let public = home.join("test.pub");
    if !key.is_file() || !public.is_file() {
        let _ = std::fs::remove_file(&key);
        let _ = std::fs::remove_file(&public);
        let (ok, out) = run(Command::new("minisign").args(["-G", "-W", "-s"]).arg(&key).arg("-p").arg(&public));
        assert!(ok, "the control failed: a signing key could not be generated: {out}");
    }
    let embedded = reads::must_read(&public).lines().nth(1).expect("the key line").trim().to_string();
    let target = home.join("target");
    let (ok, out) = run(Command::new(env!("CARGO"))
        .args(["build", "--locked", "--target", MUSL, "--bin", "resolute"])
        .current_dir(crate_root())
        .env("CARGO_TARGET_DIR", &target)
        .env("RESOLUTE_MINISIGN_PUBKEY", &embedded));
    assert!(ok, "the control failed: a static binary could not be built: {out}");
    Some(target.join(MUSL).join("debug/resolute"))
}

#[test]
fn a_package_removal_stops_the_daemon_it_would_leave_running_on_a_deleted_binary() {
    let half = "a package removal with a daemon running from the package";
    let Some(binary) = static_binary(half) else { return };
    let Some(staged) = staged("removal-daemon", half) else { return };
    let runtime = match containers::a_runtime_that_runs_a_non_root_shell(&[DEBIAN_IMAGE, RPM_IMAGE], containers::NOBODY) {
        Ok(runtime) => runtime,
        Err(why) => {
            enforcement::may_stand_down(enforcement::REQUIRE_PACKAGES, half, &why, containers::RUN_IT_WHERE);
            return;
        }
    };
    let dist = staged.root.join("dist");
    let version = reads::must_read(&staged.root.join("VERSION")).trim().to_string();
    let artifact = format!("resolute-v{version}-x86_64-linux-musl");
    for built in reads::absent_or_list(&dist).into_iter().map(|entry| entry.path()) {
        let _ = std::fs::remove_file(built);
    }
    std::fs::copy(&binary, dist.join(&artifact)).expect("the static artifact");
    let key = release_key::signed_by_a_test_key(&dist.join(&artifact), "staged");
    let (ok, out) = run(Command::new("sh").arg("-c").arg(format!("sha256sum '{artifact}' > '{artifact}.sha256'")).current_dir(&dist));
    assert!(ok, "the control failed: {out}");
    for (script, arch) in [("build-deb.sh", "amd64"), ("build-rpm.sh", "x86_64")] {
        let (ok, out) = run(Command::new("sh").arg(staged.root.join("packaging").join(script)).arg(arch).env("RESOLUTE_BUILD_HOST", "packager").env("RESOLUTE_MINISIGN_PUBKEY", &key));
        assert!(ok, "the control failed: {script} did not build around the static binary: {out}");
    }
    let running = "for p in /proc/[0-9]*; do tr '\\000' ' ' < $p/cmdline 2>/dev/null | grep -q '^resolute daemon start' && echo ${p#/proc/}; done";
    let mut wrong = Vec::new();
    for (image, install, remove) in installs(&staged) {
        let steps: Vec<(&str, String)> = vec![
            ("root", format!("{install} && (useradd -m op 2>/dev/null || adduser op 2>/dev/null || true)")),
            ("op", "cd ~ && (resolute daemon start </dev/null >/tmp/d.log 2>&1 &) ; for tries in $(seq 240); do state=\"$(resolute daemon status </dev/null 2>&1 | head -1)\"; [ \"$state\" = 'state: running' ] && break; sleep 0.5; done; echo \"BEFORE=$state\"".to_string()),
            ("root", format!("echo REMOVING; {remove} 2>&1; sleep 1; left=\"$({running})\"; if [ -n \"$left\" ]; then echo AFTER=still-running; else echo AFTER=stopped; fi; {install}")),
            ("op", "cd ~ && (resolute daemon start </dev/null >/tmp/d2.log 2>&1 &) ; sleep 3; echo \"AGAIN_LOG=$(grep -c 'already running' /tmp/d2.log)\"".to_string()),
        ];
        let Some(out) = in_one_container(&staged, &runtime, image, &steps) else { return };
        if !out.contains("BEFORE=state: running") {
            wrong.push(format!("control, {image}: the daemon did not run from the package before its removal:\n{out}"));
            continue;
        }
        let said = out.split_once("REMOVING").map(|(_, said)| said.to_string()).unwrap_or_default();
        if said.contains("No Resolute daemon is running") || !said.contains("AFTER=stopped") {
            wrong.push(format!("{image}: the removal said no daemon runs, or left one running on a binary it deleted:\n{said}"));
        }
        if !said.contains("AGAIN_LOG=0") {
            wrong.push(format!("{image}: after the removal and a reinstall, `daemon start` found the old daemon still holding the home:\n{said}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

fn in_one_container(staged: &Staged, runtime: &Path, image: &str, steps: &[(&str, String)]) -> Option<String> {
    let (ok, id) = bounded_step(&staged.half, Command::new(runtime).args([
        "run",
        "-d",
        "-v",
        &format!("{}:/pkg:ro", staged.root.join("dist").display()),
        image,
        "sleep",
        "600",
    ]))?;
    assert!(ok, "the control failed: a container would not start: {id}");
    let id = id.lines().last().unwrap_or_default().trim().to_string();
    let mut said = String::new();
    for (user, script) in steps {
        let Some((_, out)) = bounded_step(&staged.half, Command::new(runtime).args(["exec", "--user", user, &id, "sh", "-c", script])) else {
            let _ = containers::bounded(Command::new(runtime).args(["rm", "-f", &id]), containers::A_PROBE_ANSWERS_WITHIN);
            return None;
        };
        said.push_str(&out);
    }
    bounded_step(&staged.half, Command::new(runtime).args(["rm", "-f", &id]))?;
    Some(said)
}

#[test]
fn a_container_where_the_user_cannot_run_a_shell_stands_the_gate_down_with_that_reason() {
    let half = "the probe for a non-root shell in a container";
    let runtime = match container_runtime() {
        Ok(runtime) => runtime,
        Err(why) => {
            enforcement::may_stand_down(enforcement::REQUIRE_PACKAGES, half, &why, "this gate on a host with podman that answers");
            return;
        }
    };
    let hidden = "/usr/lib/x86_64-linux-gnu:mode=0700";
    let why = containers::why_a_non_root_shell_will_not_run(&runtime, DEBIAN_IMAGE, containers::NOBODY, &["--tmpfs", hidden])
        .expect("a container whose libraries the user cannot read ran the user's shell, so the probe cannot see the failure it exists for");
    if why.starts_with("the container runtime did not answer") {
        enforcement::may_stand_down(enforcement::REQUIRE_PACKAGES, half, &why, "this gate on a host with podman that answers");
        return;
    }
    assert!(
        why.starts_with(containers::CANNOT_RUN_A_NON_ROOT_SHELL) && why.contains(&format!("--user {} {DEBIAN_IMAGE} sh -c true", containers::NOBODY)),
        "the stand-down does not say the container cannot run a non-root shell, or does not name the command that showed it: {why}"
    );
    assert!(
        why.to_lowercase().contains("permission denied"),
        "the stand-down does not carry what the runtime said: {why}"
    );
    match containers::why_a_non_root_shell_will_not_run(&runtime, DEBIAN_IMAGE, containers::NOBODY, &[]) {
        None => assert!(
            containers::a_runtime_that_runs_a_non_root_shell(&[DEBIAN_IMAGE], containers::NOBODY).is_ok(),
            "the control failed: this runtime runs a non-root shell in the plain image, and the chooser found no runtime that does"
        ),
        Some(plain) => enforcement::may_stand_down(enforcement::REQUIRE_PACKAGES, "the control half of the non-root shell probe", &plain, containers::RUN_IT_WHERE),
    }
}

#[test]
fn a_container_runtime_that_never_answers_stands_the_gate_down_within_its_bound() {
    let root = resolute::storage::scratch::root().join(format!("a-runtime-that-never-answers-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("a scratch directory");
    let sleeper = root.join("sleeper.pid");
    let stand_in = root.join("podman");
    std::fs::write(&stand_in, format!("#!/bin/sh\nsleep 3600 &\necho $! > '{}'\nwait\n", sleeper.display())).expect("a stand-in runtime");
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).expect("an executable stand-in");
    }
    let within = std::time::Duration::from_secs(3);

    let started = std::time::Instant::now();
    let why = containers::a_runtime_among_that_runs_a_non_root_shell(vec![stand_in.clone()], &[DEBIAN_IMAGE], containers::NOBODY, within)
        .expect_err("a runtime that never answers was chosen to run the gate's containers");
    let took = started.elapsed();
    assert!(
        why.contains("the container runtime did not answer within 3 s") && why.contains(&format!("{} run --rm --user {}", stand_in.display(), containers::NOBODY)),
        "the stand-down does not say the runtime did not answer in time, or does not name the call that hung: {why}"
    );
    assert!(took < std::time::Duration::from_secs(30), "the bound of 3 s took {took:?} to give up, so a hung runtime still hangs the gate");

    let image = containers::runs_an_image(&stand_in, DEBIAN_IMAGE, within).expect_err("a runtime that never answers was said to run an image");
    assert!(image.timed_out, "a runtime that never answered is not told apart from one that refused: {}", image.why);
    assert!(image.why.contains("did not answer within 3 s"), "the image probe does not say the runtime did not answer: {}", image.why);
    let step = containers::bounded(std::process::Command::new(&stand_in).args(["exec", "x", "sh", "-c", "true"]), within)
        .err()
        .expect("a container step against a runtime that never answers came back as answered");
    assert!(step.contains("did not answer within 3 s"), "a bounded step does not say the runtime did not answer: {step}");

    let left = reads::must_read(&sleeper).trim().to_string();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let still_running = reads::a_process_file(std::path::Path::new(&format!("/proc/{left}/stat")))
        .map(|stat| String::from_utf8_lossy(&stat).to_string())
        .and_then(|stat| stat.rsplit(") ").next().and_then(|rest| rest.chars().next()))
        .is_some_and(|state| state != 'Z');
    assert!(!still_running, "the runtime's own child (pid {left}) was left running after the bound gave up on it");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_container_call_that_cannot_be_stopped_from_this_account_still_returns_within_its_bound() {
    let root = resolute::storage::scratch::root().join(format!("a-runtime-that-cannot-be-stopped-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("a scratch directory");
    let stand_in = root.join("podman");
    std::fs::write(&stand_in, "#!/bin/sh\nsleep 3600 &\nwait\n").expect("a stand-in runtime");
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).expect("an executable stand-in");
    }
    let tried = std::sync::Mutex::new(Vec::new());
    let started = std::time::Instant::now();
    let answer = containers::bounded_stopping_with(
        std::process::Command::new(&stand_in).args(["run", "--rm", DEBIAN_IMAGE, "true"]),
        std::time::Duration::from_secs(3),
        std::time::Duration::from_secs(1),
        |group, through_sudo| tried.lock().expect("the attempts").push((group, through_sudo)),
    );
    let took = started.elapsed();
    let tried = tried.into_inner().expect("the attempts");
    if let Some((group, _)) = tried.first() {
        let _ = std::process::Command::new("kill").args(["-KILL", "--", &format!("-{group}")]).status();
    }
    let _ = std::fs::remove_dir_all(&root);
    let unanswered = answer.err().expect("a call nobody could stop came back as answered");
    assert!(unanswered.timed_out, "a call that never answered is not told apart from one that could not start: {}", unanswered.why);
    let why = unanswered.why;
    assert!(
        why.contains("did not answer within 3 s") && why.contains("could not be stopped from this account"),
        "a call whose process this account cannot stop is not said to be one: {why}"
    );
    assert!(
        took < std::time::Duration::from_secs(15),
        "with a 3 s bound and 1 s of grace for each of two stops, the call took {took:?} to come back, so a runtime this account cannot signal still hangs the gate"
    );
    assert_eq!(
        tried.iter().map(|(_, through_sudo)| *through_sudo).collect::<Vec<bool>>(),
        vec![false, true],
        "the bound did not try the group kill and then the same kill through sudo, the privilege the root runtime wrapper runs with: {tried:?}"
    );
}
