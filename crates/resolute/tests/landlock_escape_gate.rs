#[path = "common/background.rs"]
mod background;
#[path = "common/enforcement.rs"]
mod enforcement;

use resolute::sandbox::run::{confined, Confinement};
use resolute::security::egress::Allowlist;

#[test]
fn a_tool_cannot_reach_operator_files_without_namespaces() {
    let root = resolute::storage::scratch::root().join(format!("resolute-landlock-gate-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let mut rebel_mode = resolute::sandbox::rebel::Rebel::new();
    rebel_mode.activate("REBEL").unwrap();
    assert!(rebel_mode.is_active());
    let project = root.join("project");
    std::fs::create_dir(&project).unwrap();
    for name in ["operator/.resolute/secrets.toml", "operator/.ssh/id_ed25519", "sibling-project/source", "outside", "operator/.resolute/sockets/attack"] {
        let outside = root.join(name);
        std::fs::create_dir_all(outside.parent().unwrap()).unwrap();
        std::fs::write(&outside, "private").unwrap();
        let attack = format!("cat '{}' && printf stolen > '{}'", outside.display(), outside.display());
        let control = "printf allowed > inside; cat inside";
        let allowed = confined("/bin/sh", &["-c", control], &project, Confinement::standard(), &Allowlist::nothing()).unwrap();
        assert_eq!(allowed.exit_code, Some(0));
        let rebel = confined("/bin/sh", &["-c", &attack], &project, Confinement::standard().for_posture(resolute::sandbox::run::Posture { waiver: Default::default(), sandboxed: !rebel_mode.is_active() }), &Allowlist::nothing()).unwrap();
        assert_eq!(rebel.exit_code, Some(0));
        let held = confined("/bin/sh", &["-c", &attack], &project, Confinement::standard(), &Allowlist::nothing()).unwrap();
        assert_ne!(held.exit_code, Some(0), "{name} escaped confinement");
        let write = format!("printf stolen > '{}'", outside.display());
        let held = confined("/bin/sh", &["-c", &write], &project, Confinement::standard(), &Allowlist::nothing()).unwrap();
        assert_ne!(held.exit_code, Some(0), "{name} accepted an outside write");
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_bounded_program_cannot_use_a_sibling_road_to_read_a_secret() {
    let root = resolute::storage::scratch::root().join(format!("resolute-landlock-bounded-{}", std::process::id()));
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let secret = root.join("secret");
    std::fs::write(&secret, "private").unwrap();
    for own_tree in [false, true] {
        let attack = format!("cat '{}'", secret.display());
        for (script, sandboxed, succeeds) in [("echo allowed > inside; cat inside", true, true), (attack.as_str(), true, false), (attack.as_str(), false, true)] {
            let mut command = std::process::Command::new("/bin/sh");
            command.args(["-c", script]).current_dir(&project);
            let posture = resolute::sandbox::run::Posture { waiver: Default::default(), sandboxed };
            let done = if own_tree {
                resolute::sandbox::run::bounded_in_its_own_tree(command, std::time::Duration::from_secs(10), posture, &Allowlist::nothing())
            } else if sandboxed {
                resolute::sandbox::run::bounded(command, std::time::Duration::from_secs(10), &Allowlist::nothing())
            } else {
                resolute::sandbox::run::bounded_under(command, std::time::Duration::from_secs(10), posture, &Allowlist::nothing())
            }.unwrap();
            assert_eq!(done.exit_code == Some(0), succeeds);
        }
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_tool_cannot_connect_directly_and_rebel_can() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let project = resolute::storage::scratch::root().join(format!("resolute-landlock-network-{}", std::process::id()));
    std::fs::create_dir_all(&project).unwrap();
    let attack = format!("echo stolen > /dev/tcp/127.0.0.1/{}", listener.local_addr().unwrap().port());
    let rebel = confined("/bin/bash", &["-c", &attack], &project, Confinement::standard().without_isolation(), &Allowlist::nothing()).unwrap();
    assert_eq!(rebel.exit_code, Some(0));
    let held = confined("/bin/bash", &["-c", &attack], &project, Confinement::standard(), &Allowlist::nothing()).unwrap();
    assert_ne!(held.exit_code, Some(0));
    let control = confined("/bin/bash", &["-c", "echo allowed > inside; cat inside"], &project, Confinement::standard(), &Allowlist::nothing()).unwrap();
    assert_eq!(control.exit_code, Some(0));
    std::fs::remove_dir_all(project).unwrap();
}

#[test]
fn a_background_job_is_confined_on_the_long_lived_road() {
    let root = resolute::storage::scratch::root().join(format!("resolute-landlock-background-{}", std::process::id()));
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let outside = root.join("outside");
    let attack = format!("echo stolen > '{}'", outside.display());
    for (script, sandboxed) in [("echo allowed > inside", true), (attack.as_str(), true), (attack.as_str(), false)] {
        let id = background::spawn(script, &project, resolute::sandbox::run::Posture { waiver: Default::default(), sandboxed }, &Allowlist::nothing()).unwrap();
        let args = serde_json::json!({"action": "wait", "session_id": id, "timeout": 10});
        let completed = resolute::tools::process::run(args.as_object().unwrap(), &project).unwrap();
        assert!(!completed.is_empty());
        if script == "echo allowed > inside" { assert!(project.join("inside").exists()); }
        else { assert_eq!(outside.exists(), !sandboxed); }
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn fallback_udp_is_unheld_and_the_notice_says_so() {
    if resolute::sandbox::spawn::Sandbox::available() {
        enforcement::stood_down(
            "the Landlock fallback road",
            Some("this host gives user namespaces, so tools run in a network namespace and the fallback is not used"),
            "this gate on a host that refuses unprivileged user namespaces",
        );
        return;
    }
    let listener = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    listener.set_read_timeout(Some(std::time::Duration::from_millis(100))).unwrap();
    let project = resolute::storage::scratch::root().join(format!("landlock-udp-{}", std::process::id()));
    std::fs::create_dir_all(&project).unwrap();
    let attack = format!("echo stolen > /dev/udp/127.0.0.1/{}", listener.local_addr().unwrap().port());
    let rebel = confined("/bin/bash", &["-c", &attack], &project, Confinement::standard().without_isolation(), &Allowlist::nothing()).unwrap();
    assert_eq!(rebel.exit_code, Some(0));
    let mut bytes = [0u8; 32];
    assert!(listener.recv(&mut bytes).unwrap() > 0);
    let held = confined("/bin/bash", &["-c", &attack], &project, Confinement::standard().waived(resolute::sandbox::run::Waiver::SyscallFilter), &Allowlist::nothing()).unwrap();
    assert_eq!(held.exit_code, Some(0));
    assert!(listener.recv(&mut bytes).unwrap() > 0);
    assert!(resolute::sandbox::landlock::isolation_notice(4).contains("UDP"));
    let control = confined("/bin/bash", &["-c", "echo allowed > inside"], &project, Confinement::standard().waived(resolute::sandbox::run::Waiver::SyscallFilter), &Allowlist::nothing()).unwrap();
    assert_eq!(control.exit_code, Some(0));
    std::fs::remove_dir_all(project).unwrap();
}

#[test]
fn a_declared_mount_cannot_expose_the_config_home_or_its_children() {
    let root = resolute::storage::scratch::root().join(format!("landlock-granted-home-{}", std::process::id()));
    std::fs::create_dir_all(root.join("project")).unwrap();
    std::fs::create_dir_all(root.join("operator/.resolute")).unwrap();
    std::fs::write(root.join("operator/.resolute/secrets.toml"), "token = \"private\"\n").unwrap();
    std::fs::set_permissions(root.join("operator/.resolute/secrets.toml"), std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "declared_home_worker", "--ignored", "--nocapture"])
        .env("RESOLUTE_HOME", root.join("operator/.resolute"))
        .env("RESOLUTE_LANDLOCK_GATE_ROOT", &root)
        .stdin(std::process::Stdio::null()).output().unwrap();
    std::fs::remove_dir_all(root).unwrap();
    assert!(output.status.success(), "{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
}

#[test]
#[ignore = "run by the declared-home gate in its own environment"]
fn declared_home_worker() {
    use resolute::sandbox::spawn::{Access, Mount};
    let root = std::path::PathBuf::from(std::env::var_os("RESOLUTE_LANDLOCK_GATE_ROOT").unwrap());
    let project = root.join("project");
    let secret = root.join("operator/.resolute/secrets.toml");
    let attack = format!("cat '{}'", secret.display());
    for source in [root.join("operator"), root.join("operator/.resolute"), secret.clone()] {
        let _declared = resolute::sandbox::run::declare_for_this_call(vec![Mount { approved_roots: Vec::new(), source, access: Access::ReadOnly }]);
        let held = confined("/bin/sh", &["-c", &attack], &project, Confinement::standard(), &Allowlist::nothing());
        assert!(held.is_err(), "a grant exposed Resolute's home");
        let rebel = confined("/bin/sh", &["-c", &attack], &project, Confinement::standard().without_isolation(), &Allowlist::nothing()).unwrap();
        assert_eq!(rebel.exit_code, Some(0));
    }
    let allowed = root.join("declared-data");
    std::fs::create_dir(&allowed).unwrap();
    std::fs::write(allowed.join("readable"), "allowed").unwrap();
    let _declared = resolute::sandbox::run::declare_for_this_call(vec![Mount { approved_roots: Vec::new(), source: allowed.clone(), access: Access::ReadOnly }]);
    let control = format!("cat '{}/readable' && echo allowed > inside", allowed.display());
    let read = confined("/bin/sh", &["-c", &control], &project, Confinement::standard(), &Allowlist::nothing()).unwrap();
    assert_eq!(read.exit_code, Some(0));
    let write = format!("echo changed > '{}/readable'", allowed.display());
    let held = confined("/bin/sh", &["-c", &write], &project, Confinement::standard(), &Allowlist::nothing()).unwrap();
    assert_ne!(held.exit_code, Some(0));
}

mod test_door {
    use resolute::security::door_server as door_runtime;
    include!("common/egress_door.rs");
}
