#[path = "common/enforcement.rs"]
mod enforcement;

fn fixture_has_scratch_room() -> bool {
    if let Some(reason) = enforcement::scratch_short_of(65_536) {
        enforcement::stood_down("container policy runtime fixtures", Some(&reason), "cargo test --test a_container_upgrade_keeps_operator_images_and_names_limits_gate -- --nocapture after the operator frees scratch space");
        return false;
    }
    true
}

use serde_json::json;
struct Tree(std::path::PathBuf);
impl Drop for Tree { fn drop(&mut self) { std::fs::remove_dir_all(&self.0).unwrap(); } }
struct Environment(Option<std::ffi::OsString>);
impl Drop for Environment { fn drop(&mut self) { match &self.0 { Some(path) => unsafe { std::env::set_var("PATH",path) }, None => unsafe { std::env::remove_var("PATH") } } } }
#[test]
fn builds_use_the_runtime_proxy_and_keep_the_legacy_builder() {
    use std::os::unix::{fs::PermissionsExt, net::UnixListener};
    use std::process::{Command, Stdio};
    const CHILD: &str = "RESOLUTE_RUNTIME_PROXY_PROBE";
    if let Some(root) = std::env::var_os(CHILD) {
        let root = std::path::PathBuf::from(root);
        let control = resolute::tools::orchestrate::run(
            json!({"action":"inspect", "container_id":"container-id"}).as_object().unwrap(),
            &root, Some("session-test"),
        ).expect("the ordinary proxied runtime call must work");
        assert_eq!(control.result["state"]["Status"], "running", "{:?}", control.result);
        assert_eq!(control.result["status"], "running");
        assert!(control.result["exit_code"].is_null());
        assert_eq!(control.result["logs"], "held log\n");
        let built = resolute::tools::orchestrate::run(
            json!({"action":"build", "image":"local-image"}).as_object().unwrap(),
            &root, Some("session-test"),
        ).unwrap();
        assert_eq!(built.result["success"], true);
        assert!(built.result["policy"].as_str().unwrap().contains("image storage is not covered"));
        assert_eq!(built.result["image_id"], "built-id", "a build answered with an image id the runtime did not give: {:?}", built.result);
        return;
    }
    if !fixture_has_scratch_room() { return; }
    let tree = Tree(resolute::storage::scratch::root().join(format!("runtime-proxy-{}", std::process::id())));
    std::fs::create_dir_all(tree.0.join("bin")).unwrap();
    std::fs::create_dir_all(tree.0.join("work")).unwrap();
    std::fs::create_dir_all(tree.0.join("home")).unwrap();
    let listener = UnixListener::bind(tree.0.join("work/runtime.sock")).unwrap();
    listener.set_nonblocking(true).unwrap();
    let stub = tree.0.join("bin/docker");
    std::fs::write(&stub, r#"#!/usr/bin/python3
import json,os,socket,sys
args=sys.argv[1:]
assert 'RESOLUTE_MCP_TOKEN' not in os.environ
if args[:2]==['image','inspect']:
 print('No such image',file=sys.stderr)
 sys.exit(1)
with socket.socket(socket.AF_UNIX) as client:
 client.connect('runtime.sock')
 client.sendall(args[0].encode())
if args[0]=='build':
 assert os.environ.get('DOCKER_BUILDKIT')=='0'
 assert '--network=none' in args
 assert '--memory=512m' in args
 assert '--cpu-quota=100000' in args
 print('built-id')
elif args[0]=='logs':
 assert args==['logs','--tail','200','--','container-id']
 assert os.environ.get('DOCKER_BUILDKIT')!='0'
 print('held log')
else:
 assert args[0]=='inspect'
 assert os.environ.get('DOCKER_BUILDKIT')!='0'
 print(json.dumps([{'State':{'Status':'running','Pid':os.getppid()},'Config':{'Labels':{'resolute.session':'session-test'}}}]))
"#).unwrap();
    std::fs::set_permissions(stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    let done = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "builds_use_the_runtime_proxy_and_keep_the_legacy_builder", "--nocapture"])
        .env(CHILD, tree.0.join("work")).env("PATH", tree.0.join("bin"))
        .env("RESOLUTE_MCP_TOKEN", "fixture-token").env("DOCKER_BUILDKIT", "1")
        .env("HOME", tree.0.join("home")).env("XDG_CONFIG_HOME", tree.0.join("home/.config"))
        .stdin(Stdio::null()).output().unwrap();
    assert!(done.status.success(), "runtime proxy probe failed: {}\n{}", String::from_utf8_lossy(&done.stdout), String::from_utf8_lossy(&done.stderr));
    let mut calls = Vec::new();
    while let Ok((mut stream, _)) = listener.accept() {
        use std::io::Read;
        let mut call = String::new();
        stream.read_to_string(&mut call).unwrap();
        calls.push(call);
    }
    assert_eq!(calls, ["inspect", "inspect", "logs", "build"], "the owner check, state, bounded logs and build must reach the held runtime socket");
}

#[test]
fn container_policy_preserves_existing_tags_and_reports_configured_limits() {
    if !fixture_has_scratch_room() { return; }
    use std::os::unix::fs::PermissionsExt;
    let tree=Tree(resolute::storage::scratch::root().join(format!("container-upgrade-{}",std::process::id())));
    std::fs::create_dir_all(tree.0.join("bin")).unwrap();
    let stub=tree.0.join("bin/docker");
    std::fs::write(&stub,r#"#!/usr/bin/python3
import json,pathlib,sys,os
args=sys.argv[1:]
with open('argv.jsonl','a') as output: output.write(json.dumps(args)+'\n')
if args[:2]==['image','inspect']:
 name=args[-1]
 if name=='operator-image': print(json.dumps([{'Config':{'Labels':{}},'RepoTags':['operator-image:latest']}]))
 elif name=='local-image': print(json.dumps([{'Config':{'Volumes':None}}]))
 elif name=='anonymous-image': print(json.dumps([{'Config':{'Volumes':{'/data':{}}}}]))
 elif name=='owned-id': print(json.dumps([{'Config':{'Labels':{'resolute.session':'session-test','resolute.created-tag':'local-image:latest'}},'RepoTags':['local-image:latest','other:latest']}]))
 else:
  print('No such image',file=sys.stderr)
  sys.exit(1)
elif args[0]=='build':
 if args[args.index('-t')+1]=='operator-image': pathlib.Path('operator-retagged').write_text('changed')
 print('owned-id')
elif args[0]=='images': print('owned-id')
elif args[:2]==['image','rm']: pathlib.Path('shared-image-removed').write_text('removed')
elif args[0]=='create':
 mounts=[]
 for index,arg in enumerate(args[:-1]):
  if arg=='-v':
   source,destination=args[index+1].rsplit(':',1)
   mounts.append({'Type':'bind','Source':source,'Destination':destination})
 pathlib.Path('created-mounts.json').write_text(json.dumps(mounts))
 print('container-id')
elif args[0]=='inspect':
 state={'State':{'Status':'running','Pid':os.getppid()},'Config':{'Labels':{'resolute.session':'session-test'}}}
 if pathlib.Path('report-created-mounts').exists(): state['Mounts']=json.loads(pathlib.Path('created-mounts.json').read_text())
 print(json.dumps([state]))
elif args[0]=='ps': print('container-id')
elif args[0]=='run' and args[-1]=='missing-image':
 print('No such image',file=sys.stderr)
 sys.exit(1)
else: print('container-id')
"#).unwrap();
    std::fs::set_permissions(stub,std::fs::Permissions::from_mode(0o755)).unwrap();
    let env=Environment(std::env::var_os("PATH"));
    unsafe { std::env::set_var("PATH",tree.0.join("bin")) };
    std::fs::write(tree.0.join("config.toml"), "[limits]\ncontainer_memory_mb=768\ncontainer_cap_add=[\"CHOWN\",\"SETUID\",\"SETGID\"]\ncontainer_disk_mb=60\ncontainer_cpus=2\ncontainer_pids_limit=192\n").unwrap();
    std::fs::create_dir_all(tree.0.join(".resolute")).unwrap();
    std::fs::write(tree.0.join(".resolute/config.toml"), "[limits]\ncontainer_run_as_root=true\ncontainer_memory_mb=4096\ncontainer_cap_add=[\"DAC_OVERRIDE\"]\ncontainer_disk_mb=4096\ncontainer_cpus=64\ncontainer_pids_limit=4096\n").unwrap();
    let config=resolute::config::load(&resolute::config::load::Paths { system_dir:tree.0.join("system"), user_dir:tree.0.clone(), project_dir:tree.0.join(".resolute") }).unwrap();
    let _held=resolute::config::held::hold_for_this_session(&tree.0,config);
    let mut failures=Vec::new();
    let existing=resolute::tools::orchestrate::run(json!({"action":"build","image":"operator-image"}).as_object().unwrap(),&tree.0,Some("session-test"));
    if existing.is_ok() || tree.0.join("operator-retagged").exists() { failures.push("an operator tag was overwritten".to_string()); }
    let ports=resolute::tools::orchestrate::run(json!({"action":"run","image":"local-image","ports":{"8080":"80"}}).as_object().unwrap(),&tree.0,Some("session-test"));
    if !ports.is_err_and(|error| error.contains("network") && error.contains("Bash")) { failures.push("published-port policy has no actionable refusal".into()); }
    let recorded_calls = || -> Vec<Vec<String>> { std::fs::read_to_string(tree.0.join("argv.jsonl")).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect() };
    let refused=resolute::tools::orchestrate::run(json!({"action":"run","image":"local-image","volumes":{".":"/work"}}).as_object().unwrap(),&tree.0,Some("session-test")).unwrap_err();
    assert!(refused.contains("project volume identity changed before start") && refused.contains("Removal confirmed: true"), "a malformed runtime mount record was not refused with confirmed cleanup: {refused}");
    let before_start = recorded_calls();
    assert!(!before_start.iter().any(|call| call[0] == "start"), "unverified project mounts reached start: {before_start:?}");
    let created_at = before_start.iter().position(|call| call[0] == "create").unwrap();
    let refused_lifecycle: Vec<&str> = before_start[created_at..].iter().map(|call| call[0].as_str()).collect();
    assert_eq!(refused_lifecycle, ["create", "inspect", "rm"], "malformed mount identity was not checked and removed before start: {before_start:?}");
    assert!(before_start.iter().any(|call| call == &["rm", "-f", "--", "container-id"]), "the refused created container was not removed: {before_start:?}");
    std::fs::write(tree.0.join("report-created-mounts"), "enabled").unwrap();
    let unattributed=resolute::tools::orchestrate::run(json!({"action":"run","image":"local-image","volumes":{".":"/work"}}).as_object().unwrap(),&tree.0,Some("session-test")).unwrap_err();
    assert!(unattributed.contains("container start, project volume identity, or process attribution failed") && unattributed.contains("Removal confirmed: true"), "a host parent was accepted as a verified container process: {unattributed}");
    let after_start = recorded_calls();
    assert_eq!(after_start.iter().filter(|call| call[0] == "start").count(), 1, "the accurate created mount control did not reach exactly one start: {after_start:?}");
    assert!(after_start.iter().any(|call| call == &["kill", "--", "container-id"]), "the unattributed started container was not killed: {after_start:?}");
    assert_eq!(after_start.iter().filter(|call| call.as_slice() == ["rm", "-f", "--", "container-id"]).count(), 2, "both refused containers were not removed: {after_start:?}");
    let run=resolute::tools::orchestrate::run(json!({"action":"run","image":"local-image"}).as_object().unwrap(),&tree.0,Some("session-test")).unwrap();
    if !run.result.get("policy").and_then(serde_json::Value::as_str).is_some_and(|policy| policy.contains("768") && policy.contains("192")) { failures.push("resource policy is not named".into()); }
    resolute::tools::orchestrate::remove_the_sessions_containers("session-test",&tree.0).unwrap();
    if tree.0.join("shared-image-removed").exists() { failures.push("an image with another tag was removed".into()); }
    let missing=resolute::tools::orchestrate::run(json!({"action":"run","image":"missing-image"}).as_object().unwrap(),&tree.0,Some("session-test")).unwrap_err();
    for phrase in ["docker pull missing-image", "own shell", "tool never pulls implicitly", "Images must write only to the bounded scratch paths"] {
        if !missing.contains(phrase) { failures.push(format!("missing-image refusal does not describe {phrase}")); }
    }
    if missing.contains("through an approved command") { failures.push("missing-image refusal invents an approval route".into()); }
    let anonymous=resolute::tools::orchestrate::run(json!({"action":"run","image":"anonymous-image"}).as_object().unwrap(),&tree.0,Some("session-test")).unwrap();
    assert_eq!(anonymous.result["status"], "running");
    drop(env);
    let calls=recorded_calls();
    let anonymous = calls.iter().find(|call| call[0] == "create" && call.iter().any(|word| word == "anonymous-image")).unwrap();
    assert!(anonymous.windows(2).any(|pair| pair[0] == "--tmpfs" && pair[1] == "/data:rw,nosuid,nodev,size=8987794"));
    assert!(anonymous.iter().any(|word| word == "--shm-size=8987794"));
    let call=calls.iter().find(|call|call[0]=="create" && !call.iter().any(|arg|arg=="-p" || arg=="-v") && call.iter().any(|arg|arg=="local-image")).unwrap();
    let volume_call = calls.iter().find(|call| call[0] == "create" && call.iter().any(|arg| arg == "-v")).unwrap();
    // SAFETY: geteuid and getegid read the calling account without borrowed memory.
    let identity = unsafe { format!("--user={}:{}", libc::geteuid(), libc::getegid()) };
    for call in [call, volume_call] {
        for flag in ["--cap-add=CHOWN","--cap-add=SETUID","--cap-add=SETGID","--memory=768m","--cpus=2","--pids-limit=192","--read-only","--cap-drop=ALL","--security-opt=no-new-privileges","--shm-size=10485760","--log-driver=none"] { if !call.iter().any(|arg|arg==flag) { failures.push(format!("configured flag missing: {flag}")); } }
        assert!(!call.iter().any(|arg| arg == "--cap-add=DAC_OVERRIDE"));
        if !call.contains(&identity) { failures.push("the project changed container identity".into()); }
    }
    let created = calls.iter().position(|call| call[0] == "create").unwrap();
    let started = calls.iter().position(|call| call[0] == "start").unwrap();
    assert!(created < started && !calls.iter().any(|call| call[0] == "run"));
    let volumes = volume_call.windows(2).filter(|pair| pair[0] == "-v").collect::<Vec<_>>();
    if volumes.len() != 1 || !volumes[0][1].ends_with(":/work") { failures.push("the original writable project volume request was not passed to create".into()); }
    assert!(calls.iter().any(|call| call[0] == "create" && !call.iter().any(|arg| arg == "-v") && call.iter().any(|arg| arg == "local-image")), "the independent policy control never created its volume-free container");
    for call in [call, volume_call] {
        for path in ["/tmp", "/var/tmp", "/run", "/var/cache", "/var/log"] {
            if !call.windows(2).any(|pair| pair[0] == "--tmpfs" && pair[1].starts_with(&format!("{path}:")) && pair[1].contains("size=10485760")) { failures.push(format!("bounded scratch missing: {path}")); }
        }
    }
    let policy = run.result["policy"].as_str().unwrap();
    for phrase in ["60 MiB", "read-only", "capabilities", "no-new-privileges", "container_disk_mb", "container_cap_add", "project volumes are writable", "switches user"] {
        if !policy.contains(phrase) { failures.push(format!("policy does not describe {phrase}")); }
    }
    assert!(failures.is_empty(),"{failures:?}");
}
