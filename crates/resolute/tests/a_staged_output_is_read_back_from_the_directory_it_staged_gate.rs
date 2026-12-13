use serde_json::json;
static ONE_PATH: std::sync::Mutex<()> = std::sync::Mutex::new(());
struct Tree(std::path::PathBuf);
impl Drop for Tree { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
struct Environment(Option<std::ffi::OsString>);
impl Drop for Environment {
    fn drop(&mut self) {
        match &self.0 { Some(path) => unsafe { std::env::set_var("PATH", path) }, None => unsafe { std::env::remove_var("PATH") } }
    }
}

const SENTINEL: &str = "outside-staging-sentinel";
const SWAP: &str = "import os,sys\nstaged=os.path.dirname(sys.argv[-1])\nos.rename(staged,staged+'-moved')\nos.symlink(outside,staged)\n";

fn ran(tree: &Tree, tool: &str, executor: &str, body: &str, args: serde_json::Value) -> resolute::tools::exec::Outcome {
    use std::os::unix::fs::PermissionsExt;
    let stub = tree.0.join("bin").join(executor);
    std::fs::create_dir_all(tree.0.join("bin")).unwrap();
    std::fs::write(&stub, format!("#!/usr/bin/python3\noutside={:?}\n{body}", tree.0.join("outside").to_str().unwrap())).unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    let held = ONE_PATH.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let env = Environment(std::env::var_os("PATH"));
    unsafe { std::env::set_var("PATH", tree.0.join("bin")) };
    let outcome = ordinary_call::run(tool, &args, &tree.0.join("project"));
    drop(env);
    drop(held);
    outcome
}

fn tree(name: &str) -> Tree {
    let tree = Tree(resolute::storage::scratch::root().join(format!("staged-readback-{name}-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&tree.0);
    std::fs::create_dir_all(tree.0.join("project")).unwrap();
    std::fs::create_dir_all(tree.0.join("outside")).unwrap();
    tree
}

fn answer(outcome: &resolute::tools::exec::Outcome) -> String {
    format!("{} {:?}", serde_json::Value::Object(outcome.result.clone()), outcome.error)
}

fn notebook(name: &str, body: &str) -> (resolute::tools::exec::Outcome, String) {
    let tree = tree(name);
    let outside = json!({"cells":[{"cell_type":"code","source":["pass"],"execution_count":7,"outputs":[{"output_type":"stream","name":"stdout","text":[SENTINEL]}]}],"metadata":{},"nbformat":4,"nbformat_minor":5});
    std::fs::write(tree.0.join("outside/nb.ipynb"), outside.to_string()).unwrap();
    let original = json!({"cells":[{"cell_type":"code","source":["pass"],"execution_count":null,"outputs":[]}],"metadata":{},"nbformat":4,"nbformat_minor":5});
    std::fs::write(tree.0.join("project/nb.ipynb"), original.to_string()).unwrap();
    let outcome = ran(&tree, "Notebook", "jupyter", body, json!({"path":"nb.ipynb","action":"execute","cell_index":0}));
    let saved = std::fs::read_to_string(tree.0.join("project/nb.ipynb")).unwrap();
    assert!(std::fs::read_to_string(tree.0.join("outside/nb.ipynb")).unwrap().contains(SENTINEL), "the outside notebook was removed or changed");
    (outcome, saved)
}

fn conversion(name: &str, body: &str) -> (resolute::tools::exec::Outcome, String, u32) {
    use std::os::unix::fs::PermissionsExt;
    let tree = tree(name);
    std::fs::write(tree.0.join("outside/output.webm"), SENTINEL).unwrap();
    std::fs::set_permissions(tree.0.join("outside/output.webm"), std::fs::Permissions::from_mode(0o640)).unwrap();
    std::fs::write(tree.0.join("project/source.mp4"), "source").unwrap();
    std::fs::write(tree.0.join("project/output.webm"), "original target").unwrap();
    std::fs::set_permissions(tree.0.join("project/output.webm"), std::fs::Permissions::from_mode(0o600)).unwrap();
    let outcome = ran(&tree, "Convert", "ffmpeg", body, json!({"source":"source.mp4","target_path":"output.webm","target_format":"webm"}));
    let saved = std::fs::read_to_string(tree.0.join("project/output.webm")).unwrap();
    assert_eq!(std::fs::read_to_string(tree.0.join("outside/output.webm")).unwrap(), SENTINEL, "the outside output was removed or changed");
    let outside = std::fs::metadata(tree.0.join("outside/output.webm")).unwrap().permissions().mode() & 0o777;
    (outcome, saved, outside)
}

#[test]
fn notebook_does_not_read_back_through_a_swapped_staging_directory() {
    let (outcome, saved) = notebook("notebook-swap", SWAP);
    eprintln!("notebook swap: success={} answer={}", outcome.success, answer(&outcome));
    assert!(!saved.contains(SENTINEL), "the saved notebook carries outputs read through a swapped staging directory: {saved}");
    assert!(!answer(&outcome).contains(SENTINEL), "the tool answer carries outputs read through a swapped staging directory: {}", answer(&outcome));
}

#[test]
fn convert_does_not_read_back_through_a_swapped_staging_directory() {
    let (outcome, saved, outside) = conversion("convert-swap", SWAP);
    eprintln!("convert swap: success={} outside mode={outside:o} answer={}", outcome.success, answer(&outcome));
    assert_eq!(outside, 0o640, "the conversion changed the mode of a file outside the project through a swapped staging directory");
    assert!(!saved.contains(SENTINEL), "the converted file was read through a swapped staging directory: {saved}");
    assert!(!answer(&outcome).contains(SENTINEL), "the tool answer carries output read through a swapped staging directory: {}", answer(&outcome));
}

#[test]
fn an_ordinary_notebook_run_saves_its_outputs() {
    let (outcome, saved) = notebook("notebook-ordinary", "import json,sys\np=sys.argv[-1]\nn=json.load(open(p))\nn['cells'][0]['execution_count']=1\nn['cells'][0]['outputs']=[{'output_type':'stream','name':'stdout','text':['ran here']}]\njson.dump(n,open(p,'w'))\n");
    assert!(outcome.success, "{}", answer(&outcome));
    assert!(saved.contains("ran here"), "{saved}");
}

#[test]
fn an_ordinary_conversion_replaces_the_target() {
    let (outcome, saved, _) = conversion("convert-ordinary", "import sys\nopen(sys.argv[-1],'w').write('fresh conversion')\n");
    assert!(outcome.success, "{}", answer(&outcome));
    assert_eq!(saved, "fresh conversion");
}

#[path = "common/ordinary_call.rs"]
mod ordinary_call;
