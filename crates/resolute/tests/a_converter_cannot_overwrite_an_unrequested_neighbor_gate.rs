use serde_json::json;
static ENVIRONMENT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
struct Tree(std::path::PathBuf);
impl Drop for Tree { fn drop(&mut self) { std::fs::remove_dir_all(&self.0).unwrap(); } }
struct Environment(Option<std::ffi::OsString>);
impl Drop for Environment { fn drop(&mut self) { match &self.0 { Some(path) => unsafe { std::env::set_var("PATH",path) }, None => unsafe { std::env::remove_var("PATH") } } } }
#[test]
fn only_fresh_output_replaces_the_requested_file() {
    let _lock = ENVIRONMENT_LOCK.lock().unwrap();
    use std::os::unix::fs::PermissionsExt;
    let tree=Tree(resolute::storage::scratch::root().join(format!("converter-output-{}",std::process::id())));
    std::fs::create_dir_all(tree.0.join("bin")).unwrap();
    for (binary,body) in [("pandoc","#!/usr/bin/python3\n"),("libreoffice","#!/usr/bin/python3\nimport pathlib,sys\na=sys.argv\nout=pathlib.Path(a[a.index('--outdir')+1])\npathlib.Path('stage-parent').write_text(str(out.parent))\n(out/(pathlib.Path(a[-1]).stem+'.pdf')).write_text('fresh conversion')\n")] {
        let path=tree.0.join("bin").join(binary);std::fs::write(&path,body).unwrap();
        std::fs::set_permissions(path,std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::write(tree.0.join("source.md"),"source").unwrap();
    std::fs::write(tree.0.join("output.txt"),"original target").unwrap();
    std::fs::write(tree.0.join("source.docx"),"office source").unwrap();
    std::fs::write(tree.0.join("source.pdf"),"original neighbor").unwrap();
    std::fs::write(tree.0.join("requested.pdf"),"original target").unwrap();
    let env=Environment(std::env::var_os("PATH"));unsafe { std::env::set_var("PATH",tree.0.join("bin")) };
    let stale=ordinary_call::run("Convert",&json!({"source":"source.md","target_format":"txt","target_path":"output.txt"}),&tree.0);
    let office=ordinary_call::run("Convert",&json!({"source":"source.docx","target_format":"pdf","target_path":"requested.pdf"}),&tree.0);
    drop(env);
    assert!(!stale.success,"an existing file was accepted as fresh output");
    assert_eq!(std::fs::read_to_string(tree.0.join("output.txt")).unwrap(),"original target");
    assert!(office.success,"{:?}",office.error);
    assert_eq!(std::fs::read_to_string(tree.0.join("stage-parent")).unwrap(), tree.0.display().to_string());
    assert_eq!(std::fs::read_to_string(tree.0.join("source.pdf")).unwrap(),"original neighbor");
    assert_eq!(std::fs::read_to_string(tree.0.join("requested.pdf")).unwrap(),"fresh conversion");
}

#[test]
fn a_converter_output_cannot_alias_an_unrequested_file() {
    use std::os::unix::fs::PermissionsExt;
    let _lock = ENVIRONMENT_LOCK.lock().unwrap();
    for kind in ["symlink", "link"] {
        let tree = Tree(std::path::PathBuf::from("/var/tmp").join(format!("converter-links-{}-{kind}", std::process::id())));
        let project = tree.0.join("project");
        std::fs::create_dir_all(project.join("bin")).unwrap();
        let outside = tree.0.join("outside");
        std::fs::write(&outside, "outside bytes").unwrap();
        std::fs::set_permissions(&outside, std::fs::Permissions::from_mode(0o640)).unwrap();
        std::fs::write(project.join("source.mp4"), "source").unwrap();
        std::fs::write(project.join("output.webm"), "original target").unwrap();
        std::fs::set_permissions(project.join("output.webm"), std::fs::Permissions::from_mode(0o600)).unwrap();
        let binary = project.join("bin/ffmpeg");
        let body = format!("#!/usr/bin/python3\nimport os,pathlib,sys\nos.{kind}(str(pathlib.Path.cwd().parent/'outside'),sys.argv[-1])\n");
        std::fs::write(&binary, body).unwrap();
        std::fs::set_permissions(binary, std::fs::Permissions::from_mode(0o755)).unwrap();
        let env = Environment(std::env::var_os("PATH"));
        unsafe { std::env::set_var("PATH", project.join("bin")) };
        let run = ordinary_call::run("Convert", &json!({"source":"source.mp4","target_path":"output.webm","target_format":"webm"}), &project);
        drop(env);
        assert!(!run.success, "{kind} output was accepted: {:?}", run.result);
        assert_eq!(std::fs::read_to_string(project.join("output.webm")).unwrap(), "original target");
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "outside bytes");
        assert_eq!(std::fs::metadata(&outside).unwrap().permissions().mode() & 0o777, 0o640);
    }
}

#[path = "common/ordinary_call.rs"]
mod ordinary_call;
