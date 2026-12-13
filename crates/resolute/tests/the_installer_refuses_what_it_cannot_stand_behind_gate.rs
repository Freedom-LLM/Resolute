#[path = "common/reads.rs"]
mod reads;
#[path = "common/enforcement.rs"]
mod enforcement;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn scratch(tag: &str) -> PathBuf {
    let dir = resolute::storage::scratch::root().join(format!("installer-stands-{tag}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn installer() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("install").join("install.sh")
}

fn executable(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn sourced(body: &str, path_first: Option<&Path>) -> (bool, String) {
    let driver = format!("RESOLUTE_INSTALL_SOURCED=1 . '{}'\n{body}\necho proceeds", installer().display());
    let mut command = Command::new("sh");
    command.arg("-c").arg(&driver).env("RESOLUTE_BASE_URL", "https://release.example.com");
    if let Some(dir) = path_first {
        command.env("PATH", format!("{}:{}", dir.display(), std::env::var("PATH").unwrap_or_default()));
    }
    let out = command.output().expect("sh runs the installer");
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    (said.contains("proceeds"), said)
}

#[test]
fn a_latest_older_than_the_release_the_installer_came_with_is_refused_on_a_fresh_machine() {
    let empty = scratch("floor");
    let (proceeds, said) = sourced(&format!("RELEASED_AS='0.9.0'; VERSION=latest; INSTALL_DIR='{}'; refuse_a_step_back v0.8.2", empty.display()), None);
    assert!(!proceeds && said.contains("older than 0.9.0, the release this installer came with") && said.contains("| RESOLUTE_VERSION=v0.8.2 sh"), "the refusal does not show the piped form a stranger can type, with the version on the sh side: {said}");
    for (released, offered, asked) in [("0.9.0", "v0.9.0", "latest"), ("0.9.0", "v0.9.1", "latest"), ("__FL_RELEASE_VERSION__", "v0.1.0", "latest"), ("0.9.0", "v0.8.2", "v0.8.2")] {
        let (proceeds, said) = sourced(&format!("RELEASED_AS='{released}'; VERSION='{asked}'; INSTALL_DIR='{}'; refuse_a_step_back {offered}", empty.display()), None);
        assert!(proceeds, "the control: {offered} asked as {asked} with an installer from {released} was refused: {said}");
    }
    let _ = std::fs::remove_dir_all(&empty);
}

#[test]
fn a_genuine_signature_made_for_another_artifact_is_refused() {
    let bin = scratch("comment");
    executable(&bin.join("minisign"), "#!/bin/sh\necho 'Signature and comment signature verified'\necho 'Trusted comment: Resolute resolute-v0.8.2-x86_64-linux-musl'\n");
    let check = |asked: &str| sourced(&format!("FL_MINISIGN_PUBKEY='RWQkey'; verify_signature /dev/null /dev/null {asked}"), Some(&bin));
    let (proceeds, said) = check("resolute-v0.9.0-x86_64-linux-musl");
    assert!(!proceeds && said.contains("made for 'Resolute resolute-v0.8.2-x86_64-linux-musl', not for resolute-v0.9.0-x86_64-linux-musl"), "{said}");
    let (proceeds, said) = check("resolute-v0.8.2-x86_64-linux-musl");
    assert!(proceeds, "the control: the artifact the signature names was refused: {said}");
    let _ = std::fs::remove_dir_all(&bin);
}

#[test]
fn the_installer_run_as_root_refuses_unless_asked_to_install_for_root() {
    let bin = scratch("root");
    executable(&bin.join("id"), "#!/bin/sh\necho 0\n");
    let (proceeds, said) = sourced("refuse_root", Some(&bin));
    assert!(!proceeds && said.contains("running as root") && said.contains("| sudo env RESOLUTE_INSTALL_AS_ROOT=1 sh"), "the root refusal does not say how to pass the setting through sudo: {said}");
    let (proceeds, said) = sourced("RESOLUTE_INSTALL_AS_ROOT=1; refuse_root", Some(&bin));
    assert!(proceeds, "{said}");
    let through_sudo = Command::new("env").args(["-i", &format!("PATH={}:/usr/bin:/bin", bin.display()), "env", "RESOLUTE_INSTALL_AS_ROOT=1", "sh", "-c"]).arg(format!("RESOLUTE_INSTALL_SOURCED=1 . '{}'\nrefuse_root\necho proceeds", installer().display())).output().unwrap();
    let passed = String::from_utf8_lossy(&through_sudo.stdout).to_string() + &String::from_utf8_lossy(&through_sudo.stderr);
    assert!(passed.contains("proceeds"), "the form the refusal names, run in an emptied environment as sudo leaves it, is refused again: {passed}");
    let (proceeds, said) = sourced("refuse_root", None);
    assert!(proceeds, "the control: this account is not root and was refused: {said}");
    let _ = std::fs::remove_dir_all(&bin);
}

#[test]
fn an_interrupted_install_leaves_no_staged_binary_behind() {
    let dir = scratch("trap");
    let line = std::fs::read_to_string(installer()).unwrap().lines().find(|line| line.trim_start().starts_with("trap 'rm -rf \"$tmp\"")).expect("the installer sets a trap").trim().to_string();
    std::fs::write(dir.join("resolute.new"), "staged").unwrap();
    std::fs::write(dir.join("resolute.minisig.new"), "staged").unwrap();
    let driver = format!("INSTALL_DIR='{}'; tmp=\"$(mktemp -d)\"; {line}; kill -TERM $$; sleep 5", dir.display());
    let _ = Command::new("sh").arg("-c").arg(&driver).output().unwrap();
    let left: Vec<String> = std::fs::read_dir(&dir).unwrap().filter_map(Result::ok).map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(left.is_empty(), "an interrupt left {left:?} in the install directory");
}

#[test]
fn a_staged_binary_changed_before_its_move_is_not_moved_into_place() {
    let dir = scratch("staged-changed");
    let offered = dir.join("offered");
    executable(&offered, "#!/bin/sh\necho 'resolute 0.9.0'\nprintf 'true\\n' >> \"$0\"\nexit 0\n");
    let previous = dir.join("resolute");
    executable(&previous, "#!/bin/sh\necho 'resolute previous'\n");
    let (proceeds, said) = sourced(&format!("place_binary '{}' '{}' v0.9.0 \"$(sha256sum '{}' | cut -d' ' -f1)\"", offered.display(), previous.display(), offered.display()), None);
    let kept = reads::absent_or_read(&previous);
    let staged_left = dir.join("resolute.new").exists();
    let (unchanged, unchanged_said) = {
        let steady = dir.join("steady");
        executable(&steady, "#!/bin/sh\necho 'resolute 0.9.0'\n");
        sourced(&format!("place_binary '{}' '{}' v0.9.0 \"$(sha256sum '{}' | cut -d' ' -f1)\"", steady.display(), dir.join("placed").display(), steady.display()), None)
    };
    let _ = std::fs::remove_dir_all(&dir);
    assert!(unchanged, "the control failed: a staged binary nobody changed was not moved into place: {unchanged_said}");
    assert!(!proceeds && said.contains("no longer matches the checksum") && said.contains("RESOLUTE_INSTALL_DIR"), "a staged binary changed after it was checked was moved into place, or the refusal does not say what to do: {said}");
    assert!(kept.contains("resolute previous") && !staged_left, "the changed binary replaced the installed one or was left beside it: {kept:?}");
}

#[test]
fn an_install_directory_others_can_write_is_refused_unless_it_is_shared_on_purpose() {
    use std::os::unix::fs::PermissionsExt;
    let root = scratch("shared-dir");
    let check = |mode: u32, shared: bool| {
        let dir = root.join(format!("d{mode:o}{shared}"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(mode)).unwrap();
        let prefix = if shared { "RESOLUTE_INSTALL_DIR_SHARED=1; " } else { "" };
        sourced(&format!("{prefix}refuse_a_directory_others_can_write '{}'", dir.display()), None)
    };
    let own = check(0o755, false);
    let sticky = check(0o1777, false);
    let shared = check(0o775, true);
    let group = check(0o775, false);
    let world = check(0o757, false);
    let _ = std::fs::remove_dir_all(&root);
    assert!(own.0 && sticky.0 && shared.0, "the control failed: a directory only its owner writes, a sticky one, or one declared shared was refused: {own:?} {sticky:?} {shared:?}");
    for (refused, said) in [group, world] {
        assert!(!refused && said.contains("RESOLUTE_INSTALL_DIR_SHARED=1") && said.contains("chmod go-w"), "an install directory others can write was taken, or the refusal does not say how to go on: {said}");
    }
}

#[test]
fn an_install_directory_another_account_owns_is_refused_whatever_its_mode() {
    use std::os::unix::fs::MetadataExt;
    let mine = scratch("owned");
    let me = std::fs::metadata(&mine).unwrap().uid();
    let refused_for = |dir: &Path| sourced(&format!("refuse_a_directory_others_can_write '{}'", dir.display()), None);
    let own = refused_for(&mine);
    let roots = refused_for(Path::new("/usr/bin"));
    let _ = std::fs::remove_dir_all(&mine);
    assert!(own.0 && roots.0, "the control failed: a directory this account or root owns was refused: {own:?} {roots:?}");
    let homes = std::fs::read_dir("/home").expect("/home could not be listed").map(|entry| entry.expect("an entry under /home could not be read").path()).collect::<Vec<_>>();
    let Some(theirs) = homes.into_iter().find(|dir| matches!(std::fs::symlink_metadata(dir), Ok(held) if held.is_dir() && held.uid() != me && held.uid() != 0)) else {
        return enforcement::stood_down("an install directory another account owns", Some("no folder under /home on this host belongs to another account"), "cargo test --test the_installer_refuses_what_it_cannot_stand_behind_gate on a host with a second account");
    };
    let (taken, said) = refused_for(&theirs);
    assert!(!taken && said.contains("belongs to account") && said.contains("RESOLUTE_INSTALL_DIR"), "an install directory another account owns, and so can write whatever its mode, was taken: {said}");
}

#[test]
fn an_install_directory_reached_through_a_link_is_judged_by_where_it_leads() {
    use std::os::unix::fs::PermissionsExt;
    let held = scratch("linked");
    let mine = held.join("mine");
    let shared = held.join("shared");
    std::fs::create_dir_all(&mine).unwrap();
    std::fs::create_dir_all(&shared).unwrap();
    std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o777)).unwrap();
    std::os::unix::fs::symlink(&mine, held.join("to-mine")).unwrap();
    std::os::unix::fs::symlink(&shared, held.join("to-shared")).unwrap();
    let refused_for = |dir: &Path| sourced(&format!("refuse_a_directory_others_can_write '{}'", dir.display()), None);
    let (to_mine, to_shared) = (refused_for(&held.join("to-mine")), refused_for(&held.join("to-shared")));
    let _ = std::fs::remove_dir_all(&held);
    assert!(to_mine.0, "the control failed: a link to a directory only this account can write was refused: {to_mine:?}");
    assert!(!to_shared.0 && to_shared.1.contains("RESOLUTE_INSTALL_DIR"), "a link to a directory every account can write was judged by the link itself and taken: {to_shared:?}");
}

#[test]
fn a_directory_programs_cannot_run_from_is_named_and_not_blamed_on_the_c_library() {
    let dir = scratch("noexec");
    let (proceeds, said) = sourced(&format!("programs_run_in '{}' || echo cannot", dir.display()), None);
    assert!(proceeds && !said.contains("cannot"), "the control: a normal directory was said to run nothing: {said}");
    let blob = dir.join("downloaded");
    std::fs::write(&blob, "not a program").unwrap();
    let (proceeds, said) = sourced(&format!("programs_run_in() {{ return 1; }}; place_binary '{}' '{}/resolute' v0.9.0 \"$(sha256sum '{}' | cut -d' ' -f1)\"", blob.display(), dir.display(), blob.display()), None);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!proceeds && said.contains("mounted noexec") && !said.contains("RESOLUTE_LIBC"), "{said}");
}

#[test]
fn a_pidfile_naming_a_process_that_is_not_resolute_does_not_block_the_install() {
    let home = scratch("pid");
    std::fs::create_dir_all(home.join(".resolute")).unwrap();
    let mut other = Command::new("sleep").arg("30").spawn().unwrap();
    std::fs::write(home.join(".resolute").join("resolute.pid"), other.id().to_string()).unwrap();
    let path = "/usr/bin:/bin";
    let run = || {
        let out = Command::new("sh")
            .arg("-c")
            .arg(format!("RESOLUTE_INSTALL_SOURCED=1 . '{}'\nrefuse_if_daemon_running\necho proceeds", installer().display()))
            .env("HOME", &home)
            .env("PATH", path)
            .env_remove("RESOLUTE_HOME")
            .output()
            .unwrap();
        format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
    };
    let said = run();
    let _ = other.kill();
    let _ = other.wait();
    assert!(said.contains("proceeds"), "a pid reused by another process was taken for the daemon: {said}");
    let daemon_home = home.join("daemon-home");
    std::fs::create_dir_all(&daemon_home).unwrap();
    let mut daemon = Command::new(env!("CARGO_BIN_EXE_resolute")).args(["daemon", "start"]).env("RESOLUTE_HOME", &daemon_home).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(500));
    std::fs::write(home.join(".resolute").join("resolute.pid"), daemon.id().to_string()).unwrap();
    let said = run();
    let _ = daemon.kill();
    let _ = daemon.wait();
    let _ = std::fs::remove_dir_all(&home);
    assert!(!said.contains("proceeds") && said.contains("Daemon is running"), "the control: a running resolute named in the pidfile was not refused: {said}");
    let lines = scratch("cmdline");
    for (argv, daemon) in [
        ("vim\0/home/someone/.resolute/config.toml\0", false),
        ("tail\0-f\0/home/someone/.resolute/daemon.log\0", false),
        ("-bash\0", false),
        ("/home/someone/src/resolute/target/debug/resolutely\0", false),
        ("/usr/bin/resolute\0daemon\0run\0", true),
        ("resolute\0daemon\0start\0", true),
    ] {
        let file = lines.join("cmdline");
        std::fs::write(&file, argv).unwrap();
        let (proceeds, said) = sourced(&format!("started_as_resolute '{}' || exit 3", file.display()), None);
        assert_eq!(proceeds, daemon, "a process started as {:?} was read as {} the daemon: {said}", argv.replace('\0', " "), if daemon { "not" } else { "" });
    }
    let _ = std::fs::remove_dir_all(&lines);
}

#[test]
fn the_release_build_installs_the_dashboard_dependencies_without_running_their_scripts() {
    let tree = scratch("npm");
    let ops = tree.join("crates").join("resolute").join("ops");
    std::fs::create_dir_all(&ops).unwrap();
    std::fs::create_dir_all(tree.join("dashboard")).unwrap();
    std::fs::copy(Path::new(env!("CARGO_MANIFEST_DIR")).join("ops").join("build-dashboard.sh"), ops.join("build-dashboard.sh")).unwrap();
    let bin = tree.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let asked = tree.join("npm-was-asked");
    executable(&bin.join("npm"), &format!("#!/bin/sh\necho \"$@\" >> '{}'\nexit 1\n", asked.display()));
    let _ = Command::new("sh").arg(ops.join("build-dashboard.sh")).env("PATH", format!("{}:/usr/bin:/bin", bin.display())).output().unwrap();
    let said = reads::absent_or_read(&asked);
    let _ = std::fs::remove_dir_all(&tree);
    assert!(said.contains("ci"), "the control: npm was never asked to install the dependencies: {said:?}");
    assert!(said.lines().all(|line| !line.starts_with("ci") || line.contains("--ignore-scripts")), "npm installs the dashboard's dependencies with their install scripts running: {said:?}");
}
