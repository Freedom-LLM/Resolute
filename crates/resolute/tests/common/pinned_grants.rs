use std::os::unix::fs::MetadataExt;
use std::path::Path;

pub fn folder(tool: &str, class: &str, path: &Path) -> String {
    let root = path.canonicalize().unwrap();
    let metadata = std::fs::symlink_metadata(&root).unwrap();
    assert!(metadata.is_dir());
    format!("[[grants]]\ntool = {tool:?}\nscope = {:?}\nfolder_root = {:?}\nfolder_filesystem = {:?}\nfolder_inode = {:?}\n", format!("{class}:{}/**", root.display()), root.display().to_string(), resolute::storage::filesystem::of_path(&root, metadata.dev()), metadata.ino().to_string())
}
