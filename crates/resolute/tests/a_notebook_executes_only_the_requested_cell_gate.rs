use serde_json::json;
struct Tree(std::path::PathBuf);
impl Drop for Tree { fn drop(&mut self) { std::fs::remove_dir_all(&self.0).unwrap(); } }
struct Environment(Option<std::ffi::OsString>);
impl Drop for Environment {
    fn drop(&mut self) {
        match &self.0 { Some(path) => unsafe { std::env::set_var("PATH", path) }, None => unsafe { std::env::remove_var("PATH") } }
    }
}
#[test]
fn execution_runs_one_cell_and_records_the_notebook_write() {
    use std::os::unix::fs::PermissionsExt;
    let tree=Tree(resolute::storage::scratch::root().join(format!("notebook-selection-{}",std::process::id())));
    std::fs::create_dir_all(tree.0.join("bin")).unwrap();
    let stub=tree.0.join("bin/jupyter");
    std::fs::write(&stub,"#!/usr/bin/python3\nimport json,sys\np=sys.argv[-1]\nn=json.load(open(p))\nfor c in n['cells']:\n if c['cell_type']=='code':\n  exec(''.join(c['source']))\n  c['execution_count']=1\n  c['outputs']=[]\njson.dump(n,open(p,'w'))\n").unwrap();
    std::fs::set_permissions(&stub,std::fs::Permissions::from_mode(0o755)).unwrap();
    let original=json!({"cells":[
        {"cell_type":"code","source":["state = 41; open('prerequisite','w').write('ran')"],"execution_count":null,"outputs":[]},
        {"cell_type":"code","source":"open('requested','w').write(str(state + 1))","execution_count":null,"outputs":[]},
        {"cell_type":"code","source":"open('unwanted_later','w').write('ran')","execution_count":null,"outputs":[]}
    ],"metadata":{},"nbformat":4,"nbformat_minor":5});
    let bytes=format!(" \n{{\"retain\":18446744073709551617123,{}\n}}\n", &original.to_string()[1..original.to_string().len()-1]).into_bytes();
    std::fs::write(tree.0.join("nb.ipynb"),&bytes).unwrap();
    let env=Environment(std::env::var_os("PATH"));
    unsafe { std::env::set_var("PATH",tree.0.join("bin")) };
    let result=ordinary_call::run("Notebook",&json!({"path":"nb.ipynb","action":"execute","cell_index":1}),&tree.0);
    drop(env);
    assert!(result.success,"{:?}",result.error);
    assert!(tree.0.join("requested").exists());
    assert_eq!(std::fs::read_to_string(tree.0.join("requested")).unwrap(), "42");
    assert!(tree.0.join("prerequisite").exists());
    assert!(!tree.0.join("unwanted_later").exists(), "a cell after the requested index executed");
    let current:serde_json::Value=serde_json::from_slice(&std::fs::read(tree.0.join("nb.ipynb")).unwrap()).unwrap();
    assert_eq!(current["cells"][0]["source"],original["cells"][0]["source"]);
    assert!(std::fs::read_to_string(tree.0.join("nb.ipynb")).unwrap().starts_with(" \n{\"retain\":18446744073709551617123,"));
    assert!(std::fs::read_to_string(tree.0.join("nb.ipynb")).unwrap().ends_with("\n}\n"));
    assert_eq!(result.result["before_hash"],resolute::events::log::sha256_hex(&bytes));
    assert_eq!(result.result["after_hash"],resolute::events::log::sha256_hex(&std::fs::read(tree.0.join("nb.ipynb")).unwrap()));
}
mod common;
#[test]
fn the_session_can_undo_its_recorded_notebook_execution() {
    use std::os::unix::fs::PermissionsExt;
    let fixture=common::Fixture::new("notebook-execution-undo");
    let bin=fixture.root.join("bin");std::fs::create_dir_all(&bin).unwrap();
    let stub=bin.join("jupyter");
    std::fs::write(&stub,"#!/usr/bin/python3\nimport json,sys\np=sys.argv[-1]\nn=json.load(open(p))\nfor c in n['cells']:\n if c['cell_type']=='code': c['execution_count']=1\njson.dump(n,open(p,'w'))\n").unwrap();
    std::fs::set_permissions(stub,std::fs::Permissions::from_mode(0o755)).unwrap();
    let original=serde_json::to_vec(&json!({"cells":[{"cell_type":"code","source":["print(1)"],"execution_count":null,"outputs":[]}],"metadata":{},"nbformat":4,"nbformat_minor":5})).unwrap();
    let path=fixture.project().join("nb.ipynb");std::fs::write(&path,&original).unwrap();
    let provider=common::FakeProvider::start(vec![common::Reply::tool("Notebook","{\"path\":\"nb.ipynb\",\"action\":\"execute\",\"cell_index\":0}"),common::Reply::text("Done.")]);
    fixture.write_config(&format!("[model]\nbackend='custom'\nid='test/model'\nbase_url='{}'\napi_key='fixture-token'\n[[grants]]\ntool='Notebook'\nscope='execute:./**'\n",provider.base_url()));
    let run=fixture.cli_with_path(&["run","execute the cell"],Some(&bin));
    let events:Vec<resolute::events::Event>=fixture.events().iter().map(|event|resolute::events::Event::from_json(&event.to_string()).unwrap()).collect();
    let written=events.iter().find(|event|event.event_type=="tool_result" && event.payload["tool"]=="Notebook").unwrap();
    assert!(written.payload["success"].as_bool().unwrap(),"{}",run.all());
    assert_ne!(std::fs::read(&path).unwrap(),original);
    resolute::session::history::undo_one(&resolute::storage::Layout::at(fixture.home()),&written.session,&events,written.seq,false).unwrap();
    assert_eq!(std::fs::read(path).unwrap(),original);
}

#[path = "common/ordinary_call.rs"]
mod ordinary_call;
