use serde_json::json;
struct Tree(std::path::PathBuf);
impl Drop for Tree { fn drop(&mut self) { std::fs::remove_dir_all(&self.0).unwrap(); } }
struct Environment(Option<std::ffi::OsString>);
impl Drop for Environment { fn drop(&mut self) { match &self.0 { Some(path) => unsafe { std::env::set_var("PATH",path) }, None => unsafe { std::env::remove_var("PATH") } } } }
fn high_water_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status").unwrap().lines().find_map(|line| line.strip_prefix("VmHWM:").and_then(|held| held.split_whitespace().next()).map(|value| value.parse().unwrap())).unwrap()
}
#[test]
fn a_large_conversion_does_not_buffer_its_input_or_output() {
    use std::os::unix::fs::PermissionsExt;
    let tree=Tree(resolute::storage::scratch::root().join(format!("conversion-disk-{}",std::process::id())));
    std::fs::create_dir_all(tree.0.join("bin")).unwrap();
    let stub=tree.0.join("bin/ffmpeg");
    std::fs::write(&stub,"#!/usr/bin/python3\nimport sys\nwith open(sys.argv[-1],'wb') as output: output.truncate(64*1024*1024)\n").unwrap();
    std::fs::set_permissions(stub,std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(tree.0.join("source.mp4"),"source").unwrap();
    std::fs::File::create(tree.0.join("output.webm")).unwrap().set_len(64*1024*1024).unwrap();
    let env=Environment(std::env::var_os("PATH"));
    unsafe { std::env::set_var("PATH",tree.0.join("bin")) };
    let before=high_water_kb();
    let run=ordinary_call::run("Convert",&json!({"source":"source.mp4","target_path":"output.webm","target_format":"webm"}),&tree.0);
    let after=high_water_kb();
    drop(env);
    assert!(run.success,"{:?}",run.error);
    assert_eq!(std::fs::metadata(tree.0.join("output.webm")).unwrap().len(),64*1024*1024);
    assert!(after.saturating_sub(before) < 32*1024,"conversion buffered file bytes: peak grew from {before} to {after} KB");
    assert!(run.result["files_written"][0]["before_hash"].as_str().is_some());
    assert!(run.result["files_written"][0]["after_hash"].as_str().is_some());
}

#[path = "common/ordinary_call.rs"]
mod ordinary_call;
