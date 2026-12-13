use super::*;
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, atomic::AtomicBool};
use std::time::{Duration, Instant};
#[path = "ssh_daemon.rs"]
mod fixture;
#[path = "processes.rs"]
mod processes;

struct Running(std::process::Child);
impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
struct Rig {
    session: crate::session::live::LiveSession,
    _agent: Running,
    daemon: fixture::Daemon,
    socket: PathBuf,
    project: PathBuf,
    home: PathBuf,
}
impl Rig {
    fn new() -> Option<Self> {
        if !crate::sandbox::spawn::Sandbox::available() {
            crate::enforcement::stood_down(
                "namespace half of the real SSH transport gate",
                Some("this host cannot create the tool namespaces; the Landlock-only half still runs here"),
                "crates/resolute/ops/verify-ssh-transport-in-container.sh with RESOLUTE_REQUIRE_SANDBOX=1",
            );
        }
        for program in [
            "/usr/bin/ssh-agent",
            "/usr/bin/ssh-add",
            "/usr/bin/ssh-keygen",
        ] {
            if !Path::new(program).is_file() {
                crate::enforcement::stood_down(
                    "authenticated confined SSH service",
                    Some("OpenSSH agent/client tools are absent"),
                    "crates/resolute/ops/verify-ssh-transport-in-container.sh",
                );
                return None;
            }
        }
        let mut daemon = match fixture::Daemon::start() {
            Ok(daemon) => daemon,
            Err(reason) => {
                crate::enforcement::stood_down("authenticated confined SSH service", Some(reason), "crates/resolute/ops/verify-ssh-transport-in-container.sh");
                return None;
            }
        };
        let key = daemon.path("identity");
        assert!(
            Command::new("/usr/bin/ssh-keygen")
                .args([
                    "-q",
                    "-t",
                    "ed25519",
                    "-N",
                    "",
                    "-C",
                    "transport-identity",
                    "-f"
                ])
                .arg(&key)
                .status()
                .unwrap()
                .success()
        );
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
        let public = std::fs::read_to_string(daemon.path("identity.pub")).unwrap();
        daemon.authorize(&public);
        let socket = daemon.path("operator-agent");
        let mut agent = Running(
            Command::new("/usr/bin/ssh-agent")
                .args(["-D", "-a"])
                .arg(&socket)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let until = Instant::now() + Duration::from_secs(3);
        while !socket.exists() {
            assert!(agent.0.try_wait().unwrap().is_none());
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(5));
        }
        let loaded = Command::new("/usr/bin/ssh-add")
            .arg(&key)
            .env("SSH_AUTH_SOCK", &socket)
            .output()
            .unwrap();
        assert!(
            loaded.status.success(),
            "{}",
            String::from_utf8_lossy(&loaded.stderr)
        );
        let home = daemon.path("operator-home");
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        let project = daemon.path("project");
        std::fs::create_dir(&project).unwrap();
        let layout = crate::storage::Layout::at(daemon.path("resolute-home"));
        let session = crate::session::live::LiveSession::start(
            &layout,
            Default::default(),
            4096,
            &project.to_string_lossy(),
            "test/model",
            Default::default(),
            None,
            None,
            None,
            None,
        )
        .unwrap();
        Some(Self {
            daemon,
            _agent: agent,
            socket,
            session,
            project,
            home,
        })
    }
    fn target(&self, command: &str) -> Target {
        let user = operator_user().unwrap();
        Target {
            alias: "approved-peer".into(),
            host: self.daemon.address.ip().to_string(),
            peer: self.daemon.address,
            user: Some(user.clone()),
            host_key_alias: None,
            approved_argv: vec![
                "ssh".into(),
                "-p".into(),
                self.daemon.address.port().to_string(),
                format!("{user}@approved-peer"),
                command.into(),
            ],
            approved_git_url: None,
        }
    }
    fn context(&self, target: &Target, known: bool) -> call::Context {
        if known {
            std::fs::write(
                self.home.join(".ssh/known_hosts"),
                format!("approved-peer ssh-ed25519 {}\n", self.daemon.public_key),
            )
            .unwrap();
        }
        let egress = crate::security::egress::Allowlist::parse(&[]).unwrap();
        let session = crate::tools::exec::SessionContext {
            operator_answered: false,
            unconfined_rebel_lift: false,
            evidence: false,
            canary_control: None,
            layout: self.session.layout(),
            project_path: self.project.to_str().unwrap(),
            session_id: self.session.id(),
            call_id: "remote-call",
            policy: Default::default(),
            agent: None,
            seq: 0,
            project: None,
            reporting_enabled: false,
            queue_limits: Default::default(),
            egress: &egress,
            sandbox: true,
            granted_paths: Vec::new(),
            message_approval: None,
        };
        let destination = crate::security::private_egress::Destination {
            host: target.host.clone(),
            peer: target.peer,
            transport: crate::security::private_egress::Transport::Ssh,
            ssh: Some(crate::security::private_egress::SshDestination {
                alias: target.alias.clone(),
                user: target.user.clone(),
                host_key_alias: None,
            }),
        };
        let frozen = crate::security::private_egress::ApprovedSsh {
            argv: target.approved_argv.clone(),
            git_url: target.approved_git_url.clone(),
        };
        let mut context =
            call::prepare_context(&target.approved_argv, &destination, &session, Some(&frozen))
                .unwrap();
        context.operator_home = self.home.clone();
        context.agent_candidates = Some(vec![self.socket.clone()]);
        context
    }
    fn exchange(&self, target: Target, args: Vec<String>, known: bool) -> (i32, Vec<u8>, Vec<u8>) {
        self.exchange_cancelable(target, args, known, false)
    }
    fn exchange_cancelable(
        &self,
        target: Target,
        args: Vec<String>,
        known: bool,
        cut: bool,
    ) -> (i32, Vec<u8>, Vec<u8>) {
        self.exchange_input(target, args, known, cut, &[])
    }
    fn exchange_input(&self, target: Target, args: Vec<String>, known: bool, cut: bool, input: &[u8]) -> (i32, Vec<u8>, Vec<u8>) {
        let context = self.context(&target, known);
        let original = crate::mcp::tokens::random_hex_32().unwrap();
        let mut scope = Some(call::Scope::register_approved_call(&original, context));
        let mut raw = scope.as_ref().unwrap().registered_context().destination.clone();
        raw.ssh = None;
        let (lease, token) = crate::security::private_egress::Lease::issue(raw).unwrap();
        let mut policy = crate::security::egress::Allowlist::parse(&[])
            .unwrap()
            .with_connection_audit(
                &self.daemon.path("connections"),
                self.session.id(),
                "remote-call",
            );
        policy.private_lease = Some(lease);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let door = crate::security::bridge::Open::on_listener(listener, policy).unwrap();
        let _inherited = call::inherit_approved_call(&original, &token).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(15)))
            .unwrap();
        let (server, _) = listener.accept().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let canceled = stop.clone();
        let service =
            std::thread::spawn(move || serve_approved_ssh(server, target, &token, &door, args, canceled));
        if !input.is_empty() {
            crate::security::ssh_frames::write_ssh_frame(&mut client, crate::security::ssh_frames::INPUT, input).unwrap();
        }
        crate::security::ssh_frames::write_ssh_frame(
            &mut client,
            crate::security::ssh_frames::INPUT_END,
            &[],
        )
        .unwrap();
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = loop {
            let (tag, bytes) =
                crate::security::ssh_frames::read_ssh_frame(&mut client).unwrap_or_else(|why| {
                    panic!(
                        "the service did not send a completed result: {why}; stderr={}",
                        String::from_utf8_lossy(&err)
                    )
                });
            match tag {
                crate::security::ssh_frames::OUTPUT => {
                    out.extend(bytes);
                    if cut {
                        drop(scope.take());
                    }
                }
                crate::security::ssh_frames::ERROR => err.extend(bytes),
                crate::security::ssh_frames::EXIT => {
                    break i32::from_be_bytes(bytes.try_into().unwrap());
                }
                _ => panic!("invalid service response"),
            }
        };
        let _ = client.shutdown(std::net::Shutdown::Both);
        let _ = service.join().unwrap();
        drop(scope);
        (code, out, err)
    }
}

#[test]
fn the_confined_parent_authenticates_with_the_filtered_agent_and_preserves_the_remote_result() {
    let Some(rig) = Rig::new() else {
        return;
    };
    let target = rig.target("printf remote-output; printf remote-error >&2; exit 7");
    let args = target.approved_argv[1..].to_vec();
    let (code, out, err) = rig.exchange(target, args, true);
    assert_eq!(code, 7, "{}", String::from_utf8_lossy(&err));
    assert_eq!(out, b"remote-output");
    assert!(String::from_utf8_lossy(&err).contains("remote-error"));
    assert_eq!(
        std::fs::read_to_string(rig.home.join(".ssh/known_hosts")).unwrap(),
        format!("approved-peer ssh-ed25519 {}\n", rig.daemon.public_key)
    );
    eprintln!(
        "measured real private sshd {} authenticated through raw CONNECT, agent relay and confined parent; namespace={}, Landlock ABI={}",
        rig.daemon.address,
        crate::sandbox::spawn::Sandbox::available(),
        crate::sandbox::landlock::abi()
    );
}

#[test]
fn an_authenticated_ssh_lease_never_runs_a_different_remote_action() {
    let Some(rig) = Rig::new() else {
        return;
    };
    let target = rig.target("printf approved");
    let mut args = target.approved_argv[1..].to_vec();
    *args.last_mut().unwrap() = "touch unapproved-action".into();
    let (code, out, err) = rig.exchange(target, args, true);
    assert_ne!(code, 0);
    assert!(out.is_empty());
    assert!(String::from_utf8_lossy(&err).contains("different"));
    assert!(!rig.daemon.path("remote-home/unapproved-action").exists());
    let target = rig.target("printf approved");
    let args = target.approved_argv[1..].to_vec();
    let (code, out, err) = rig.exchange(target, args, true);
    assert_eq!(code, 0, "{}", String::from_utf8_lossy(&err));
    assert_eq!(out, b"approved");
}

#[test]
fn strict_first_contact_queues_only_the_actual_offered_key_after_the_remote_action_fails() {
    let Some(rig) = Rig::new() else {
        return;
    };
    let target = rig.target("touch unapproved-first-contact");
    let args = target.approved_argv[1..].to_vec();
    let (code, _, err) = rig.exchange(target, args, false);
    assert_ne!(code, 0, "{}", String::from_utf8_lossy(&err));
    assert!(
        !rig.daemon
            .path("remote-home/unapproved-first-contact")
            .exists()
    );
    let request = trust::take_review(rig.session.layout(), rig.session.id(), "remote-call")
        .expect("an unknown actual host key must receive its separate post-tool review");
    assert_eq!(request.offer.key, rig.daemon.public_key);
    assert!(
        request.trust_question().unwrap().contains(
            &crate::security::ssh_known_hosts::known_host_fingerprint(&rig.daemon.public_key).unwrap()
        )
    );
    assert!(!rig.session.layout().root().join("ssh-known-hosts").exists());
    drop(request);
}

#[test]
fn dropping_the_approved_call_cuts_an_established_backgrounded_ssh_channel() {
    let Some(rig) = Rig::new() else {
        return;
    };
    let target = rig.target("printf ready; (sleep 30; printf late) & wait");
    let args = target.approved_argv[1..].to_vec();
    let started = Instant::now();
    let (code, out, err) = rig.exchange_cancelable(target, args, true, true);
    assert_ne!(code, 0, "{}", String::from_utf8_lossy(&err));
    assert_eq!(out, b"ready");
    eprintln!(
        "measured call-end shutdown of an established backgrounded SSH channel in {:?}",
        started.elapsed()
    );
}

#[test]
fn the_ordinary_call_still_cannot_connect_to_the_loaded_operator_agent() {
    let Some(rig) = Rig::new() else {
        return;
    };
    let outside = Command::new("/usr/bin/ssh-add")
        .arg("-l")
        .env("SSH_AUTH_SOCK", &rig.socket)
        .output()
        .unwrap();
    assert!(outside.status.success());
    let socket = format!("SSH_AUTH_SOCK={}", rig.socket.display());
    let confinement = crate::sandbox::run::Confinement::standard()
        .in_its_own_tree()
        .with_wall_time(5);
    let policy = crate::security::egress::Allowlist::parse(&[]).unwrap();
    let done = crate::sandbox::run::confined(
        "/usr/bin/env",
        &[&socket, "/usr/bin/ssh-add", "-l"],
        &rig.project,
        confinement,
        &policy,
    )
    .unwrap();
    assert_ne!(
        done.exit_code,
        Some(0),
        "the ordinary call read the operator agent: {}",
        String::from_utf8_lossy(&done.stdout)
    );
    let after = Command::new("/usr/bin/ssh-add")
        .arg("-l")
        .env("SSH_AUTH_SOCK", &rig.socket)
        .output()
        .unwrap();
    assert!(after.status.success());
    assert_eq!(outside.stdout, after.stdout);
    eprintln!(
        "measured loaded-agent control, ordinary-call UNIX denial, and unchanged loaded identities"
    );
}

fn trust_on_terminal(rig: &mut Rig, command: &str) {
    use crate::cli::ui::{
        palette::Paint,
        screen::{Screen, tests_support::Keys},
        statusbar::{Menu, Readouts},
    };
    let mut screen = Screen::at(
        Keys::of(b"y"),
        Menu::new(vec![], vec![], vec![]),
        Readouts::default(),
        Paint::Off,
        rig.project.clone(),
    );
    let call = crate::gateway::ToolCall {
        call_id: "remote-call".into(),
        tool: "Bash".into(),
        args: serde_json::json!({"command":command})
            .as_object()
            .unwrap()
            .clone(),
    };
    let mut outcome =
        crate::tools::exec::Outcome::fail("SSH host key verification failed", Instant::now());
    outcome
        .result
        .insert("exit_code".into(), serde_json::json!(255));
    crate::session::turn::finish_ssh_host_trust(
        &mut screen,
        &mut rig.session,
        &mut Default::default(),
        &call,
        &mut outcome,
        &rig.project,
    )
    .unwrap();
    assert!(!outcome.success);
    assert_eq!(outcome.result["exit_code"], 255);
    assert!(
        rig.session
            .layout()
            .root()
            .join("ssh-known-hosts")
            .is_file()
    );
}

#[test]
fn trusting_an_actual_unknown_key_does_not_replay_the_failed_action_but_a_fresh_call_works() {
    let Some(mut rig) = Rig::new() else {
        return;
    };
    let command = "touch approved-after-retry; printf fresh-call";
    let target = rig.target(command);
    let args = target.approved_argv[1..].to_vec();
    let (code, _, err) = rig.exchange(target, args, false);
    assert_eq!(code, 255, "{}", String::from_utf8_lossy(&err));
    assert!(!rig.daemon.path("remote-home/approved-after-retry").exists());
    trust_on_terminal(&mut rig, command);
    assert!(!rig.daemon.path("remote-home/approved-after-retry").exists());
    assert!(!rig.home.join(".ssh/known_hosts").exists());
    let target = rig.target(command);
    let args = target.approved_argv[1..].to_vec();
    let (code, out, err) = rig.exchange(target, args, false);
    assert_eq!(code, 0, "{}", String::from_utf8_lossy(&err));
    assert_eq!(out, b"fresh-call");
    assert!(rig.daemon.path("remote-home/approved-after-retry").exists());
    eprintln!(
        "measured real offered-key trust through the terminal route, no action replay, unchanged user trust input, and a fresh successful SSH call"
    );
}

fn client_tools_present(programs: &[&str]) -> bool {
    if programs.iter().all(|program| Path::new(program).is_file()) {
        return true;
    }
    crate::enforcement::stood_down(
        "real confined SSH client families",
        Some("a required stock SSH, file-transfer or Git executable is absent"),
        "crates/resolute/ops/verify-ssh-transport-in-container.sh with its complete tools image",
    );
    false
}

impl Rig {
    fn client_target(&self, words: Vec<String>, git_url: Option<String>) -> Target {
        let mut target = self.target("true");
        target.approved_argv = words;
        target.approved_git_url = git_url;
        target
    }
    fn run_client(&self, target: &Target) -> crate::sandbox::run::Completed {
        let context = self.context(target, true);
        let destination = context.destination.clone();
        let (mut lease, token) = crate::security::private_egress::Lease::issue(destination).unwrap();
        lease.approved_ssh = Some(crate::security::private_egress::ApprovedSsh {
            argv: target.approved_argv.clone(),
            git_url: target.approved_git_url.clone(),
        });
        let launch = call::launch_prepared(call::Scope::register_approved_call(&token, context)).unwrap();
        let mut policy = crate::security::egress::Allowlist::parse(&[]).unwrap().with_connection_audit(&self.daemon.path("client-connections"), self.session.id(), "remote-call");
        policy.private_lease = Some(lease);
        let command = std::iter::once(launch.program.as_str())
            .chain(launch.arguments.iter().map(String::as_str))
            .map(super::quote_transport_word)
            .collect::<Vec<_>>()
            .join(" ");
        let namespace = crate::sandbox::spawn::Sandbox::available();
        let _namespace = namespace.then(crate::sandbox::run::namespace_only_here);
        eprintln!("measuring ordinary client boundary: {}", if namespace { "namespaces with Landlock fallback disabled" } else { "Landlock-only host" });
        let done = crate::sandbox::run::confined(
            "/bin/bash",
            &["-c", &format!("exec {command}")],
            &self.project,
            crate::sandbox::run::Confinement::standard().in_its_own_tree().with_wall_time(20),
            &policy,
        ).unwrap();
        drop(launch);
        done
    }
}
fn client_succeeded(done: &crate::sandbox::run::Completed) {
    assert_eq!(done.exit_code, Some(0), "stdout={} stderr={} timed_out={}",
        String::from_utf8_lossy(&done.stdout), String::from_utf8_lossy(&done.stderr), done.timed_out);
    assert!(!done.timed_out);
    assert!(done.breach.is_none());
}

#[test]
fn a_confined_scp_upload_and_download_preserve_bytes_through_the_authenticated_service() {
    if !client_tools_present(&["/usr/bin/scp"]) { return; }
    let Some(rig) = Rig::new() else { return; };
    let remote = rig.daemon.path("remote-home").join("dest");
    std::fs::create_dir(&remote).unwrap();
    let source = rig.project.join("source.txt");
    let payload = b"approved file-transfer bytes\n";
    std::fs::write(&source, payload).unwrap();
    let endpoint = format!("{}@approved-peer", operator_user().unwrap());
    let upload = rig.client_target(vec!["scp".into(), source.to_string_lossy().into_owned(), format!("{endpoint}:dest/upload.txt")], None);
    client_succeeded(&rig.run_client(&upload));
    assert_eq!(std::fs::read(remote.join("upload.txt")).unwrap(), payload);
    let destination = rig.project.join("download.txt");
    let download = rig.client_target(vec!["scp".into(), format!("{endpoint}:dest/upload.txt"), destination.to_string_lossy().into_owned()], None);
    client_succeeded(&rig.run_client(&download));
    assert_eq!(std::fs::read(destination).unwrap(), payload);
    eprintln!("measured real scp upload/download from the ordinary Bash sandbox through framed SSH, pinned private address and filtered agent");
}

#[test]
fn a_confined_sftp_client_retrieves_its_approved_remote_file() {
    if !client_tools_present(&["/usr/bin/sftp", "/usr/lib/openssh/sftp-server"]) { return; }
    let Some(rig) = Rig::new() else { return; };
    let remote = rig.daemon.path("remote-home").join("dest");
    std::fs::create_dir(&remote).unwrap();
    let payload = b"approved SFTP download bytes\n";
    std::fs::write(remote.join("approved-file.txt"), payload).unwrap();
    let target = rig.client_target(vec!["sftp".into(), format!("{}@approved-peer:dest/approved-file.txt", operator_user().unwrap())], None);
    let done = rig.run_client(&target);
    client_succeeded(&done);
    assert_eq!(std::fs::read(rig.project.join("approved-file.txt")).unwrap(), payload);
    eprintln!("measured a real plain sftp file download from the ordinary Bash sandbox under its approved remote path");
}

#[test]
fn a_confined_rsync_upload_preserves_the_approved_destination_and_contents() {
    if !client_tools_present(&["/usr/bin/rsync"]) { return; }
    let Some(rig) = Rig::new() else { return; };
    let remote = rig.daemon.path("remote-home").join("dest");
    std::fs::create_dir(&remote).unwrap();
    let source = rig.project.join("rsync-source.txt");
    let payload = b"approved rsync bytes\n";
    std::fs::write(&source, payload).unwrap();
    let target = rig.client_target(vec!["rsync".into(), "-a".into(), source.to_string_lossy().into_owned(), format!("{}@approved-peer:dest/rsync.txt", operator_user().unwrap())], None);
    client_succeeded(&rig.run_client(&target));
    assert_eq!(std::fs::read(remote.join("rsync.txt")).unwrap(), payload);
    eprintln!("measured real rsync upload through the approved frozen server command from the ordinary Bash sandbox");
}

fn git_fixture(repository: &Path, bare: bool, content: &[u8]) -> String {
    use std::io::Write;
    let mut init = Command::new("/usr/bin/git");
    init.arg("init").arg("-q");
    if bare { init.arg("--bare"); }
    assert!(init.arg(repository).status().unwrap().success());
    let mut hash = Command::new("/usr/bin/git").arg("-C").arg(repository)
        .args(["hash-object", "-w", "--stdin"]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    hash.stdin.take().unwrap().write_all(content).unwrap();
    let hashed = hash.wait_with_output().unwrap();
    assert!(hashed.status.success());
    let object = String::from_utf8(hashed.stdout).unwrap().trim().to_owned();
    assert!(Command::new("/usr/bin/git").arg("-C").arg(repository)
        .args(["update-ref", "refs/tags/approved-reference", &object]).status().unwrap().success());
    object
}
fn git_config(project: &Path, key: &str, value: &str) {
    assert!(Command::new("/usr/bin/git").arg("-C").arg(project).args(["config", key, value]).status().unwrap().success());
}

#[test]
fn a_confined_named_git_remote_uses_the_house_launcher_and_refuses_a_same_host_repository_swap() {
    if !client_tools_present(&["/usr/bin/git"]) { return; }
    let Some(rig) = Rig::new() else { return; };
    let approved = rig.daemon.path("remote-home").join("approved.git");
    let alternate = rig.daemon.path("remote-home").join("alternate.git");
    let object = git_fixture(&approved, true, b"approved repository identity");
    let other = git_fixture(&alternate, true, b"alternate repository identity");
    assert_ne!(object, other);
    git_fixture(&rig.project, false, b"local repository identity");
    let url = |path: &Path| format!("ssh://{}@approved-peer:{}{}", operator_user().unwrap(), rig.daemon.address.port(), path.display());
    git_config(&rig.project, "remote.machine.url", &url(&approved));
    let bypass = rig.project.join("unapproved-launcher-ran");
    let script = rig.project.join("unapproved-ssh");
    std::fs::write(&script, format!("#!/bin/sh\nprintf bypass > {}\nexit 1\n", super::quote_transport_word(&bypass.to_string_lossy()))).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    git_config(&rig.project, "core.sshCommand", &script.to_string_lossy());
    let words = vec!["git".into(), "ls-remote".into(), "machine".into()];
    let frozen = crate::security::private_egress::git_remote_url(&words[1..], &rig.project).unwrap();
    assert_eq!(frozen, url(&approved));
    let target = rig.client_target(words, Some(frozen));
    let done = rig.run_client(&target);
    client_succeeded(&done);
    assert!(String::from_utf8_lossy(&done.stdout).contains(&object));
    assert!(!bypass.exists(), "repository core.sshCommand defeated the house launcher");
    let trace = rig.daemon.path("remote-commands");
    let before = std::fs::read(&trace).unwrap();
    git_config(&rig.project, "remote.machine.url", &url(&alternate));
    let changed = rig.run_client(&target);
    assert_ne!(changed.exit_code, Some(0));
    assert!(String::from_utf8_lossy(&changed.stderr).contains("differs from the approved repository"), "{}", String::from_utf8_lossy(&changed.stderr));
    assert!(!String::from_utf8_lossy(&changed.stdout).contains(&other));
    if let Ok(name) = std::env::var("RESOLUTE_SSH_CLIENT_ENV_PROBE") {
        let expected = if name == "GIT_SSH_VARIANT" { "plink" } else { "/usr/bin/false" };
        assert_eq!(std::env::var(&name).unwrap(), expected);
        eprintln!("measured inherited transport probe {name}");
    }
    assert_eq!(std::fs::read(trace).unwrap(), before, "the replacement repository command reached the real daemon");
    eprintln!("measured real named-remote Git lookup, repository launcher override control and same-host path-swap refusal before remote execution");
}

#[test]
fn a_forged_sftp_write_cannot_leave_the_approved_scp_path() {
    if !client_tools_present(&["/usr/bin/scp", "/usr/lib/openssh/sftp-server"]) { return; }
    let Some(rig) = Rig::new() else { return; };
    let remote = rig.daemon.path("remote-home");
    std::fs::create_dir(remote.join("dest")).unwrap();
    let source = rig.project.join("source.txt");
    std::fs::write(&source, b"approved write control\n").unwrap();
    let target = rig.client_target(vec!["scp".into(), source.to_string_lossy().into_owned(), format!("{}@approved-peer:dest/approved.txt", operator_user().unwrap())], None);
    client_succeeded(&rig.run_client(&target));
    assert_eq!(std::fs::read(remote.join("dest/approved.txt")).unwrap(), b"approved write control\n");
    fn packet(body: &[u8]) -> Vec<u8> {
        let mut bytes = (body.len() as u32).to_be_bytes().to_vec();
        bytes.extend_from_slice(body);
        bytes
    }
    let outside = remote.join("outside-approved-path");
    let path = outside.to_str().unwrap().as_bytes();
    let mut open = vec![3];
    open.extend_from_slice(&1u32.to_be_bytes());
    open.extend_from_slice(&(path.len() as u32).to_be_bytes());
    open.extend_from_slice(path);
    open.extend_from_slice(&26u32.to_be_bytes());
    open.extend_from_slice(&0u32.to_be_bytes());
    let mut input = packet(&[1, 0, 0, 0, 3]);
    input.extend(packet(&open));
    let args = vec!["-s".into(), format!("{}@approved-peer", operator_user().unwrap()), "sftp".into()];
    let (code, _, err) = rig.exchange_input(target, args, true, false, &input);
    assert_ne!(code, 0);
    assert!(String::from_utf8_lossy(&err).contains("outside the approved remote action"), "{}", String::from_utf8_lossy(&err));
    assert!(!outside.exists(), "the forged SFTP request wrote outside the approved destination");
    eprintln!("measured a real scp write control and a forged live SFTP OPEN refusal with the outside sentinel absent");
}

#[test]
fn inherited_git_ssh_environment_cannot_replace_the_approved_transport() {
    if !client_tools_present(&["/usr/bin/git"]) { return; }
    let Some(control) = Rig::new() else { return; };
    drop(control);
    for (name, value) in [("GIT_SSH", "/usr/bin/false"), ("GIT_SSH_COMMAND", "/usr/bin/false"), ("GIT_SSH_VARIANT", "plink")] {
        let mut child = Command::new(std::env::current_exe().unwrap());
        child.args(["--exact", "security::ssh_transport::service_gate::a_confined_named_git_remote_uses_the_house_launcher_and_refuses_a_same_host_repository_swap", "--nocapture"])
            .env_remove("GIT_SSH").env_remove("GIT_SSH_COMMAND").env_remove("GIT_SSH_VARIANT")
            .env(name, value).env("RESOLUTE_SSH_CLIENT_ENV_PROBE", name)
            .stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = processes::Owned::adopt(child.spawn().unwrap());
        let until = Instant::now() + Duration::from_secs(90);
        loop {
            if child.try_wait().unwrap().is_some() { break; }
            if Instant::now() >= until { panic!("the isolated Git transport environment control exceeded its deadline"); }
            std::thread::sleep(Duration::from_millis(10));
        }
        let stdout = child.take_stdout().unwrap();
        let stderr = child.take_stderr().unwrap();
        use std::io::Read;
        let mut out = Vec::new();
        let mut err = Vec::new();
        stdout.take(65536).read_to_end(&mut out).unwrap();
        stderr.take(65536).read_to_end(&mut err).unwrap();
        let status = child.wait().unwrap();
        let combined = format!("{}{}", String::from_utf8_lossy(&out), String::from_utf8_lossy(&err));
        assert!(status.success(), "inherited {name} replaced the approved launcher: {combined}");
        assert!(combined.contains(&format!("measured inherited transport probe {name}")), "the isolated control did not receive its environment: {combined}");
        assert!(combined.contains("measured real named-remote Git lookup"), "the isolated control did not complete a real Git exchange: {combined}");
    }
    eprintln!("measured isolated GIT_SSH, GIT_SSH_COMMAND and GIT_SSH_VARIANT controls with actual approved Git transport and repository-path refusal");
}

#[test]
fn a_confined_git_push_writes_only_the_approved_repository() {
    if !client_tools_present(&["/usr/bin/git"]) { return; }
    let Some(rig) = Rig::new() else { return; };
    let repository = rig.daemon.path("remote-home").join("receive.git");
    assert!(Command::new("/usr/bin/git").args(["init", "-q", "--bare"]).arg(&repository).status().unwrap().success());
    let object = git_fixture(&rig.project, false, b"approved pushed object");
    let url = format!("ssh://{}@approved-peer:{}{}", operator_user().unwrap(), rig.daemon.address.port(), repository.display());
    let words = vec!["git".into(), "push".into(), url.clone(), "refs/tags/approved-reference".into()];
    assert_eq!(crate::security::private_egress::git_remote_url(&words[1..], &rig.project).unwrap(), url);
    let target = rig.client_target(words, Some(url));
    client_succeeded(&rig.run_client(&target));
    let received = Command::new("/usr/bin/git").arg("-C").arg(repository).args(["rev-parse", "refs/tags/approved-reference"]).output().unwrap();
    assert!(received.status.success());
    assert_eq!(String::from_utf8(received.stdout).unwrap().trim(), object);
    eprintln!("measured real git receive-pack through the ordinary Bash sandbox and exact approved repository object identity");
}

#[test]
fn handed_over_ssh_lease_recovers_the_approved_call_from_authenticated_request() {
    let Some(rig) = Rig::new() else { return; };
    let target = rig.target("printf handover-output; printf handover-error >&2; exit 7");
    let context = rig.context(&target, true);
    let (mut lease, token) = crate::security::private_egress::Lease::issue(context.destination.clone()).unwrap();
    lease.approved_ssh = Some(crate::security::private_egress::ApprovedSsh { argv: target.approved_argv.clone(), git_url: None });
    let restored = crate::security::private_egress::Lease::from_handover(lease.handover()).unwrap();
    assert!(restored.token().is_none());
    let scope = call::Scope::register_approved_call(&token, context);
    let mut policy = crate::security::egress::Allowlist::parse(&[]).unwrap().with_connection_audit(&rig.daemon.path("handover-connections"), rig.session.id(), "remote-call");
    policy.private_lease = Some(restored);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let door = crate::security::bridge::Open::on_listener(listener, policy).unwrap();
    let authority = if target.host.contains(':') { format!("[{}]:{}", target.host, target.peer.port()) } else { format!("{}:{}", target.host, target.peer.port()) };
    let material = crate::security::connect_adapter::Material { port, authority, token };
    let mut client = material.connect_with_ssh(Some(&target.approved_argv[1..])).unwrap();
    client.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
    crate::security::ssh_frames::write_ssh_frame(&mut client, crate::security::ssh_frames::INPUT_END, &[]).unwrap();
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = loop {
        let (tag, bytes) = crate::security::ssh_frames::read_ssh_frame(&mut client).unwrap_or_else(|why| panic!("handover bridge did not finish: {why}; {}", String::from_utf8_lossy(&err)));
        match tag {
            crate::security::ssh_frames::OUTPUT => out.extend(bytes),
            crate::security::ssh_frames::ERROR => err.extend(bytes),
            crate::security::ssh_frames::EXIT => break i32::from_be_bytes(bytes.try_into().unwrap()),
            _ => panic!("unexpected handover bridge frame"),
        }
    };
    assert_eq!(code, 7, "{}", String::from_utf8_lossy(&err));
    assert_eq!(out, b"handover-output");
    assert!(String::from_utf8_lossy(&err).contains("handover-error"));
    drop(client);
    drop(door);
    drop(scope);
    eprintln!("measured digest-only lease handover through authenticated SSH bridge, real daemon and filtered agent");
}

#[test]
fn canceling_a_wedged_pre_authentication_peer_stops_the_raw_door_before_output_join() {
    use std::io::{Read, Write};
    use std::sync::atomic::Ordering;
    let Some(rig) = Rig::new() else { return; };
    let mut healthy = TcpStream::connect(rig.daemon.address).unwrap();
    healthy.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let mut identification = [0u8; 256];
    let count = healthy.read(&mut identification).unwrap();
    assert!(identification[..count].starts_with(b"SSH-"), "the real sshd control never sent identification");
    drop(healthy);
    let paused = rig.daemon.pause_pre_authentication();
    let mut stopped_daemon = TcpStream::connect(rig.daemon.address).unwrap();
    stopped_daemon.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
    let waiting = stopped_daemon.read(&mut identification).unwrap_err();
    assert!(matches!(waiting.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock), "the disposable sshd did not stay wedged before authentication");
    let peer = TcpListener::bind((rig.daemon.address.ip(), 0)).unwrap();
    let mut target = rig.target("uptime");
    target.peer = peer.local_addr().unwrap();
    target.approved_argv[2] = target.peer.port().to_string();
    let args = target.approved_argv[1..].to_vec();
    let context = rig.context(&target, true);
    let original = crate::mcp::tokens::random_hex_32().unwrap();
    let scope = call::Scope::register_approved_call(&original, context);
    let mut raw = scope.registered_context().destination.clone();
    raw.ssh = None;
    let (lease, token) = crate::security::private_egress::Lease::issue(raw).unwrap();
    let mut policy = crate::security::egress::Allowlist::parse(&[]).unwrap().with_connection_audit(
        &rig.daemon.path("wedged-connections"), rig.session.id(), "remote-call");
    policy.private_lease = Some(lease);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let door_address = listener.local_addr().unwrap();
    let door = crate::security::bridge::Open::on_listener(listener, policy).unwrap();
    let _inherited = call::inherit_approved_call(&original, &token).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (server, _) = listener.accept().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let canceled = stop.clone();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let service = std::thread::spawn(move || {
        let result = serve_approved_ssh(server, target, &token, &door, args, canceled);
        let _ = done_tx.send(result);
        let _ = release_rx.recv_timeout(Duration::from_secs(5));
        drop(door);
    });
    peer.set_nonblocking(true).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut wedged = loop {
        match peer.accept() {
            Ok((stream, _)) => break stream,
            Err(why) if why.kind() == std::io::ErrorKind::WouldBlock => {
                assert!(Instant::now() < deadline, "approved SSH never reached the pre-authentication peer");
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(why) => panic!("{why}"),
        }
    };
    wedged.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    wedged.set_write_timeout(Some(Duration::from_millis(100))).unwrap();
    let mut banner = [0u8; 256];
    let count = wedged.read(&mut banner).unwrap();
    assert!(banner[..count].starts_with(b"SSH-"), "no genuine SSH pre-authentication control");
    stopped_daemon.write_all(&banner[..count]).unwrap();
    assert!(done_rx.try_recv().is_err(), "silent peer did not keep authentication pending");
    let started = Instant::now();
    drop(scope);
    stop.store(true, Ordering::Release);
    let completed = done_rx.recv_timeout(Duration::from_secs(2));
    let mut door_closed = false;
    while started.elapsed() < Duration::from_secs(2) {
        if TcpStream::connect_timeout(&door_address, Duration::from_millis(20)).is_err() {
            door_closed = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let mut tunnel_closed = false;
    if completed.is_ok() && door_closed {
        while started.elapsed() < Duration::from_secs(3) {
            if wedged.write_all(b"pre-authentication-control\r\n").is_err() {
                tunnel_closed = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    let _ = release_tx.send(());
    let _ = client.shutdown(std::net::Shutdown::Both);
    let _ = wedged.shutdown(std::net::Shutdown::Both);
    let _ = service.join();
    drop(stopped_daemon);
    drop(paused);
    assert!(completed.is_ok(), "cancel left the service waiting on pre-authentication output");
    assert!(door_closed, "cancel left the raw loopback door listening while its owner was retained");
    assert!(tunnel_closed, "cancel left the wedged peer's tunnel open");
    eprintln!("measured healthy real sshd identification, SIGSTOP-wedged sshd before authentication with forwarded SSH identification, pending control, canceled group, closed raw door and cut tunnel in {:?}", started.elapsed());
}
