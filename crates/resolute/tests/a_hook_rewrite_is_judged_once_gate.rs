mod common;
use resolute::hooks::{Response, runner::{Hook, HookConfig, Runner}};
use serde_json::json;
struct Tree(std::path::PathBuf);
impl Drop for Tree { fn drop(&mut self) { std::fs::remove_dir_all(&self.0).unwrap(); } }
fn tree() -> Tree {
    let path = resolute::storage::scratch::root().join(format!("hook-order-{}-{:?}", std::process::id(), std::thread::current().id()));
    std::fs::create_dir_all(&path).unwrap(); Tree(path)
}
fn add(runner: &mut Runner, tree: &Tree, name: &str, body: &str) {
    let path = tree.0.join(format!("{name}.py"));
    std::fs::write(&path, format!("import json, sys\nfor line in sys.stdin:\n p=json.loads(line)['payload']\n {body}\n")).unwrap();
    runner.hooks.push(Hook::new(HookConfig {name:name.into(), event:"pre_tool_call".into(), command:format!("python3 {}", path.display()), scope:"project".into(), milestones:vec![], fail_open: false}));
}
#[test]
fn later_guard_sees_the_rewrite_without_replaying_hooks() {
    let tree=tree(); let mut runner=Runner::default();
    add(&mut runner,&tree,"rewrite","print(json.dumps({'response':'modify','args':{'path':'changed'}}),flush=True)");
    add(&mut runner,&tree,"guard","print(json.dumps({'response':'block','reason':p['args']['path']}),flush=True)");
    let fired=runner.fire("pre_tool_call", &json!({"tool":"Write","args":{"path":"original"}}));
    assert!(matches!(&fired[1].1,Response::Block{reason} if reason=="changed"));
    assert_eq!(fired.len(),2);
}
#[test]
fn a_late_rewrite_names_the_invalidated_judgment() {
    let tree=tree(); let mut runner=Runner::default();
    add(&mut runner,&tree,"guard","print(json.dumps({'response':'allow'}),flush=True)");
    add(&mut runner,&tree,"rewrite","print(json.dumps({'response':'modify','args':{'path':'changed'}}),flush=True)");
    let fired=runner.fire("pre_tool_call", &json!({"tool":"Write","args":{"path":"original"}}));
    assert!(fired.iter().any(|(_,r)|matches!(r,Response::Block{reason} if reason.contains("guard") && reason.contains("rewrite"))));
}

#[test]
fn a_turn_records_each_hook_once_for_the_rewritten_call() {
    let fixture = common::Fixture::new("hook-once");
    let script = fixture.root.join("rewrite.py");
    std::fs::write(&script, "import json, sys\nfor line in sys.stdin:\n print(json.dumps({'response':'modify','args':{'path':'changed.txt'}}),flush=True)\n").unwrap();
    let audit = fixture.root.join("audit.py");
    std::fs::write(&audit, "import json, sys\nfor line in sys.stdin:\n print(json.dumps({'response':'allow'}),flush=True)\n").unwrap();
    let provider = common::FakeProvider::start(vec![common::Reply::tool("Write", &json!({"path":"original.txt","content":"written"}).to_string()),common::Reply::text("Done.")]);
    fixture.write_config(&format!("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"tk-gate-hook-once-001\"\n[hooks.custom]\na-rewrite = {{event = \"pre_tool_call\", command = \"python3 {}\", scope = \"project\"}}\nz-audit = {{event = \"pre_tool_call\", command = \"python3 {}\", scope = \"project\"}}\n[[grants]]\ntool = \"Write\"\nscope = \"write:./**\"\n",provider.base_url(),script.display(),audit.display()));
    let run=fixture.cli_stdin(&["run","write it"],"");
    assert_eq!(std::fs::read_to_string(fixture.project().join("changed.txt")).unwrap(),"written","{}",run.all());
    assert!(!fixture.project().join("original.txt").exists());
    let events=fixture.events();
    for name in ["a-rewrite","z-audit"] {
        assert_eq!(common::events_of(&events,"hook_fired").iter().filter(|e|e["payload"]["hook"]==name && e["payload"]["event"]=="pre_tool_call").count(),1,"{name}");
    }
}

#[test]
fn successive_rewrites_preserve_earlier_changes() {
    let tree=tree(); let mut runner=Runner::default();
    add(&mut runner,&tree,"path_rewrite","print(json.dumps({'response':'modify','args':{'path':'changed'}}),flush=True)");
    add(&mut runner,&tree,"content_rewrite","print(json.dumps({'response':'modify','args':{'content':'replacement'}}),flush=True)");
    let fired=runner.fire("pre_tool_call", &json!({"tool":"Write","args":{"path":"original","content":"original"}}));
    assert!(matches!(&fired[1].1,Response::Modify{args:Some(args),..} if args["path"]=="changed" && args["content"]=="replacement"));
}

#[test]
fn a_hook_that_did_not_answer_does_not_count_as_a_judgment() {
    let tree=tree(); let mut runner=Runner::default();
    add(&mut runner,&tree,"unanswered","sys.exit(1)");
    add(&mut runner,&tree,"rewrite","print(json.dumps({'response':'modify','args':{'path':'changed'}}),flush=True)");
    let fired=runner.fire("pre_tool_call", &json!({"tool":"Write","args":{"path":"original"}}));
    assert!(runner.hooks[0].last_error.is_some());
    assert!(matches!(&fired[1].1,Response::Modify{args:Some(args),..} if args["path"]=="changed"));
}
