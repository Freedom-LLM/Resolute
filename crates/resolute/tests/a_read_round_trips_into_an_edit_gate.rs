use resolute::{gateway::ToolCall, session::live::LiveSession, storage::{Layout, perms::Policy}};
use serde_json::json;
struct Tree(std::path::PathBuf);
impl Drop for Tree { fn drop(&mut self) { std::fs::remove_dir_all(&self.0).unwrap(); } }
#[test]
fn rust_source_reaches_edit_without_changing_its_bytes() {
    let mut failures=Vec::new();
    for source in ["let a = [1, 2];", "a && b", "[resolute: skill available]", "[STALE: file changed]", "[REDACTED: secret]", "{\"items\":[1,2],\"nested\":[[3],[4]]}"] {
        let tree=Tree(resolute::storage::scratch::root().join(format!("read-edit-{}-{:?}",std::process::id(),std::thread::current().id())));
        let project=tree.0.join("project");std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join("source.rs"),source).unwrap();
        let mut session=LiveSession::start(&Layout::at(tree.0.join("home")),Policy::default(),4096,project.to_str().unwrap(),"test/model",Default::default(),None,None,None,None).unwrap();
        let call=ToolCall{call_id:"read".into(),tool:"Read".into(),args:json!({"path":"source.rs"}).as_object().unwrap().clone()};
        session.model_turn(None,std::slice::from_ref(&call),"tool_calls",None,None,false,0).unwrap();
        let read=ordinary_call::run("Read",&json!(call.args),&project);assert!(read.success);
        session.record("tool_result",json!({"call_id":"read","tool":"Read","success":true,"duration_ms":0,"result":read.result}).as_object().unwrap().clone()).unwrap();
        let history=session.history(0);let shown=&history.iter().find(|m|m.call_id.as_deref()==Some("read")).unwrap().content;
        let result:serde_json::Value=serde_json::from_str(shown).unwrap();let model_text=result["result"]["content"].as_str().unwrap();
        let edited=ordinary_call::run("Edit",&json!({"path":"source.rs","old_string":model_text,"new_string":"replacement"}),&project);
        if model_text!=source || !edited.success { failures.push(format!("source={source:?}, model={model_text:?}, edit={:?}",edited.error)); }
        if edited.success { assert_eq!(std::fs::read_to_string(project.join("source.rs")).unwrap(),"replacement"); }
    }
    assert!(failures.is_empty(),"{}",failures.join("\n"));
}

mod common;
#[test]
fn unchanged_source_is_edited_through_a_real_turn() {
    for (path, source) in [("source.rs", "let a = [1, 2];\na && b"), ("data.json", "{\"items\":[1,2],\"nested\":[[3],[4]]}"), ("notes.txt", "[resolute: skill available]\n[STALE: file changed]\n[REDACTED: secret]")] {
        let fixture = common::Fixture::new("model-read-edit");
        std::fs::write(fixture.project().join(path), source).unwrap();
        let provider = common::FakeProvider::start(vec![
            common::Reply::tool("Read", &json!({"path":path}).to_string()),
            common::Reply::tool("Edit", &json!({"path":path,"old_string":source,"new_string":"replacement"}).to_string()),
            common::Reply::text("Done.")
        ]);
        fixture.write_config(&format!("[model]\nbackend='custom'\nid='test/model'\nbase_url='{}'\napi_key='fixture-token'\n[[grants]]\ntool='Edit'\nscope='write:./**'\n", provider.base_url()));
        let run=fixture.cli_stdin(&["run","read and edit the file"], "y\n");
        assert!(run.ok, "{}",run.all());
        assert_eq!(std::fs::read_to_string(fixture.project().join(path)).unwrap(),"replacement", "{}",run.all());
        let requests=provider.requests();
        let shown=requests.iter().flat_map(|request|request["messages"].as_array().into_iter().flatten())
            .find(|message| message["role"] == "tool").expect("Read did not reach the provider");
        let result:serde_json::Value=serde_json::from_str(shown["content"].as_str().unwrap()).unwrap();
        assert_eq!(result["result"]["content"], source);
    }
}

#[path = "common/ordinary_call.rs"]
mod ordinary_call;
