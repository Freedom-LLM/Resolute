use serde_json::json;
struct Tree(std::path::PathBuf);
impl Drop for Tree { fn drop(&mut self) { std::fs::remove_dir_all(&self.0).unwrap(); } }
struct Environment(Option<std::ffi::OsString>);
impl Drop for Environment { fn drop(&mut self) { match &self.0 { Some(path) => unsafe { std::env::set_var("PATH",path) }, None => unsafe { std::env::remove_var("PATH") } } } }
#[test]
fn builds_and_containers_are_bounded_and_owned() {
    use std::os::unix::fs::PermissionsExt;
    let tree=Tree(resolute::storage::scratch::root().join(format!("container-ownership-{}",std::process::id())));
    std::fs::create_dir_all(tree.0.join("bin")).unwrap();
    let stub=tree.0.join("bin/docker");
    std::fs::write(&stub,"#!/usr/bin/python3\nimport json,sys\na=sys.argv[1:]\nwith open('argv.jsonl','a') as f: f.write(json.dumps(a)+'\\n')\nif a[:2]==['image','inspect']:\n if a[-1]=='unbuilt-image':\n  print('No such image',file=sys.stderr); sys.exit(1)\n print(json.dumps([{'Config':{'Volumes':None,'Labels':{'resolute.session':'session-test','resolute.created-tag':'local-image:latest'}},'RepoTags':['local-image:latest']}]))\nelif a[0]=='inspect': print(json.dumps([{'State':{'Status':'running'},'Config':{'Labels':{'resolute.session':'session-test'}}}]))\nelif a[0]=='ps': print('container-id')\nelif a[0]=='images': print('image-id')\nelse: print('object-id')\n").unwrap();
    std::fs::set_permissions(&stub,std::fs::Permissions::from_mode(0o755)).unwrap();
    let env=Environment(std::env::var_os("PATH"));
    unsafe { std::env::set_var("PATH",tree.0.join("bin")) };
    let built=resolute::tools::orchestrate::run(json!({"action":"build","image":"unbuilt-image"}).as_object().unwrap(),&tree.0,Some("session-test")).unwrap();
    assert_eq!(built.result["success"], true);
    resolute::tools::orchestrate::run(json!({"action":"run","image":"local-image"}).as_object().unwrap(),&tree.0,Some("session-test")).unwrap();
    resolute::tools::orchestrate::remove_the_sessions_containers("session-test",&tree.0).unwrap();
    drop(env);
    let calls:Vec<Vec<String>>=std::fs::read_to_string(tree.0.join("argv.jsonl")).unwrap().lines().map(|line|serde_json::from_str(line).unwrap()).collect();
    let mut failures=Vec::new();
    let build=calls.iter().find(|call|call[0]=="build").expect("the control failed: no build reached the runtime");
    for flag in ["--network=none","--memory=512m","--cpu-period=100000","--cpu-quota=100000","resolute.session=session-test","resolute.created-tag=unbuilt-image:latest"] {
        if !build.iter().any(|word| word == flag) { failures.push(format!("build: {flag}")); }
    }
    let call=calls.iter().find(|call|call[0]=="create").unwrap();
    for flag in ["--network=none","--memory=512m","--cpus=1","--pids-limit=100","resolute.session=session-test"] {
        if !call.iter().any(|word| word == flag) { failures.push(format!("run: {flag}")); }
    }
    if !calls.iter().any(|call|call[0]=="image" && call.iter().any(|word|word=="image-id")) { failures.push("built image not removed".into()); }
    assert!(failures.is_empty(),"{failures:?}");
    measure_runtime_enforcement();
}

#[path = "common/enforcement.rs"]
mod enforcement;
#[path = "common/processes.rs"]
mod process_guard;

fn measure_runtime_enforcement() {
    use std::process::{Command,Stdio};
    let measuring = "crates/resolute/ops/verify-orchestrate-policy-on-host.sh on a host with an accessible compatible container runtime";
    let Some(runtime) = resolute::tools::orchestrate::runtime() else {
        enforcement::stood_down("container resource and network enforcement",Some("no container runtime is installed"),measuring);
        return;
    };
    let available = process_guard::Owned::adopt(Command::new(runtime).arg("info").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap()).output().unwrap();
    if !available.status.success() {
        let why = String::from_utf8_lossy(&available.stderr);
        enforcement::stood_down("container resource and network enforcement",Some(&why),measuring);
        return;
    }
    let tree=Tree(resolute::storage::scratch::root().join(format!("container-runtime-{}",std::process::id())));
    std::fs::create_dir_all(&tree.0).unwrap();
    let source=tree.0.join("probe.c");
    std::fs::write(&source,r#"#include <stdio.h>
#include <stdlib.h>
#include <string.h>
static int equal(const char *path,const char *expected) {
 FILE *file=fopen(path,"r"); char value[128]={0};
 if (!file) return 0;
 fgets(value,sizeof(value),file); fclose(file);
 value[strcspn(value,"\n")]=0;
 return strcmp(value,expected)==0;
}
int main(int argc,char **argv) {
 if (!equal("/sys/fs/cgroup/memory.max","536870912")) return 11;
 if (!equal("/sys/fs/cgroup/cpu.max","100000 100000")) return 12;
 if (argc==1 && !equal("/sys/fs/cgroup/pids.max","100")) return 13;
 FILE *file=fopen("/proc/net/dev","r"); char line[512];
 if (!file) return 14;
 while (fgets(line,sizeof(line),file)) if (strchr(line,':') && !strstr(line,"lo:")) return 15;
 fclose(file); puts("limits enforced"); return 0;
}
"#).unwrap();
    let compiled = match Command::new("cc").args(["-static","-o"]).arg(tree.0.join("probe")).arg(&source).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn() {
        Ok(child) => process_guard::Owned::adopt(child).output().unwrap(),
        Err(error) => {
            enforcement::stood_down("container resource and network enforcement",Some(&error.to_string()),measuring);
            return;
        }
    };
    if !compiled.status.success() {
        let why=String::from_utf8_lossy(&compiled.stderr);
        enforcement::stood_down("container resource and network enforcement",Some(&why),measuring);
        return;
    }
    std::fs::write(tree.0.join("Dockerfile"),"FROM scratch\nCOPY probe /probe\nRUN [\"/probe\",\"build\"]\nENTRYPOINT [\"/probe\"]\n").unwrap();
    let session=format!("runtime-policy-{}",std::process::id());
    struct Images { session:String, root:std::path::PathBuf }
    impl Drop for Images {
        fn drop(&mut self) { let _=resolute::tools::orchestrate::remove_the_sessions_containers(&self.session,&self.root); }
    }
    let _owned=Images{session:session.clone(),root:tree.0.clone()};
    let image=format!("resolute-policy-gate:{}",std::process::id());
    let built=resolute::tools::orchestrate::run(json!({"action":"build","image":image}).as_object().unwrap(),&tree.0,Some(&session)).unwrap();
    assert_eq!(built.result["success"], true, "{:?}", built.result);
    let run=resolute::tools::orchestrate::run(json!({"action":"run","image":image}).as_object().unwrap(),&tree.0,Some(&session)).unwrap();
    let id=run.result["container_id"].as_str().unwrap();
    let waited=process_guard::Owned::adopt(Command::new(runtime).args(["wait",id]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap()).output().unwrap();
    assert!(waited.status.success(),"{}",String::from_utf8_lossy(&waited.stderr));
    assert_eq!(String::from_utf8_lossy(&waited.stdout).trim(),"0","container enforcement probe refused its limits");
}
