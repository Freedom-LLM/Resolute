mod common;
#[path = "common/processes.rs"]
mod processes;
use resolute::hooks::{Response, runner::{Hook, HookConfig}};
use std::time::{Duration, Instant};

struct Tree(std::path::PathBuf);
impl Drop for Tree { fn drop(&mut self) { std::fs::remove_dir_all(&self.0).unwrap(); } }
fn root() -> Tree {
    let dir = resolute::storage::scratch::root().join(format!("hook-boundary-{}-{:?}", std::process::id(), std::thread::current().id()));
    std::fs::create_dir_all(&dir).unwrap();
    Tree(dir)
}
fn hook(path: &std::path::Path) -> Hook {
    Hook::new(HookConfig { name: "listener".into(), event: "pre_tool_call".into(), command: format!("python3 {}", path.display()), scope: "project".into(), milestones: vec![], fail_open: false })
}

#[test]
fn daemon_secrets_are_not_in_the_hook_environment() {
    let child = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", "environment_child", "--ignored", "--nocapture"]).env("HOOK_PRIVATE_TOKEN", "tk-gate-hook-private-001").stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().unwrap();
    let output = processes::Owned::adopt(child).output().unwrap();
    assert!(output.status.success(), "{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
}

#[test]
#[ignore = "invoked by the parent gate with an isolated environment"]
fn environment_child() {
    let dir = root();
    let path = dir.0.join("hook.py");
    std::fs::write(&path, "import os, json, sys\nfor line in sys.stdin:\n print(json.dumps({'response':'inject','fragment':json.dumps({'secret':os.environ.get('HOOK_PRIVATE_TOKEN'),'path':os.environ.get('PATH')})}), flush=True)\n").unwrap();
    let mut hook = hook(&path);
    let Response::Inject { fragment } = hook.fire("pre_tool_call", &serde_json::json!({})) else { panic!("hook did not answer") };
    let value: serde_json::Value = serde_json::from_str(&fragment).unwrap();
    assert!(value["secret"].is_null(), "private environment reached hook");
    assert!(value["path"].as_str().is_some_and(|s| !s.is_empty()));
    drop(hook);
    drop(dir);
}

#[test]
fn restart_backoff_does_not_sleep_on_the_caller() {
    let dir = root();
    let path = dir.0.join("hook.py");
    std::fs::write(&path, "import sys\nsys.stderr.write('startup failure\\n')\nsys.exit(1)\n").unwrap();
    let mut hook = hook(&path);
    hook.fire("pre_tool_call", &serde_json::json!({}));
    assert!(hook.last_error.as_deref().is_some_and(|s| s.contains("startup failure")));
    let start = Instant::now();
    hook.fire("pre_tool_call", &serde_json::json!({}));
    assert!(start.elapsed() < Duration::from_secs(1), "caller slept: {:?}", start.elapsed());
    drop(hook);
    drop(dir);
}

#[test]
fn a_hook_failure_does_not_print_a_configured_secret() {
    let fixture=common::Fixture::new("hook-stderr-secret");
    let path=fixture.root.join("failure.py");
    let token="tk-gate-hook-stderr-001";
    std::fs::write(&path,format!("import sys\nsys.stderr.write('{}'+chr(10))\nsys.exit(1)\n",token)).unwrap();
    let provider=common::FakeProvider::start(vec![common::Reply::text("Done.")]);
    fixture.write_config(&format!("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"{token}\"\n[hooks.custom]\nlistener = {{event = \"pre_user_msg\", command = \"python3 {}\", scope = \"project\"}}\n",provider.base_url(),path.display()));
    let screen=fixture.cli_stdin(&["run","say something"],"").all();
    assert!(screen.contains("stderr"),"failure diagnostic missing: {screen}");
    assert!(!screen.contains(token),"hook diagnostic printed a configured secret");
}

#[test]
fn a_hook_skipped_during_backoff_does_not_claim_it_answered() {
    let dir=root(); let path=dir.0.join("hook.py");
    std::fs::write(&path,"import sys\nsys.exit(1)\n").unwrap();
    let mut hook=hook(&path);
    hook.fire("pre_tool_call", &serde_json::json!({}));
    assert!(hook.last_error.take().is_some());
    hook.fire("pre_tool_call", &serde_json::json!({}));
    assert!(hook.last_error.as_deref().is_some_and(|s|s.contains("backoff")),"a skipped hook appeared to answer");
}
