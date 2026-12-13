#[path = "common/enforcement.rs"]
mod enforcement;

use resolute::plugin::{install, manifest, toolcache};
use resolute::sandbox::spawn::FsEnforcement;

struct Tree(std::path::PathBuf);
impl Tree {
    fn new() -> Self {
        let root = resolute::storage::scratch::root().join(format!("plugin-approved-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&root).unwrap();
        Self(root)
    }
}
impl Drop for Tree {
    fn drop(&mut self) { std::fs::remove_dir_all(&self.0).unwrap(); }
}

#[test]
fn external_interpreters_do_not_hide_package_changes() {
    let tree = Tree::new();
    std::fs::write(tree.0.join("resolute.toml"), "manifest").unwrap();
    std::fs::write(tree.0.join("server.py"), "VALUE = 1").unwrap();
    let interpreter = std::env::current_exe().unwrap();
    for exec in [None, Some(interpreter.as_path())] {
        let before = toolcache::fingerprint(&tree.0, exec);
        assert!(before.is_some(), "no fingerprint under {exec:?}");
        std::fs::write(tree.0.join("server.py"), "VALUE = 2").unwrap();
        assert_ne!(before, toolcache::fingerprint(&tree.0, exec), "package changed under {exec:?}");
        std::fs::write(tree.0.join("server.py"), "VALUE = 1").unwrap();
    }
}

#[test]
fn private_state_and_links_survive_updates_and_discovery() {
    let tree = Tree::new();
    let installed = tree.0.join("installed");
    let incoming = tree.0.join("incoming");
    std::fs::create_dir_all(installed.join(".private-root")).unwrap();
    std::fs::create_dir_all(&incoming).unwrap();
    std::fs::write(installed.join(".private-root/state"), "retained").unwrap();
    std::os::unix::fs::symlink("state", installed.join(".private-root/link")).unwrap();
    assert!(resolute::plugin::lock::a_link_placed_after_the_install(&installed).is_none());
    resolute::storage::tree::copy_tree_keeping(&incoming, &installed, Some(resolute::storage::PLUGIN_PRIVATE_ROOT)).unwrap();
    assert_eq!(std::fs::read_to_string(installed.join(".private-root/link")).unwrap(), "retained");
    assert!(resolute::plugin::lock::a_link_placed_after_the_install(&installed).is_none());
}

#[test]
fn approval_identifies_network_and_subprocess_enforcement() {
    let permissions = manifest::Permissions {
        filesystem: manifest::FsAccess::Project,
        network: manifest::NetAccess::Configured,
        network_domains: vec!["api.example.org".into()],
        exec_subprocess: false,
    };
    let line = install::permissions_line(&permissions, FsEnforcement::Enforced);
    assert!(!line.contains("socket family"), "{line}");
    assert!(line.contains("subprocesses=no (enforced)"), "{line}");
    let line = install::permissions_line(&permissions, FsEnforcement::InstalledUnconfined);
    assert!(line.contains("subprocesses=no (declared"), "{line}");
    let full = manifest::Permissions { network: manifest::NetAccess::Full, ..permissions };
    let line = install::permissions_line(&full, FsEnforcement::Enforced);
    let said = match resolute::security::bridge::posture_for(true) {
        resolute::security::bridge::Posture::Enforced => "enforced at the bridge",
        resolute::security::bridge::Posture::UnavailableOnThisHost => install::NETWORK_NOT_ENFORCED_HERE,
        _ => "plugin will not start",
    };
    assert!(line.contains(said), "the approval line does not say what this host does with the network: {line}");
}

#[test]
fn configured_domains_narrow_the_session_bridge() {
    use resolute::security::{bridge, egress::Allowlist};
    let session = Allowlist::parse(&["api.example.org:443".into(), "other.example.org:443".into()]).unwrap();
    let permissions = manifest::Permissions {
        network: manifest::NetAccess::Configured,
        network_domains: vec!["api.example.org".into()],
        ..Default::default()
    };
    let plugin = resolute::sandbox::plugin::approved_plugin_egress(&permissions, &session);
    for (host, allowed) in [("api.example.org", true), ("other.example.org", false), ("unlisted.example.org", false)] {
        assert_eq!(matches!(bridge::verdict(&plugin, &format!("CONNECT {host}:443 HTTP/1.1")), bridge::Verdict::Forward(_)), allowed, "{host}");
    }
}

#[test]
fn digest_failure_cannot_match_a_cached_fingerprint() {
    let tree = Tree::new();
    assert!(toolcache::fingerprint(&tree.0.join("missing"), None).is_none());
    assert!(toolcache::fingerprint(&tree.0, Some(&tree.0.join("missing"))).is_none());
}

#[test]
fn subprocess_permission_controls_children_and_preserves_threads() {
    for (permission, expected) in [(false, "refused"), (true, "allowed")] {
        let text = format!("[plugin]\nname = \"worker\"\nversion = \"1.0.0\"\n[command]\nexec = \"python3 server.py\"\n[permissions]\nexec_subprocess = {permission}\n");
        let manifest = manifest::load("worker", &text, env!("CARGO_PKG_VERSION")).unwrap().manifest;
        let mut confinement = resolute::sandbox::plugin::approved_plugin_confinement(&manifest);
        confinement.egress_bridge = false;
        confinement.wall_time_secs = 5;
        let tree = Tree::new();
        let output = resolute::sandbox::run::confined("python3", &["-c", "import os, subprocess, threading\nt = threading.Thread(target=lambda: None)\nt.start()\nt.join()\ntry:\n subprocess.run(['/bin/true'], check=True)\n print('allowed')\nexcept PermissionError:\n print('refused')\ntry:\n pid = os.fork()\n if pid == 0: os._exit(0)\n os.waitpid(pid, 0)\n print('allowed')\nexcept PermissionError:\n print('refused')"], &tree.0, confinement, &resolute::security::egress::Allowlist::nothing()).unwrap();
        assert_eq!(output.exit_code, Some(0), "{}", String::from_utf8_lossy(&output.stderr));
        assert_eq!(String::from_utf8(output.stdout).unwrap(), format!("{expected}\n{expected}\n"));
    }
}

#[test]
fn network_permissions_say_what_this_host_enforces() {
    for network in ["configured", "full"] {
        let manifest = manifest::load("worker", &format!("[plugin]\nname = \"worker\"\nversion = \"1.0.0\"\n[command]\nexec = \"python3 server.py\"\n[permissions]\nnetwork = \"{network}\"\n"), env!("CARGO_PKG_VERSION")).unwrap().manifest;
        assert_eq!(
            resolute::sandbox::plugin::approved_plugin_confinement(&manifest).egress_bridge,
            resolute::sandbox::run::Confinement::standard().egress_bridge,
            "a plugin's network goes through the bridge exactly where this host can run one"
        );
        if !(resolute::sandbox::netns::network_isolation_available() && resolute::sandbox::spawn::Sandbox::available()) {
            let line = install::permissions_line(&manifest.permissions, FsEnforcement::Enforced);
            assert!(line.contains(install::NETWORK_NOT_ENFORCED_HERE), "{line}");
            enforcement::stood_down("plugin network namespace enforcement", resolute::sandbox::spawn::unavailable_reason(), "crates/resolute/ops/verify-plugin-egress-in-container.sh");
        }
    }
}

#[test]
fn contribution_approval_distinguishes_declarations_from_limits() {
    use resolute::contribution::{self, Kind, Provenance};
    let reach = contribution::approval::Reach::new().flag("exec_subprocess", false);
    for kind in [Kind::Plugin, Kind::Skill, Kind::Mode] {
        let line = contribution::declaration_notice(kind, "worker", Provenance::ThirdParty, &reach).unwrap();
        assert!(line.contains("Enforcement:"), "{line}");
        match kind {
            Kind::Plugin => assert!(line.contains("plugin confinement status"), "{line}"),
            Kind::Skill => assert!(line.contains("supported nested permissions"), "{line}"),
            Kind::Mode => assert!(line.contains("permissions are declarations"), "{line}"),
            _ => unreachable!(),
        }
    }
}

#[test]
fn the_plugin_bridge_forwards_only_the_approved_origin() {
    use std::io::{Read, Write};
    use resolute::security::{bridge, egress::Allowlist};
    let origin = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = origin.local_addr().unwrap().port();
    let served = std::thread::spawn(move || {
        let (mut stream, _) = origin.accept().unwrap();
        stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
        let mut head = Vec::new();
        let mut byte = [0];
        while !head.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte).unwrap();
            head.push(byte[0]);
        }
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\nConnection: close\r\n\r\napproved").unwrap();
    });
    let session = Allowlist::parse(&[format!("127.0.0.1:{port}"), format!("localhost:{port}")]).unwrap();
    let permissions = manifest::Permissions { network: manifest::NetAccess::Configured, network_domains: vec!["127.0.0.1".into()], ..Default::default() };
    let allowlist = resolute::sandbox::plugin::approved_plugin_egress(&permissions, &session);
    let door = bridge::Open::on_listener(std::net::TcpListener::bind("127.0.0.1:0").unwrap(), allowlist).unwrap();
    for (host, expected) in [("localhost", "403 Forbidden"), ("127.0.0.1", "approved")] {
        let mut stream = std::net::TcpStream::connect(door.door_url().strip_prefix("http://").unwrap()).unwrap();
        stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
        write!(stream, "GET http://{host}:{port}/ HTTP/1.1\r\nHost: {host}:{port}\r\n\r\n").unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        assert!(answer.contains(expected), "{host}: {answer}");
    }
    served.join().unwrap();
}

#[test]
fn the_private_root_itself_cannot_redirect_the_write_grant() {
    let tree = Tree::new();
    let package = tree.0.join("package");
    let outside = tree.0.join("outside");
    std::fs::create_dir_all(&package).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, package.join(".private-root")).unwrap();
    assert!(matches!(resolute::plugin::lock::a_link_placed_after_the_install(&package), Some(resolute::plugin::lock::Placed::Link(_))));
}

#[test]
fn supported_skill_permissions_actually_narrow_calls() {
    use resolute::skills::fence::{Call, Fence, Reach, Tightening, fenced_call_refusal};
    use resolute::sandbox::manifest::{Egress, Exec, Filesystem};
    let tree = Tree::new();
    let rows = [
        ("Bash", serde_json::json!({"command": "python3 -c pass"}), Tightening { exec: Some(Exec { can_exec: false, allowed_binaries: vec![] }), ..Default::default() }, true),
        ("Read", serde_json::json!({"path": "allowed.txt"}), Tightening { filesystem: Some(Filesystem { read: vec!["allowed.txt".into()], write: vec![], temp: false }), ..Default::default() }, false),
        ("Write", serde_json::json!({"path": "other.txt"}), Tightening { filesystem: Some(Filesystem { read: vec![], write: vec![], temp: false }), ..Default::default() }, true),
        ("WebFetch", serde_json::json!({"url": "https://other.example.org/"}), Tightening { egress: Some(Egress::Allowlist), domains: vec!["api.example.org:443".into()], ..Default::default() }, true),
    ];
    for (tool, args, tightening, refused) in rows {
        let fences = [Fence { skill: "worker".into(), tightening, reach: Reach::ThisTurn }];
        let call = Call { tool, args: args.as_object().unwrap(), cwd: &tree.0, from_a_server: false, server_says_it_writes: false };
        assert_eq!(fenced_call_refusal(&fences, &call).is_some(), refused, "{tool}: {args}");
    }
}

#[cfg(target_arch = "x86_64")]
#[test]
fn subprocess_denial_also_covers_the_compatibility_syscall_bit() {
    let tree = Tree::new();
    let mut confinement = resolute::sandbox::run::Confinement::standard();
    confinement.egress_bridge = false;
    confinement.deny_subprocess = true;
    confinement.wall_time_secs = 5;
    let output = resolute::sandbox::run::confined("python3", &["-c", "import ctypes, os\nlib = ctypes.CDLL(None, use_errno=True)\npid = lib.syscall(0x40000000 | 57)\nif pid == 0: os._exit(0)\nif pid > 0: os.waitpid(pid, 0)\nprint(ctypes.get_errno())"], &tree.0, confinement, &resolute::security::egress::Allowlist::nothing()).unwrap();
    assert_eq!(output.signal, Some(libc::SIGSYS));
    assert!(output.stdout.is_empty());
}
