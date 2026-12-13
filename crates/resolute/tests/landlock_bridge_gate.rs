#[path = "common/background.rs"]
mod background;
#[path = "common/enforcement.rs"]
mod enforcement;

use resolute::sandbox::run::{confined, Confinement, Posture};
use resolute::security::egress::Allowlist;
use std::io::{Read, Write};

#[test]
fn fallback_tcp_must_use_the_hostname_checking_bridge_and_rebel_lifts_it() {
    if resolute::sandbox::spawn::Sandbox::available() {
        enforcement::stood_down(
            "the Landlock fallback road",
            Some("this host gives user namespaces, so tools run in a network namespace and the fallback is not used"),
            "this gate on a host that refuses unprivileged user namespaces",
        );
        return;
    }
    let listener = std::net::TcpListener::bind("127.0.0.3:0").unwrap();
    let destination_port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = stop.clone();
    let server = std::thread::spawn(move || {
        while !flag.load(std::sync::atomic::Ordering::SeqCst) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream.set_read_timeout(Some(std::time::Duration::from_secs(2))).unwrap();
                    let mut request = [0u8; 4096];
                    if stream.read(&mut request).unwrap_or(0) > 0 {
                        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\nConnection: close\r\n\r\nallowed");
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(std::time::Duration::from_millis(5)),
                Err(error) => panic!("{error}"),
            }
        }
    });
    let project = resolute::storage::scratch::root().join(format!("landlock-bridge-{}", std::process::id()));
    std::fs::create_dir_all(&project).unwrap();
    let allow = Allowlist::parse(&["127.0.0.3:443".into(), format!("127.0.0.3:{destination_port}")]).unwrap();
    let direct = format!("curl --noproxy '*' --connect-timeout 2 --max-time 3 -sf http://127.0.0.3:{destination_port}/");
    let proxy = format!("curl --connect-timeout 2 --max-time 3 -sf http://127.0.0.3:{destination_port}/");
    let attack = "curl --connect-timeout 2 --max-time 3 -s http://127.0.0.4:443/";
    let held = confined("/bin/sh", &["-c", &direct], &project, Confinement::standard(), &allow).unwrap();
    assert_ne!(held.exit_code, Some(0), "an allowlisted direct TCP route escaped the bridge");
    let control = confined("/bin/sh", &["-c", &proxy], &project, Confinement::standard(), &allow).unwrap();
    assert_eq!(control.exit_code, Some(0), "{}", String::from_utf8_lossy(&control.stderr));
    assert_eq!(control.stdout, b"allowed");
    let port443 = r#"python3 -c 'import socket,errno; s=socket.socket(); result=s.connect_ex(("127.0.0.3",443)); assert result in (errno.EACCES,errno.EPERM), result'"#;
    let blocked443 = confined("/bin/sh", &["-c", port443], &project, Confinement::standard(), &allow).unwrap();
    assert_eq!(blocked443.exit_code, Some(0), "{}", String::from_utf8_lossy(&blocked443.stderr));
    let refused = confined("/bin/sh", &["-c", attack], &project, Confinement::standard(), &allow).unwrap();
    assert!(String::from_utf8_lossy(&refused.stdout).contains("Refused at the egress bridge"), "{}", String::from_utf8_lossy(&refused.stdout));
    let env = "python3 -c 'import os; names=[\"HTTP_PROXY\",\"HTTPS_PROXY\",\"ALL_PROXY\",\"http_proxy\",\"https_proxy\",\"all_proxy\"]; values=[os.environ[n] for n in names]; assert len(set(values))==1 and values[0].startswith(\"http://127.0.0.1:\"); assert not os.environ[\"NO_PROXY\"] and not os.environ[\"no_proxy\"]'";
    let variables = confined("/bin/sh", &["-c", env], &project, Confinement::standard(), &allow).unwrap();
    assert_eq!(variables.exit_code, Some(0), "{}", String::from_utf8_lossy(&variables.stderr));
    let mut rebel = resolute::sandbox::rebel::Rebel::new();
    rebel.activate("REBEL").unwrap();
    let posture = Posture { waiver: Default::default(), sandboxed: !rebel.is_active() };
    let permitted = confined("/bin/sh", &["-c", &direct], &project, Confinement::standard().for_posture(posture), &Allowlist::nothing()).unwrap();
    assert_eq!(permitted.exit_code, Some(0));
    assert_eq!(permitted.stdout, b"allowed");
    let names = resolute::security::egress::PROXY_VARS;
    let inherited: std::collections::BTreeMap<_, _> = names.iter().filter_map(|name| std::env::var(name).ok().map(|value| (name.to_string(), value))).collect();
    let show = r#"python3 -c 'import os,json; names=["HTTP_PROXY","HTTPS_PROXY","ALL_PROXY","SOCKS_PROXY","http_proxy","https_proxy","all_proxy"]; print(json.dumps({n:os.environ[n] for n in names if n in os.environ}))'"#;
    let rebel_environment = confined("/bin/sh", &["-c", show], &project, Confinement::standard().for_posture(posture), &Allowlist::nothing()).unwrap();
    let observed: std::collections::BTreeMap<String, String> = serde_json::from_slice(&rebel_environment.stdout).unwrap();
    assert!(observed == inherited, "Rebel Mode received an enforced proxy environment");
    let tunnel = format!(r#"python3 -c 'import os,socket,urllib.parse; p=urllib.parse.urlparse(os.environ["HTTPS_PROXY"]); s=socket.create_connection((p.hostname,p.port),2); s.sendall(b"CONNECT 127.0.0.3:{destination_port} HTTP/1.1\r\nHost: 127.0.0.3:{destination_port}\r\n\r\n"); head=b"";
while not head.endswith(b"\r\n\r\n"): head+=s.recv(1)
assert b"200" in head,head
s.sendall(b"GET / HTTP/1.1\r\nHost: 127.0.0.3:{destination_port}\r\nConnection: close\r\n\r\n"); body=b"";
while True:
 chunk=s.recv(4096)
 if not chunk: break
 body+=chunk
assert body.endswith(b"allowed"),body
print("allowed")'"#);
    let tunneled = confined("/bin/sh", &["-c", &tunnel], &project, Confinement::standard(), &allow).unwrap();
    assert_eq!(tunneled.exit_code, Some(0), "{}", String::from_utf8_lossy(&tunneled.stderr));
    assert_eq!(tunneled.stdout, b"allowed\n");
    let waived = confined("/bin/sh", &["-c", &proxy], &project, Confinement::standard().waived(resolute::sandbox::run::Waiver::SyscallFilter), &allow).unwrap();
    assert_eq!(waived.stdout, b"allowed");
    for own_tree in [false, true] {
        for (script, succeeds) in [(&proxy, true), (&direct, false)] {
            let mut command = std::process::Command::new("/bin/sh");
            command.args(["-c", script]).current_dir(&project);
            let done = if own_tree {
                resolute::sandbox::run::bounded_in_its_own_tree(command, std::time::Duration::from_secs(5), Posture::default(), &allow)
            } else {
                resolute::sandbox::run::bounded(command, std::time::Duration::from_secs(5), &allow)
            }.unwrap();
            assert_eq!(done.exit_code == Some(0), succeeds);
        }
    }
    for (script, succeeds) in [(&proxy, true), (&direct, false)] {
        let job = format!("{script} > bridge-result; echo $? > bridge-status");
        let id = background::spawn(&job, &project, Posture::default(), &allow).unwrap();
        let args = serde_json::json!({"action": "wait", "session_id": id, "timeout": 10});
        resolute::tools::process::run(args.as_object().unwrap(), &project).unwrap();
        assert_eq!(std::fs::read_to_string(project.join("bridge-status")).unwrap().trim() == "0", succeeds);
        if succeeds { assert_eq!(std::fs::read(project.join("bridge-result")).unwrap(), b"allowed"); }
    }
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    server.join().unwrap();
    std::fs::remove_dir_all(project).unwrap();
}

#[test]
fn startup_and_doctor_do_not_claim_udp_or_bridge_port_address_enforcement() {
    assert!(!resolute::security::egress::egress_is_enforced_for(&Confinement::standard()), "partial Landlock egress was reported as full enforcement");
    for text in [resolute::sandbox::landlock::isolation_notice(4), resolute::security::bridge::Posture::UnavailableOnThisHost.doctor_sentence()] {
        assert!(text.contains("bridge"), "{text}");
        assert!(text.contains("UDP"), "{text}");
        assert!(text.contains("another host"), "{text}");
        assert!(text.contains("not enforced") || text.contains("not held"), "{text}");
    }
    assert!(resolute::sandbox::landlock::isolation_notice(3).contains("egress"));
    assert!(resolute::sandbox::Degradation::SeccompOnly.notice().unwrap().contains("UDP"));
}

mod test_door {
    use resolute::security::door_server as door_runtime;
    include!("common/egress_door.rs");
}

#[test]
fn landlock_port_rules_do_not_restrict_the_destination_address() {
    use std::os::unix::process::CommandExt;
    let listener = std::net::TcpListener::bind("127.0.0.2:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let project = resolute::storage::scratch::root().join(format!("landlock-port-address-{}", std::process::id()));
    std::fs::create_dir_all(&project).unwrap();
    let prepared = resolute::sandbox::landlock::Prepared::for_tool(&project, &project, &[]).unwrap().unwrap();
    prepared.grant_bridge_port(port).unwrap();
    let script = format!("echo limitation > /dev/tcp/127.0.0.2/{port}");
    let mut command = std::process::Command::new("/bin/bash");
    command.args(["-c", &script]).current_dir(&project);
    // SAFETY: the closure installs the prepared ruleset using only syscalls in the child.
    unsafe { command.pre_exec(move || prepared.install_landlock_here()); }
    let result = command.output().unwrap();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    let (mut stream, _) = listener.accept().unwrap();
    let mut body = String::new();
    stream.read_to_string(&mut body).unwrap();
    assert!(body.contains("limitation"));
    assert!(resolute::sandbox::landlock::isolation_notice(4).contains("another host"));
    std::fs::remove_dir_all(project).unwrap();
}

#[test]
fn bridge_variables_replace_credentials_without_restoring_credential_values() {
    let root = resolute::storage::scratch::root().join(format!("bridge-credential-environment-{}", std::process::id()));
    std::fs::create_dir_all(root.join("home")).unwrap();
    std::fs::create_dir_all(root.join("project")).unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "credential_bridge_worker", "--ignored", "--nocapture"])
        .env("RESOLUTE_HOME", root.join("home"))
        .env("BRIDGE_GATE_ROOT", &root)
        .env("HTTP_PROXY", "proxy-credential-value")
        .env("BRIDGE_GATE_CREDENTIAL", "credential-value").output().unwrap();
    assert!(output.status.success(), "{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
#[ignore = "invoked by the credential bridge parent gate in an isolated environment"]
fn credential_bridge_worker() {
    let root = std::path::PathBuf::from(std::env::var_os("BRIDGE_GATE_ROOT").unwrap());
    for name in ["BRIDGE_GATE_CREDENTIAL", "HTTP_PROXY"] {
        std::fs::write(root.join("home/config.toml"), format!("[model]\nbackend = 'custom'\nid = 'test/model'\nbase_url = 'http://127.0.0.1:9'\napi_key = '${{{name}}}'\n")).unwrap();
        resolute::config::load_for_cwd(&root.join("project")).unwrap();
    }
    let command = r#"python3 -c 'import os; assert os.environ["HTTP_PROXY"].startswith("http://127.0.0.1:"); assert "BRIDGE_GATE_CREDENTIAL" not in os.environ; assert "proxy-credential-value" not in os.environ.values(); assert "credential-value" not in os.environ.values()'"#;
    let result = confined("/bin/sh", &["-c", command], &root.join("project"), Confinement::standard(), &Allowlist::nothing()).unwrap();
    assert_eq!(result.exit_code, Some(0), "{}", String::from_utf8_lossy(&result.stderr));
}
