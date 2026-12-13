use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use resolute::storage::archive;

#[test]
fn a_member_removed_while_the_export_walks_is_skipped_not_aborted() {
    let root = resolute::storage::scratch::root().join(format!(
        "export-vanish-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("a.txt"), b"first").unwrap();
    std::fs::write(root.join("z.txt"), b"second, removed mid-walk").unwrap();

    let removed = AtomicBool::new(false);
    let vanisher = |_relative: &Path, _bytes: &[u8]| -> archive::Result<()> {
        if !removed.swap(true, Ordering::SeqCst) {
            std::fs::remove_file(root.join("z.txt")).unwrap();
        }
        Ok(())
    };
    let mut out = Vec::new();
    let written = archive::write_dir_checked(&root, &mut out, &|_| true, &|_| None, &vanisher)
        .expect("a member vanishing mid-walk aborted the whole export");

    let names: Vec<String> = written.iter().map(|p| p.display().to_string()).collect();
    assert!(names.iter().any(|n| n.ends_with("a.txt")), "the member present throughout was not written: {names:?}");
    assert!(
        !names.iter().any(|n| n.ends_with("z.txt")),
        "a member removed before the walk reached it was written anyway: {names:?}"
    );

    let entries = archive::read(std::io::Cursor::new(&out)).expect("the archive reads back");
    assert!(
        entries.iter().all(|e| !e.path.display().to_string().ends_with("z.txt")),
        "the vanished member is in the archive body"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn control_a_member_that_stays_is_written() {
    let root = resolute::storage::scratch::root().join(format!(
        "export-stay-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("a.txt"), b"first").unwrap();
    std::fs::write(root.join("z.txt"), b"second").unwrap();
    let mut out = Vec::new();
    let written = archive::write_dir_checked(&root, &mut out, &|_| true, &|_| None, &|_, _| Ok(()))
        .expect("the export ran");
    let names: Vec<String> = written.iter().map(|p| p.display().to_string()).collect();
    assert!(
        names.iter().any(|n| n.ends_with("z.txt")),
        "the control failed: a member left in place was not written: {names:?}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_directory_removed_while_the_export_walks_is_skipped_not_aborted() {
    let root = resolute::storage::scratch::root().join(format!(
        "export-vanish-dir-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("a")).unwrap();
    std::fs::write(root.join("a/one.txt"), b"first").unwrap();
    std::fs::create_dir_all(root.join("z")).unwrap();
    std::fs::write(root.join("z/two.txt"), b"removed mid-walk").unwrap();

    let vanisher = |relative: &Path, bytes: &[u8]| -> archive::Result<()> {
        if relative.file_name() == Some(std::ffi::OsStr::new("z")) && bytes.is_empty() {
            std::fs::remove_dir_all(root.join("z")).unwrap();
        }
        Ok(())
    };
    let mut out = Vec::new();
    let written = archive::write_dir_checked(&root, &mut out, &|_| true, &|_| None, &vanisher)
        .expect("a directory removed after it is seen but before it is read aborted the export");
    let names: Vec<String> = written.iter().map(|p| p.display().to_string()).collect();
    assert!(names.iter().any(|n| n.ends_with("one.txt")), "the surviving member was not written: {names:?}");
    assert!(!names.iter().any(|n| n.ends_with("two.txt")), "a member under a removed directory was written: {names:?}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn an_export_of_a_root_that_is_not_there_fails_rather_than_reporting_an_empty_success() {
    let missing = resolute::storage::scratch::root().join(format!(
        "export-no-root-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&missing);
    let mut out = Vec::new();
    let result = archive::write_dir_checked(&missing, &mut out, &|_| true, &|_| None, &|_, _| Ok(()));
    assert!(
        result.is_err(),
        "exporting a root that is not there reported success with an empty archive, so a backup \
         of a store a clean had emptied would look like it worked"
    );
}
