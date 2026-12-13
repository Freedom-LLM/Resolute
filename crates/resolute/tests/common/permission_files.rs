use std::io::Read;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

pub(crate) fn private_replacement(path: &Path, write: impl Fn()) {
    private_replacement_of(path, b"held operator configuration", write);
}

pub(crate) fn private_replacement_of(path: &Path, original: &[u8], write: impl Fn()) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, original).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let mut held = std::fs::File::open(path).unwrap();
    let inode = held.metadata().unwrap().ino();
    write();
    let metadata = std::fs::metadata(path).unwrap();
    assert_eq!(metadata.permissions().mode() & 0o777, 0o600, "operator configuration must be private");
    assert_ne!(metadata.ino(), inode, "replacement must publish a privately created inode");
    let mut bytes = Vec::new();
    held.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, original, "a replacement must leave the held inode intact");
    assert_ne!(std::fs::read(path).unwrap(), original);
    std::fs::remove_file(path).unwrap();
    write();
    assert_eq!(std::fs::metadata(path).unwrap().permissions().mode() & 0o777, 0o600, "a new operator configuration must be private");
}

pub(crate) fn layout(name: &str) -> crate::storage::Layout {
    let dir = crate::storage::scratch::root().join(format!("configuration-permissions-{name}-{}-{:?}", std::process::id(), std::thread::current().id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    crate::storage::Layout::at(dir)
}
