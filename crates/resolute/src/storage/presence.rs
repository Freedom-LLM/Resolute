use std::path::Path;

#[derive(Debug)]
pub enum Presence {
    Directory,
    File,
    Absent,
    Unexaminable(std::io::Error),
}

pub fn at(path: &Path) -> Presence {
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_dir() => Presence::Directory,
        Ok(_) => Presence::File,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Presence::Absent,
        Err(err) => Presence::Unexaminable(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> std::path::PathBuf {
        let root = crate::storage::scratch::root()
            .join(format!("resolute-presence-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the scratch directory is ours to make");
        root
    }

    #[test]
    fn a_directory_a_file_and_an_absence_are_told_apart() {
        let root = scratch("kinds");
        let file = root.join("a-file");
        std::fs::write(&file, "x").unwrap();

        assert!(matches!(at(&root), Presence::Directory));
        assert!(matches!(at(&file), Presence::File));
        assert!(matches!(at(&root.join("nothing")), Presence::Absent));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_dangling_symlink_is_absent_because_this_asks_about_the_target() {
        let root = scratch("symlink");
        let link = root.join("points-nowhere");
        std::os::unix::fs::symlink(root.join("never-existed"), &link)
            .expect("the symlink is ours to make");

        assert!(
            matches!(at(&link), Presence::Absent),
            "this answers `is there something usable here`, following the link to \
             its target. A caller that needs `is there an entry here` needs a \
             different question, and changing this one answers it wrongly for the \
             nine callers that want the target."
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_path_that_cannot_be_examined_is_not_reported_as_absent() {
        use std::os::unix::fs::PermissionsExt;
        let root = scratch("shut");
        let outer = root.join("outer");
        std::fs::create_dir_all(outer.join("inner")).unwrap();
        std::fs::set_permissions(&outer, std::fs::Permissions::from_mode(0o000)).unwrap();

        let verdict = at(&outer.join("inner"));
        let _ = std::fs::set_permissions(&outer, std::fs::Permissions::from_mode(0o700));
        let _ = std::fs::remove_dir_all(&root);

        match verdict {
            Presence::Unexaminable(err) => {
                assert_ne!(
                    err.kind(),
                    std::io::ErrorKind::NotFound,
                    "a permission failure was classified as an absence"
                );
            }
            other => panic!(
                "a path that could not be examined came back as {other:?}, which is \
                 the answer every caller of this then reports to its own caller"
            ),
        }
    }
}
