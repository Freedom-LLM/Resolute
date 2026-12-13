use serde_json::json;
struct Tree(std::path::PathBuf);
impl Drop for Tree { fn drop(&mut self) { std::fs::remove_dir_all(&self.0).unwrap(); } }
#[test]
fn conversion_records_before_and_after_content() {
    let tree = Tree(resolute::storage::scratch::root().join(format!("conversion-record-{}",std::process::id())));
    std::fs::create_dir_all(&tree.0).unwrap();
    std::fs::write(tree.0.join("source.json"),"{\"value\":1}").unwrap();
    std::fs::write(tree.0.join("target.yaml"),"original").unwrap();
    let result=ordinary_call::run("Convert",&json!({"source":"source.json","target_format":"yaml","target_path":"target.yaml"}),&tree.0);
    assert!(result.success,"{:?}",result.error);
    let row=&result.result[resolute::session::history::FILES_WRITTEN][0];
    assert_eq!(row["path"],tree.0.join("target.yaml").display().to_string());
    assert_eq!(row["before_hash"],resolute::events::log::sha256_hex(b"original"));
    assert_eq!(row["after_hash"],resolute::events::log::sha256_hex(&std::fs::read(tree.0.join("target.yaml")).unwrap()));
}
mod common;
#[test]
fn the_session_can_undo_a_conversion_overwrite() {
    let fixture=common::Fixture::new("conversion-undo");
    std::fs::write(fixture.project().join("source.json"),"{\"value\":1}").unwrap();
    let target=fixture.project().join("target.yaml");std::fs::write(&target,"original target").unwrap();
    let provider=common::FakeProvider::start(vec![common::Reply::tool("Convert","{\"source\":\"source.json\",\"target_format\":\"yaml\",\"target_path\":\"target.yaml\"}"),common::Reply::text("Done.")]);
    fixture.write_config(&format!("[model]\nbackend='custom'\nid='test/model'\nbase_url='{}'\napi_key='fixture-token'\n[[grants]]\ntool='Convert'\nscope='write:./**'\n",provider.base_url()));
    let run=fixture.cli_stdin(&["run","convert the file"],"");
    let events:Vec<resolute::events::Event>=fixture.events().iter().map(|event|resolute::events::Event::from_json(&event.to_string()).unwrap()).collect();
    let written=events.iter().find(|event|event.event_type=="tool_result" && event.payload["tool"]=="Convert").unwrap();
    assert_eq!(written.payload["result"]["files_written"][0]["path"],target.display().to_string(),"undo paths must name the project file: {}",run.all());
    resolute::session::history::undo_one(&resolute::storage::Layout::at(fixture.home()),&written.session,&events,written.seq,false).unwrap();
    assert_eq!(std::fs::read_to_string(target).unwrap(),"original target");
}

#[path = "common/ordinary_call.rs"]
mod ordinary_call;
