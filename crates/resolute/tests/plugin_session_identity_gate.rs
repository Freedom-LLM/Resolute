mod common;

use std::path::PathBuf;
use resolute::mcp::stdio::{Registry, Serving};
use resolute::storage::Layout;

const SERVER: &str = r#"import sys,json
with open(sys.argv[1],"a") as f: f.write("started\n")
for line in sys.stdin:
    m=json.loads(line)
    if "id" not in m: continue
    method=m.get("method")
    if method=="initialize": r={"protocolVersion":"PROTOCOL","capabilities":{"tools":{}}}
    elif method=="tools/list": r={"tools":[{"name":"echo","description":"Echo","inputSchema":{"type":"object"}}]}
    elif method=="tools/call":
        if m.get("params",{}).get("arguments",{}).get("crash"): sys.exit(1)
        r={"content":[{"type":"text","text":"ok"}]}
    else: r={}
    print(json.dumps({"jsonrpc":"2.0","id":m["id"],"result":r}),flush=True)
"#;

struct Rig { fixture: common::Fixture, config: PathBuf, dir: PathBuf, marker: PathBuf }
impl Rig {
    fn new(tag: &str, alternate: bool) -> Self {
        let fixture=common::Fixture::new(tag);
        let dir=fixture.home().join("plugins/p");
        std::fs::create_dir_all(&dir).unwrap();
        let marker=fixture.home().join("starts");
        std::fs::write(dir.join("server.py"),SERVER.replace("PROTOCOL", resolute::mcp::stdio::PROTOCOL_VERSION)).unwrap();
        std::fs::write(dir.join("resolute.toml"),format!("[plugin]\nname=\"p\"\nversion=\"1.0.0\"\n[command]\nexec=\"python3 {} {}\"\n",dir.join("server.py").display(),marker.display())).unwrap();
        let config=if alternate { fixture.project().join("operator/config.toml") } else { fixture.home().join("config.toml") };
        std::fs::create_dir_all(config.parent().unwrap()).unwrap();
        std::fs::write(&config,"[plugins.confinement]\np=\"unconfined\"\n[plugin_restart]\nbackoff_seconds=[0]\n").unwrap();
        let rig=Self {fixture,config,dir,marker};
        rig.pin();
        rig
    }
    fn loaded(&self) -> resolute::config::Config {
        resolute::config::load(&resolute::config::load::Paths { system_dir:self.fixture.home().join("system"),user_dir:self.config.parent().unwrap().to_path_buf(),project_dir:self.config.parent().unwrap().to_path_buf() }).unwrap()
    }
    fn registry(&self) -> Registry {
        let config=self.loaded();
        let mut registry=Registry::connect_all_with_plugins(&config,&Layout::at(self.fixture.home()),env!("CARGO_PKG_VERSION"),&self.fixture.project(),"s_identity");
        registry.plugin_policy=resolute::plugin::supervisor::Policy::from_config(&config);
        registry
    }
    fn pin(&self) {
        let pin=resolute::plugin::lock::Pin { found_at_upgrade:Some(Vec::new()),name:"p".into(),version:"1.0.0".into(),source:"local".into(),sha256:resolute::plugin::lock::tree_digest(&self.dir).unwrap(),key:String::new(),files:resolute::plugin::lock::file_digests(&self.dir).unwrap() };
        resolute::plugin::lock::write_every_pin(&resolute::plugin::lock::path_under(&self.fixture.home()),&[pin],Default::default()).unwrap();
    }
    fn starts(&self) -> usize { common::reads::absent_or_read(&self.marker).lines().count() }
    fn deferred(&self) -> Registry {
        let cold=self.registry();
        assert_eq!(cold.servers.len(),1,"{:?}",cold.failed);
        drop(cold);
        let deferred=self.registry();
        assert_eq!(deferred.deferred.len(),1,"{:?}",deferred.failed);
        deferred
    }
    fn disable(&self) { std::fs::write(&self.config,"[plugins.confinement]\np=\"unconfined\"\n[plugins.enabled]\np=false\n").unwrap(); }
}

fn enabled_session_relaunch(route: &str) {
    let rig=Rig::new(&format!("identity-{route}"),false);
    let mut registry=rig.registry();
    assert_eq!(registry.servers.len(),1,"{:?}",registry.failed);
    rig.disable();
    let refused=match route {
        "server"=>registry.servers[0].reconnect().is_err(),
        "registry"=>registry.reconnect("p").is_err(),
        _=>registry.servers[0].reconnect_with_backoff().is_none(),
    };
    assert!(!refused,"{route} refused the session's enabled plugin after an operator disable");
    assert_eq!(rig.starts(),2,"{route} did not respawn its retained plugin");
}
#[test]
fn server_relaunch_retains_session_enablement() { enabled_session_relaunch("server"); }
#[test]
fn registry_relaunch_retains_session_enablement() { enabled_session_relaunch("registry"); }
#[test]
fn backoff_relaunch_retains_session_enablement() { enabled_session_relaunch("backoff"); }

#[test]
fn a_supervised_restart_retains_session_enablement_after_disable() {
    let rig=Rig::new("identity-supervised",false);
    let mut registry=rig.registry();
    let args=serde_json::json!({"crash":true}).as_object().unwrap().clone();
    let _=registry.call_serving("mcp__p__echo",&args,Serving {model:None,human:None});
    rig.disable();
    for _ in 0..3 {
        let _=registry.call_serving("mcp__p__echo",&Default::default(),Serving {model:None,human:None});
    }
    assert_eq!(rig.starts(),2,"supervision refused the session's retained enablement");
}

#[test]
fn a_changed_install_pin_refuses_the_sessions_deferred_start() {
    let rig=Rig::new("identity-reinstall",false);
    let mut registry=rig.deferred();
    std::fs::write(rig.dir.join("server.py"),format!("{SERVER}\n")).unwrap();
    rig.pin();
    assert!(registry.deferred.remove(0).recipe.spawn().is_err(),"the new install pin replaced the session's identity");
    assert_eq!(rig.starts(),1);
}

#[test]
fn discovery_refuses_an_added_file_outside_the_install_pins() {
    let rig=Rig::new("identity-added",false);
    let _session=rig.deferred();
    std::fs::write(rig.dir.join("unused.py"),"untrusted").unwrap();
    let registry = rig.registry();
    assert!(registry.servers.is_empty() && registry.deferred.is_empty(), "discovery did not enforce the installed pins");
    assert_eq!(rig.starts(),1);
}

#[test]
fn identical_bytes_in_a_replaced_package_are_a_different_generation() {
    let rig=Rig::new("identity-generation",false);
    let mut registry=rig.deferred();
    let held=rig.fixture.home().join("held-package");
    std::fs::rename(&rig.dir,&held).unwrap();
    std::fs::create_dir_all(&rig.dir).unwrap();
    for name in ["server.py","resolute.toml"] { std::fs::copy(held.join(name),rig.dir.join(name)).unwrap(); }
    rig.pin();
    assert!(registry.deferred.remove(0).recipe.spawn().is_err(),"a replacement directory reused the old session plan");
}

#[test]
fn private_runtime_state_can_change_without_invalidating_the_code_identity() {
    let rig=Rig::new("identity-private",false);
    let mut registry=rig.deferred();
    std::fs::create_dir_all(rig.dir.join(".private-root")).unwrap();
    std::fs::write(rig.dir.join(".private-root/state"),"changed").unwrap();
    let spawned=registry.deferred.remove(0).recipe.spawn();
    assert!(spawned.is_ok(),"private runtime state invalidated the code identity");
    assert_eq!(rig.starts(),2);
}

#[test]
fn the_session_starts_with_its_effective_operator_configuration_paths() {
    let rig=Rig::new("identity-alternate",true);
    let registry=rig.registry();
    assert_eq!(registry.servers.len(),1,"the unchanged effective config was replaced by daemon-home config: {:?}",registry.failed);
}

#[test]
fn an_existing_session_does_not_reload_future_configuration() {
    let rig=Rig::new("identity-config-error",false);
    let mut registry=rig.deferred();
    std::fs::write(&rig.config,"[broken").unwrap();
    registry.deferred.remove(0).recipe.spawn().expect("the session retains its already loaded configuration");
    assert_eq!(rig.starts(),2);
    assert!(resolute::config::load(&resolute::config::load::Paths { system_dir:rig.fixture.home().join("system"),user_dir:rig.config.parent().unwrap().to_path_buf(),project_dir:rig.config.parent().unwrap().to_path_buf() }).is_err());
}

#[test]
fn discovery_includes_a_regular_file_named_private_root() {
    let rig = Rig::new("identity-private-file", false);
    let _session = rig.deferred();
    std::fs::write(rig.dir.join(".private-root"), "new code").unwrap();
    let registry = rig.registry();
    assert!(registry.servers.is_empty() && registry.deferred.is_empty(), "discovery did not enforce the installed pins");
    assert_eq!(rig.starts(), 1);
}

#[test]
fn discovery_refuses_a_runtime_fifo_outside_the_private_directory() {
    let rig = Rig::new("identity-code-fifo", false);
    let _session = rig.deferred();
    assert!(std::process::Command::new("mkfifo").arg(rig.dir.join("unused.py")).status().unwrap().success());
    let registry = rig.registry();
    assert!(registry.servers.is_empty() && registry.deferred.is_empty(), "discovery did not enforce the installed pins");
    assert_eq!(rig.starts(), 1);
}

#[test]
fn discovery_refuses_a_code_name_the_pin_format_cannot_represent() {
    use std::os::unix::ffi::OsStringExt;
    let rig = Rig::new("identity-byte-name", false);
    std::fs::write(rig.dir.join(std::ffi::OsString::from_vec(b"unused_\xff.py".to_vec())), "code").unwrap();
    let registry = rig.registry();
    assert!(registry.servers.is_empty(), "the session captured a lossy code file name");
    assert_eq!(rig.starts(), 0);
}

#[test]
fn runtime_nodes_have_their_own_refusal_and_remedy() {
    use std::os::unix::ffi::OsStrExt;
    for node in ["socket", "FIFO"] {
        let rig = Rig::new(&format!("identity-runtime-{node}"), false);
        let path = rig.dir.join(if node == "socket" { "plugin.sock" } else { "plugin.fifo" });
        let listener = if node == "socket" {
            Some(std::os::unix::net::UnixListener::bind(&path).unwrap())
        } else {
            let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
            // SAFETY: name is a live terminated path and mkfifo writes no Rust memory.
            assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
            None
        };
        let config = rig.loaded();
        let found = resolute::plugin::install::discover_or_refuse(&Layout::at(rig.fixture.home()), Some(&config), env!("CARGO_PKG_VERSION")).unwrap();
        let why = found.iter().find(|p| p.dir == rig.dir).unwrap().outcome.as_ref().unwrap_err().to_string();
        std::fs::create_dir(rig.dir.join(".private-root")).unwrap();
        std::fs::rename(&path, rig.dir.join(".private-root").join(path.file_name().unwrap())).unwrap();
        let control = resolute::plugin::install::discover_or_refuse(&Layout::at(rig.fixture.home()), Some(&config), env!("CARGO_PKG_VERSION")).unwrap();
        assert!(control.iter().find(|p| p.dir == rig.dir).unwrap().outcome.is_ok(), "runtime nodes in the private directory were refused");
        drop(listener);
        assert!(why.contains(node), "{why}");
        assert!(why.contains(path.file_name().unwrap().to_str().unwrap()), "{why}");
        assert!(why.contains(".private-root"), "{why}");
        assert!(!why.contains("Make the directory readable"), "{why}");
    }
}

#[test]
fn a_plugin_reload_preserves_runtime_state_beside_its_code() {
    let rig = Rig::new("identity-runtime-code", false);
    let writer = SERVER.replace("for line in sys.stdin:", "import os\nstate=\"persisted-state\"\ncount=int(open(state).read()) if os.path.exists(state) else 0\nwith open(state,\"w\") as f: f.write(str(count+1))\nos.makedirs(\"__pycache__\",exist_ok=True)\nwith open(\"__pycache__/module.pyc\",\"wb\") as f: f.write(b\"importable runtime cache\")\nfor line in sys.stdin:");
    std::fs::write(rig.dir.join("server.py"), writer).unwrap();
    rig.pin();
    let mut registry = rig.registry();
    assert_eq!(registry.servers.len(), 1, "{:?}", registry.failed);
    assert!(rig.dir.join("__pycache__/module.pyc").is_file());
    registry.servers[0].reconnect().expect("runtime writes must not change the install identity");
    assert_eq!(rig.starts(), 2);
    assert!(rig.dir.join("__pycache__/module.pyc").is_file());
    assert_eq!(std::fs::read_to_string(rig.dir.join("persisted-state")).unwrap(), "2", "respawn did not reload disk state");
    let future = rig.registry();
    assert!(future.servers.is_empty() && future.deferred.is_empty(), "fresh discovery must still verify install-time digests");
}

#[test]
fn a_deferred_start_retains_session_enablement_after_disable() {
    let rig = Rig::new("identity-deferred-disable", false);
    let mut registry = rig.deferred();
    rig.disable();
    registry.deferred.remove(0).recipe.spawn().expect("disable is for future sessions");
    assert_eq!(rig.starts(), 2);
    let future = rig.registry();
    assert!(future.servers.is_empty() && future.deferred.is_empty());
}

#[test]
fn a_restart_keeps_the_sessions_confinement_after_reconfiguration() {
    let rig = Rig::new("identity-reconfinement", false);
    let mut registry = rig.registry();
    std::fs::write(&rig.config, "[plugins.confinement]\np=\"confined\"\n").unwrap();
    registry.servers[0].reconnect().expect("the session must retain its own confinement");
    assert!(!registry.servers[0].plugin.as_ref().unwrap().confined);
    assert_eq!(rig.starts(), 2);
}

#[test]
fn python_plugins_do_not_create_bytecode_unless_the_manifest_requests_it() {
    for override_env in [false,true] {
        let rig=Rig::new(if override_env {"python-env-override"} else {"python-env-default"},false);
        let env_record=rig.marker.with_extension("environment");
        std::fs::write(rig.dir.join("helper.py"),"VALUE=1\n").unwrap();
        let script=SERVER.replace("import sys,json",&format!("import sys,json,os,helper\nwith open({:?},\"w\") as f: f.write(os.environ.get(\"PYTHONDONTWRITEBYTECODE\",\"absent\"))",env_record.to_str().unwrap()));
        std::fs::write(rig.dir.join("server.py"),script).unwrap();
        if override_env {
            let path=rig.dir.join("resolute.toml");
            let text=std::fs::read_to_string(&path).unwrap();
            std::fs::write(path,format!("{text}\n[command.env]\nPYTHONDONTWRITEBYTECODE=\"\"\n")).unwrap();
        }
        rig.pin();
        let mut registry=rig.registry();
        assert_eq!(registry.servers.len(),1,"{:?}",registry.failed);
        let expected=if override_env {""} else {"1"};
        assert_eq!(std::fs::read_to_string(&env_record).unwrap(),expected,"launch environment ignored the default or manifest override");
        assert_eq!(rig.dir.join("__pycache__").exists(),override_env);
        registry.servers[0].reconnect().unwrap();
        assert_eq!(rig.starts(),2);
        let next=rig.registry();
        if override_env {
            assert!(next.servers.is_empty() && next.deferred.is_empty(),"an explicit bytecode write was silently excluded from discovery");
            let why=next.failed.iter().map(|entry|format!("{entry:?}")).collect::<Vec<_>>().join("\n");
            assert!(why.contains("__pycache__") && why.contains(".private-root") && why.contains("runtime"),"{why}");
        } else {
            assert_eq!(next.deferred.len(),1,"ordinary Python imports lost the next session: {:?}",next.failed);
            assert!(!rig.dir.join("__pycache__").exists());
        }
    }
}

fn legacy_pin(rig: &Rig) {
    let path=resolute::plugin::lock::path_under(&rig.fixture.home());
    let mut document=std::fs::read_to_string(&path).unwrap().parse::<toml_edit::DocumentMut>().unwrap();
    for pin in document["plugin"].as_array_of_tables_mut().unwrap().iter_mut() {pin.remove("found_at_upgrade");}
    std::fs::write(path,document.to_string()).unwrap();
}

#[test]
fn old_unconfined_runtime_files_are_recorded_once_as_found_at_upgrade() {
    let rig=Rig::new("plugin-upgrade-runtime",false);
    legacy_pin(&rig);
    let ledger=resolute::plugin::lock::path_under(&rig.fixture.home());
    let before=resolute::plugin::lock::read(&ledger).unwrap().remove(0);
    std::fs::create_dir(rig.dir.join("__pycache__")).unwrap();
    std::fs::write(rig.dir.join("__pycache__/old.pyc"),"old runtime bytecode").unwrap();
    std::fs::write(rig.dir.join("state.json"),"old runtime state").unwrap();
    let first=rig.registry();
    assert_eq!(first.servers.len(),1,"upgrade stranded an old writable package: {:?}",first.failed);
    assert_eq!(first.servers[0].plugin.as_ref().unwrap().tier,Some(resolute::skills::Trust::Unverified),"unknown upgrade bytes were represented as publisher-verified");
    let after=resolute::plugin::lock::read(&ledger).unwrap().remove(0);
    assert_eq!(after.files,before.files,"upgrade additions were represented as original installed files");
    assert_eq!((after.sha256,after.key),(before.sha256,before.key));
    let document=std::fs::read_to_string(&ledger).unwrap().parse::<toml_edit::DocumentMut>().unwrap();
    let recorded=document["plugin"].as_array_of_tables().unwrap().get(0).unwrap()["found_at_upgrade"].as_array().unwrap();
    let names=recorded.iter().map(|entry|entry.as_inline_table().unwrap()["path"].as_str().unwrap()).collect::<Vec<_>>();
    assert_eq!(names,vec!["__pycache__/old.pyc","state.json"]);
    let notice=std::fs::read_to_string(Layout::at(rig.fixture.home()).daemon_log()).unwrap();
    assert!(notice.contains("found at upgrade") && notice.contains("__pycache__/old.pyc") && notice.contains("state.json"),"{notice}");
    let second=rig.registry();
    assert_eq!(second.deferred.len(),1,"upgrade baseline did not survive a new discovery: {:?}",second.failed);
    assert_eq!(std::fs::read_to_string(Layout::at(rig.fixture.home()).daemon_log()).unwrap().matches("found at upgrade").count(),1,"upgrade acceptance repeated");
    std::fs::write(rig.dir.join("state.json"),"new runtime state").unwrap();
    let changed=rig.registry();
    assert!(changed.servers.is_empty() && changed.deferred.is_empty(),"an upgrade baseline was allowed to change without a reinstall");
    std::fs::write(rig.dir.join("state.json"),"old runtime state").unwrap();
    std::fs::write(rig.dir.join("new-state.json"),"new file").unwrap();
    let added=rig.registry();
    assert!(added.servers.is_empty() && added.deferred.is_empty(),"the upgrade window remained open for later files");
}

#[test]
fn an_upgrade_does_not_accept_changed_installed_files_or_confined_additions() {
    for confined in [false,true] {
        let rig=Rig::new(if confined {"upgrade-confined"} else {"upgrade-listed-change"},false);
        legacy_pin(&rig);
        if confined {
            std::fs::write(&rig.config,"[plugins.confinement]\np=\"confined\"\n").unwrap();
            std::fs::write(rig.dir.join("state.json"),"old state").unwrap();
        } else {
            std::fs::write(rig.dir.join("server.py"),format!("{SERVER}\n")).unwrap();
        }
        let layout=Layout::at(rig.fixture.home());
        let ledger=resolute::plugin::lock::path_under(layout.root());
        let before=std::fs::read(&ledger).unwrap();
        let found=resolute::plugin::install::discover_or_refuse(&layout,Some(&rig.loaded()),env!("CARGO_PKG_VERSION")).unwrap();
        assert!(found[0].outcome.is_err(),"upgrade accepted changed listed code or confined additions");
        assert_eq!(std::fs::read(ledger).unwrap(),before,"a refused upgrade consumed its baseline");
    }
}
