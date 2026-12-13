#[path = "common/enforcement.rs"]
mod enforcement;
use resolute::{install::tools, sandbox::{run, spawn}};

struct Fixture(std::path::PathBuf);
impl Drop for Fixture { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }

#[test]
fn installed_user_tools_persist_and_later_sessions_cannot_rewrite_them() {
    use std::os::unix::fs::PermissionsExt;
    if std::env::var_os("RESOLUTE_MANAGED_TOOLS_GATE").is_none() {
        let fixture = Fixture(std::path::PathBuf::from("/var/tmp").join(format!("managed-install-protected-{}", std::process::id())));
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "installed_user_tools_persist_and_later_sessions_cannot_rewrite_them", "--nocapture"])
            .env("RESOLUTE_MANAGED_TOOLS_GATE", &fixture.0).env("RESOLUTE_HOME", fixture.0.join("data"))
            .output().unwrap();
        eprint!("{}", String::from_utf8_lossy(&output.stderr));
        print!("{}", String::from_utf8_lossy(&output.stdout));
        assert!(output.status.success());
        return;
    }
    let fixture = Fixture(std::path::PathBuf::from(std::env::var_os("RESOLUTE_MANAGED_TOOLS_GATE").unwrap()));
    let home = fixture.0.join("data");
    let external = Fixture(std::path::PathBuf::from("/var/tmp").join(format!("managed-external-target-{}", resolute::session::live::new_id())));
    std::fs::create_dir_all(&external.0).unwrap();
    let external_grant = resolute::sandbox::grants::Grant::standing("Bash", resolute::sandbox::grants::Scope::new("evidence", format!("{}/**", external.0.display())));
    let external_mounts = resolute::sandbox::grants::paths_granted_to("Bash", [&external_grant].into_iter());
    assert_eq!(external_mounts.len(), 1, "the real external target needs a visible read-only mount");
    let project = fixture.0.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let store = tools::Store::prepare_tools_store(&home).unwrap();
    std::fs::write(home.join("private-data"), "private").unwrap();
    let stub = project.join("pip");
    std::fs::write(&stub, r#"#!/bin/sh
mkdir -p "$PYTHONUSERBASE/bin"
printf '#!/bin/sh\nprintf persistent\nif [ -n "$1" ]; then printf no > "$1"; fi\n' > "$PYTHONUSERBASE/bin/managed-installed"
chmod +x "$PYTHONUSERBASE/bin/managed-installed"
if command -v python3 >/dev/null; then
python3 -c 'import site,pathlib; p=pathlib.Path(site.getusersitepackages()); p.mkdir(parents=True,exist_ok=True); (p/"managed_fixture.py").write_text("VALUE = 267\n")'
fi
"#).unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(home.join("config.toml"), "sandbox = true\n[network]\negress_allowlist = []\n").unwrap();
    let config = resolute::config::load(&resolute::config::load::Paths { system_dir:fixture.0.join("system"), user_dir:home.clone(), project_dir:project.join(".resolute") }).unwrap();
    let _config = resolute::config::held::hold_for_this_session(&project, config);
    if !spawn::Sandbox::available() && resolute::sandbox::landlock::abi() < 3 {
        enforcement::stood_down("managed tools filesystem confinement", spawn::unavailable_reason(), "crates/resolute/ops/verify-sandbox-in-container.sh");
        return;
    }
    if !spawn::Sandbox::available() {
        enforcement::stood_down("managed tools namespace mounts", spawn::unavailable_reason(), "crates/resolute/ops/verify-sandbox-in-container.sh");
    }
    let confinement = run::Confinement::standard().in_its_own_tree().with_wall_time(5);
    let closed = resolute::security::egress::Allowlist::nothing();
    let layout = resolute::storage::Layout::at(&home);
    let mut context = resolute::tools::exec::SessionContext { operator_answered: false, unconfined_rebel_lift: false, evidence: false, canary_control: None, layout: &layout, project_path: project.to_str().unwrap(), session_id: "s_tools", call_id: "c_install", policy: Default::default(), agent: None, seq: 0, project: None, reporting_enabled: false, queue_limits: Default::default(), egress: &closed, sandbox: true, granted_paths: Vec::new(), message_approval: None };
    let installed = ordinary_call::run_with("Bash", &serde_json::json!({"command":"./pip install --user fixture"}), &project, Some(&context));
    assert!(installed.success, "{:?}", installed.error);
    assert_eq!(installed.result["exit_code"], 0, "{:?}", installed.result);
    let stage=installed.result["managed_install"]["stage"].as_str().expect("the install was not staged for review");
    let review=tools::reviewed_install(&home,stage).unwrap();
    assert!(!review.executables.is_empty());
    tools::publish_install(&home,stage).unwrap();
    let later = ordinary_call::run_with("Bash", &serde_json::json!({"command":"managed-installed"}), &project, Some(&context));
    assert!(later.success, "{:?}", later.error);
    assert!(serde_json::to_string(&later.result).unwrap().contains("persistent"));
    let write_command = format!("echo unapproved > '{}/python/bin/unapproved'", store.root.display());
    let unapproved = ordinary_call::run_with("Bash", &serde_json::json!({"command":write_command}), &project, Some(&context));
    assert_ne!(unapproved.result.get("exit_code"), Some(&serde_json::json!(0)));
    assert!(!store.root.join("python/bin/unapproved").exists());

    if resolute::install::optional::on_path("python3") {
        let imported = ordinary_call::run_with("Bash", &serde_json::json!({"command":"python3 -c 'import managed_fixture; print(managed_fixture.VALUE)'"}), &project, Some(&context));
        assert!(imported.success, "{:?}", imported.error);
        assert!(serde_json::to_string(&imported.result).unwrap().contains("267"));
    } else {
        enforcement::may_stand_down(enforcement::REQUIRE_PACKAGES, "persistent Python module import", "python3 is not installed", "crates/resolute/ops/verify-sandbox-in-container.sh");
    }
    let npm = project.join("npm");
    std::fs::write(&npm, r#"#!/bin/sh
mkdir -p "$npm_config_prefix/bin"
printf '#!/bin/sh\nprintf npm-persistent' > "$npm_config_prefix/bin/managed-npm"
chmod +x "$npm_config_prefix/bin/managed-npm"
"#).unwrap();
    std::fs::set_permissions(&npm, std::fs::Permissions::from_mode(0o700)).unwrap();
    let installed = ordinary_call::run_with("Bash", &serde_json::json!({"command":"./npm install -g fixture"}), &project, Some(&context));
    assert!(installed.success, "{:?}", installed.error);
    assert_eq!(installed.result["exit_code"], 0, "{:?}", installed.result);
    let stage=installed.result["managed_install"]["stage"].as_str().expect("the install was not staged for review");
    let review=tools::reviewed_install(&home,stage).unwrap();
    assert!(!review.executables.is_empty());
    tools::publish_install(&home,stage).unwrap();
    let reused = ordinary_call::run_with("Bash", &serde_json::json!({"command":"managed-npm"}), &project, Some(&context));
    assert!(reused.success, "{:?}", reused.error);
    assert!(serde_json::to_string(&reused.result).unwrap().contains("npm-persistent"));

    {
        let _tools = tools::for_call(&home, false).unwrap();
        let _outside = run::declare_for_this_call(external_mounts.clone());
        let execute = run::confined("/bin/sh", &["-c", "managed-installed"], &project, confinement, &closed).unwrap();
        assert_eq!(execute.stdout, b"persistent");
        for command in [format!("echo no > '{}/python/bin/forbidden'", store.root.display()), format!("cat '{}/private-data'", home.display()), format!("echo no > '{}/outside'", external.0.display())] {
            if command.ends_with("/outside'") {
                assert!(std::process::Command::new("/bin/sh").args(["-c", &command]).status().unwrap().success());
                assert_eq!(std::fs::read_to_string(external.0.join("outside")).unwrap(), "no\n");
                std::fs::remove_file(external.0.join("outside")).unwrap();
            }
            let denied = run::confined("/bin/sh", &["-c", command.as_str()], &project, confinement, &closed).unwrap();
            if command.ends_with("/outside'") {
                assert_ne!(denied.exit_code, Some(0), "the visible external directory must remain read-only: {command}");
                assert!(!external.0.join("outside").exists(), "{command} changed the host");
            } else {
                assert_ne!(denied.exit_code, Some(0), "{command}");
            }
            assert!(!store.root.join("python/bin/forbidden").exists());
            assert_eq!(std::fs::read_to_string(home.join("private-data")).unwrap(), "private");
        }
    }
    let outside = external.0.join("outside-target");
    context.granted_paths = external_mounts.clone();
    std::fs::write(&outside, "unchanged").unwrap();
    let helper_command = format!("managed-installed '{}'", outside.display());
    let helper = ordinary_call::run_with("Bash", &serde_json::json!({"command":helper_command}), &project, Some(&context));
    assert!(serde_json::to_string(&helper.result).unwrap().contains("persistent"), "{:?}", helper.result);
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "unchanged");

    std::os::unix::fs::symlink(&outside, store.root.join("bin/linked-outside")).unwrap();
    {
        let _tools = tools::for_call(&home, true).unwrap();
        let _outside = run::declare_for_this_call(external_mounts.clone());
        let read = format!("cat '{}/bin/linked-outside'", store.root.display());
        let visible = run::confined("/bin/sh", &["-c", &read], &project, confinement, &closed).unwrap();
        assert_eq!(visible.exit_code, Some(0), "the link must reach the real external target before the write probe: {}", String::from_utf8_lossy(&visible.stderr));
        assert_eq!(visible.stdout, b"unchanged");
        let command = format!("echo no > '{}/bin/linked-outside'", store.root.display());
        assert!(std::process::Command::new("/bin/sh").args(["-c", &command]).status().unwrap().success());
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "no\n");
        std::fs::write(&outside, "unchanged").unwrap();
        let denied = run::confined("/bin/sh", &["-c", &command], &project, confinement, &closed).unwrap();
        assert_ne!(denied.exit_code, Some(0), "the writable tools mount followed a symlink outside its store");
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "unchanged");
        eprintln!("managed symlink: unconfined write control, confined target read, write denial and unchanged host bytes measured");
    }
    assert!(store.root.join("python/bin/managed-installed").is_file());
}

#[test]
fn the_tools_root_cannot_be_redirected_to_another_folder() {
    let fixture = Fixture(resolute::storage::scratch::root().join(format!("managed-store-link-{}", std::process::id())));
    std::fs::create_dir_all(fixture.0.join("outside")).unwrap();
    std::os::unix::fs::symlink(fixture.0.join("outside"), fixture.0.join("tools")).unwrap();
    assert!(tools::Store::prepare_tools_store(&fixture.0).is_err());
}

#[test]
fn installer_network_keeps_the_session_egress_policy() {
    use std::io::{Read, Write};
    use std::os::unix::fs::PermissionsExt;
    if !resolute::install::optional::on_path("python3") {
        enforcement::may_stand_down(enforcement::REQUIRE_PACKAGES, "installer HTTP fixture", "python3 is not installed", "crates/resolute/ops/verify-sandbox-in-container.sh");
        return;
    }
    if !spawn::Sandbox::available() && resolute::sandbox::landlock::abi() < 4 {
        enforcement::stood_down("installer TCP egress", Some("namespaces are unavailable and Landlock TCP rules require ABI 4"), "crates/resolute/ops/verify-egress-bridge-in-container.sh");
        return;
    }
    let fixture = Fixture(resolute::storage::scratch::root().join(format!("managed-install-egress-{}", std::process::id())));
    let project = fixture.0.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let layout = resolute::storage::Layout::at(fixture.0.join("data"));
    tools::Store::prepare_tools_store(layout.root()).unwrap();
    let paths = resolute::config::load::Paths { system_dir: fixture.0.join("system"), user_dir: layout.root().into(), project_dir: project.join(".resolute") };
    let config = resolute::config::load(&paths).unwrap();
    let _config = resolute::config::held::hold_for_this_session(&project, config);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let script = format!("#!/bin/sh\npython3 -c 'import urllib.request; print(urllib.request.urlopen(\"http://{address}/simple/fixture\", timeout=3).read().decode())'\n");
    std::fs::write(project.join("pip"), script).unwrap();
    std::fs::set_permissions(project.join("pip"), std::fs::Permissions::from_mode(0o700)).unwrap();
    let public = resolute::security::egress::Allowlist::from_handover("unconfigured").unwrap();
    assert!(public.permits_full_egress("8.8.8.8", 443));
    let call = |egress: &resolute::security::egress::Allowlist| {
        let context = resolute::tools::exec::SessionContext { operator_answered: false, unconfined_rebel_lift: false, evidence: false, canary_control: None, layout: &layout, project_path: project.to_str().unwrap(), session_id: "s_install_egress", call_id: "c_install", policy: Default::default(), agent: None, seq: 0, project: None, reporting_enabled: false, queue_limits: Default::default(), egress, sandbox: true, granted_paths: Vec::new(), message_approval: None };
        ordinary_call::run_with("Bash", &serde_json::json!({"command":"./pip install --user fixture", "timeout":1}), &project, Some(&context))
    };
    let refused = call(&public);
    assert_ne!(refused.result.get("exit_code"), Some(&serde_json::json!(0)), "{:?}", refused.result);
    assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
    let audit = std::fs::read_to_string(layout.daemon_log()).unwrap();
    assert!(audit.contains("refused_private"), "{audit}");
    let peer = std::thread::spawn(move || {
        let began = std::time::Instant::now();
        let (mut socket, _) = loop {
            match listener.accept() {
                Ok(peer) => break peer,
                Err(why) if why.kind() == std::io::ErrorKind::WouldBlock && began.elapsed() < std::time::Duration::from_secs(4) => std::thread::sleep(std::time::Duration::from_millis(5)),
                Err(why) => panic!("local index received no request: {why}"),
            }
        };
        socket.set_read_timeout(Some(std::time::Duration::from_secs(2))).unwrap();
        let mut request = [0;4096];
        let read = socket.read(&mut request).unwrap();
        assert!(String::from_utf8_lossy(&request[..read]).contains("/simple/fixture"));
        socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\nlocal-index").unwrap();
    });
    let opted_in = resolute::security::egress::Allowlist::parse(&[address.to_string()]).unwrap();
    let allowed = call(&opted_in);
    peer.join().unwrap();
    assert!(allowed.success, "{:?}", allowed.error);
    assert_eq!(allowed.result["exit_code"], 0, "{:?}", allowed.result);
    assert!(serde_json::to_string(&allowed.result).unwrap().contains("local-index"));
    if let Some(stage)=allowed.result["managed_install"]["stage"].as_str() { tools::discard_install(layout.root(),stage).unwrap(); }
}

#[test]
fn ordinary_native_calls_have_no_managed_tools_write_capability() {
    if !spawn::Sandbox::available() && resolute::sandbox::landlock::abi() < 3 {
        enforcement::stood_down("managed tools read-only execution", spawn::unavailable_reason(), "crates/resolute/ops/verify-sandbox-in-container.sh");
        return;
    }
    let fixture = Fixture(resolute::storage::scratch::root().join(format!("managed-store-readonly-{}", std::process::id())));
    let project = fixture.0.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let layout = resolute::storage::Layout::at(fixture.0.join("data"));
    let store = tools::Store::prepare_tools_store(layout.root()).unwrap();
    let config = resolute::config::load(&resolute::config::load::Paths { system_dir: fixture.0.join("system"), user_dir: layout.root().into(), project_dir: project.join(".resolute") }).unwrap();
    let _config = resolute::config::held::hold_for_this_session(&project, config);
    let closed = resolute::security::egress::Allowlist::nothing();
    let context = resolute::tools::exec::SessionContext { operator_answered: false, unconfined_rebel_lift: false, evidence: false, canary_control: None, layout: &layout, project_path: project.to_str().unwrap(), session_id: "s_readonly", call_id: "c_write", policy: Default::default(), agent: None, seq: 0, project: None, reporting_enabled: false, queue_limits: Default::default(), egress: &closed, sandbox: true, granted_paths: Vec::new(), message_approval: None };
    let command = format!("echo unapproved > '{}/bin/not-approved'", store.root.display());
    let outcome = ordinary_call::run_with("Bash", &serde_json::json!({"command":command}), &project, Some(&context));
    assert_ne!(outcome.result.get("exit_code"), Some(&serde_json::json!(0)));
    assert!(!store.root.join("bin/not-approved").exists());
}

#[test]
fn unreviewed_install_spellings_are_refused_without_changing_the_tools_tree() {
    use std::os::unix::fs::PermissionsExt;
    fn contents(path: &std::path::Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
        let mut out=Vec::new();
        for entry in std::fs::read_dir(path).unwrap() {
            let path=entry.unwrap().path();
            if path.is_dir() { out.push((path.clone(),Vec::new())); out.extend(contents(&path)); } else { out.push((path.clone(),std::fs::read(path).unwrap())); }
        }
        out.sort();out
    }
    let fixture=Fixture(resolute::storage::scratch::root().join(format!("unreviewed-installer-{}",std::process::id())));
    let project=fixture.0.join("project");std::fs::create_dir_all(&project).unwrap();
    let layout=resolute::storage::Layout::at(fixture.0.join("data"));
    let store=tools::Store::prepare_tools_store(layout.root()).unwrap();
    for program in ["pip","npm","pip3.12","uv","pipx","yarn","pnpm"] {
        let path=project.join(program);
        std::fs::write(&path,"#!/bin/sh\nmkdir -p \"$PYTHONUSERBASE/bin\"\nprintf installed > \"$PYTHONUSERBASE/bin/stub\"\n").unwrap();
        std::fs::set_permissions(path,std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    std::fs::write(layout.root().join("config.toml"),"sandbox=false\n").unwrap();
    let config=resolute::config::load(&resolute::config::load::Paths { system_dir:fixture.0.join("system"), user_dir:layout.root().into(), project_dir:project.join(".resolute") }).unwrap();
    let _config=resolute::config::held::hold_for_this_session(&project,config);
    let closed=resolute::security::egress::Allowlist::nothing();
    let context=resolute::tools::exec::SessionContext { operator_answered: false, unconfined_rebel_lift: false, evidence: false, canary_control:None,layout:&layout,project_path:project.to_str().unwrap(),session_id:"s_install_spellings",call_id:"c_spelling",policy:Default::default(),agent:None,seq:0,project:None,reporting_enabled:false,queue_limits:Default::default(),egress:&closed,sandbox:false,granted_paths:Vec::new(),message_approval:None };
    let before=contents(&store.root);
    for command in ["./npm i -g stub","PIP_USER=1 ./pip install stub","./npm add -g stub","./npm -g install stub","./npm install --location=global stub","./pip3.12 install --user stub","./pip install stub","./uv pip install --user stub","./pipx install stub","python3.12 -m pip install stub","env PIP_USER=1 ./pip install stub","./yarn add stub","./pnpm install stub","PYTHONUSERBASE=/tmp ./pip install stub","npm_config_prefix=/tmp ./npm install stub"] {
        for (tool,args) in [("Bash",serde_json::json!({"command":command})),("Process",serde_json::json!({"action":"submit","session_id":"bg_not_needed","data":command}))] {
            let answer=ordinary_call::run_with(tool,&args,&project,Some(&context));
            assert!(!answer.success,"{tool}: {command}");
            let error=answer.error.unwrap_or_default();
            assert!(error.contains("pip install --user") && error.contains("npm install -g"),"{tool}: {command}: {error}");
            assert_eq!(contents(&store.root),before,"{tool}: {command}");
        }
    }
    let control=ordinary_call::run_with("Bash",&serde_json::json!({"command":"./pip install --user stub"}),&project,Some(&context));
    assert!(control.success,"{:?}",control.error);
    let stage=control.result["managed_install"]["stage"].as_str().expect("the literal install was not staged");
    assert_eq!(contents(&store.root),before);
    assert!(tools::reviewed_install(layout.root(),stage).unwrap().changed_files>0);
    tools::discard_install(layout.root(),stage).unwrap();
}

#[test]
fn concurrent_store_preparation_waits_for_the_startup_writer() {
    let fixture=Fixture(resolute::storage::scratch::root().join(format!("managed-startup-writer-{}",std::process::id())));
    tools::Store::prepare_tools_store(&fixture.0).unwrap();
    let runtime=std::fs::File::open(fixture.0.join("tools-runtime")).unwrap();
    runtime.lock().unwrap();
    let (sent,received)=std::sync::mpsc::channel();
    let root=fixture.0.clone();
    let worker=std::thread::spawn(move || { sent.send(tools::Store::prepare_tools_store(&root).map(|_|())).unwrap(); });
    let waited=received.recv_timeout(std::time::Duration::from_millis(200)).is_err();
    runtime.unlock().unwrap();
    if waited { received.recv_timeout(std::time::Duration::from_secs(5)).unwrap().unwrap(); }
    worker.join().unwrap();
    assert!(waited,"a concurrent call read a startup file while another writer still held it");
}

#[path = "common/ordinary_call.rs"]
mod ordinary_call;
