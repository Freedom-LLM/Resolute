mod common;

use common::Fixture;
use resolute::storage::archive;
use std::cell::Cell;
use std::path::Path;

#[test]
fn a_file_replaced_by_a_link_after_the_export_check_is_not_read() {
    let fixture = Fixture::new("export-leaf-swap");
    let root = fixture.project();
    let outside = fixture.root.join("outside");
    std::fs::write(&outside, "outside content").unwrap();
    std::fs::write(root.join("note"), "checked content").unwrap();
    let swapped = Cell::new(false);
    let mut output = Vec::new();
    let result = archive::write_dir_checked(&root, &mut output, &|_| true, &|_| None, &|relative, data| {
        if relative == Path::new("note") && data.is_empty() && !swapped.replace(true) {
            std::fs::remove_file(root.join(relative)).unwrap();
            std::os::unix::fs::symlink(&outside, root.join(relative)).unwrap();
        }
        assert_ne!(data, b"outside content", "the export read the replacement link");
        Ok(())
    });
    assert!(swapped.get(), "the swap was not reached");
    assert!(result.is_err(), "a replaced file was exported");
}

#[test]
fn a_directory_replaced_by_a_link_after_the_export_check_is_not_entered() {
    let fixture = Fixture::new("export-directory-swap");
    let root = fixture.project();
    let outside = fixture.root.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("secret"), "outside content").unwrap();
    std::fs::create_dir_all(root.join("notes")).unwrap();
    std::fs::write(root.join("notes/note"), "checked content").unwrap();
    let swapped = Cell::new(false);
    let mut output = Vec::new();
    let result = archive::write_dir_checked(&root, &mut output, &|_| true, &|_| None, &|relative, _| {
        assert_ne!(relative, Path::new("notes/secret"), "the export entered the replacement link");
        if relative == Path::new("notes") && !swapped.replace(true) {
            std::fs::rename(root.join("notes"), root.join("held")).unwrap();
            std::os::unix::fs::symlink(&outside, root.join("notes")).unwrap();
        }
        Ok(())
    });
    assert!(swapped.get(), "the swap was not reached");
    assert!(result.is_err(), "a replaced directory was exported");
}

#[test]
fn renaming_the_export_root_does_not_switch_the_directory_being_exported() {
    let fixture = Fixture::new("export-root-swap");
    let root = fixture.project();
    let held = fixture.root.join("held");
    let outside = fixture.root.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("note"), "outside content").unwrap();
    std::fs::write(root.join("note"), "checked content").unwrap();
    let swapped = Cell::new(false);
    let mut output = Vec::new();
    archive::write_dir_checked(&root, &mut output, &|_| true, &|_| None, &|relative, data| {
        if relative == Path::new("note") && data.is_empty() && !swapped.replace(true) {
            std::fs::rename(&root, &held).unwrap();
            std::os::unix::fs::symlink(&outside, &root).unwrap();
        }
        assert_ne!(data, b"outside content", "the export followed the replaced root");
        Ok(())
    }).unwrap();
    assert!(swapped.get(), "the swap was not reached");
    let entries = archive::read(&output[..]).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].data, b"checked content");
}

#[test]
fn an_ordinary_export_still_keeps_directories_and_file_content() {
    let fixture = Fixture::new("export-control");
    std::fs::create_dir_all(fixture.project().join("notes")).unwrap();
    std::fs::write(fixture.project().join("notes/note"), "checked content").unwrap();
    let mut output = Vec::new();
    archive::write_dir_checked(&fixture.project(), &mut output, &|_| true, &|_| None, &|_, _| Ok(())).unwrap();
    let entries = archive::read(&output[..]).unwrap();
    assert_eq!(entries.len(), 2);
    assert!(entries[0].is_dir);
    assert_eq!(entries[1].path, Path::new("notes/note"));
    assert_eq!(entries[1].data, b"checked content");
}
