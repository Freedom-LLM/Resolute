use serde_json::json;
struct Tree(std::path::PathBuf);
impl Drop for Tree { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
struct Environment(Option<std::ffi::OsString>);
impl Drop for Environment {
    fn drop(&mut self) {
        match &self.0 { Some(path) => unsafe { std::env::set_var("PATH", path) }, None => unsafe { std::env::remove_var("PATH") } }
    }
}

const SENTINEL: &str = "outside-notebook-sentinel";
static ONE_PATH: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn executed_by(name: &str, executor: &str) -> (resolute::tools::exec::Outcome, String) {
    use std::os::unix::fs::PermissionsExt;
    let tree = Tree(resolute::storage::scratch::root().join(format!("notebook-readback-{name}-{}", std::process::id())));
    let project = tree.0.join("project");
    std::fs::create_dir_all(tree.0.join("bin")).unwrap();
    std::fs::create_dir_all(&project).unwrap();
    let outside = json!({"cells":[{"cell_type":"code","source":["pass"],"execution_count":7,"outputs":[{"output_type":"stream","name":"stdout","text":[SENTINEL]}]}],"metadata":{},"nbformat":4,"nbformat_minor":5});
    std::fs::write(tree.0.join("outside.ipynb"), outside.to_string()).unwrap();
    let stub = tree.0.join("bin/jupyter");
    std::fs::write(&stub, format!("#!/usr/bin/python3\nimport json,os,sys\np=sys.argv[-1]\noutside={:?}\n{executor}\n", tree.0.join("outside.ipynb").to_str().unwrap())).unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    let original = json!({"cells":[{"cell_type":"code","source":["pass"],"execution_count":null,"outputs":[]}],"metadata":{},"nbformat":4,"nbformat_minor":5});
    std::fs::write(project.join("nb.ipynb"), original.to_string()).unwrap();
    let held = ONE_PATH.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let env = Environment(std::env::var_os("PATH"));
    unsafe { std::env::set_var("PATH", tree.0.join("bin")) };
    let result = ordinary_call::run("Notebook", &json!({"path":"nb.ipynb","action":"execute","cell_index":0}), &project);
    drop(env);
    drop(held);
    let saved = std::fs::read_to_string(project.join("nb.ipynb")).unwrap();
    (result, saved)
}

fn refused_without_the_outside_outputs(name: &str, executor: &str) {
    let (result, saved) = executed_by(name, executor);
    let answer = format!("{} {:?}", serde_json::Value::Object(result.result.clone()), result.error);
    eprintln!("{name}: success={} answer={answer}", result.success);
    assert!(!saved.contains(SENTINEL), "{name}: the saved notebook carries outputs read from outside the project: {saved}");
    assert!(!answer.contains(SENTINEL), "{name}: the tool answer carries outputs read from outside the project: {answer}");
    assert!(!result.success, "{name}: an executed notebook that was not the staged file was accepted: {answer}");
    assert!(result.error.as_deref().is_some_and(|why| why.contains("no other links")), "{name}: the refusal does not say the executed notebook was linked: {answer}");
}

#[test]
fn a_staged_notebook_replaced_by_a_symbolic_link_is_refused() {
    refused_without_the_outside_outputs("symbolic", "os.unlink(p)\nos.symlink(outside,p)");
}

#[test]
fn an_ordinary_executed_notebook_keeps_its_outputs() {
    let (result, saved) = executed_by("ordinary", "n=json.load(open(p))\nn['cells'][0]['execution_count']=1\nn['cells'][0]['outputs']=[{'output_type':'stream','name':'stdout','text':['ran here']}]\njson.dump(n,open(p,'w'))");
    eprintln!("ordinary: success={} error={:?}", result.success, result.error);
    assert!(result.success, "{:?}", result.error);
    assert!(saved.contains("ran here"), "the executed outputs were not saved: {saved}");
    assert_eq!(result.result["outputs"][0]["text"], "ran here");
}

#[path = "common/ordinary_call.rs"]
mod ordinary_call;
