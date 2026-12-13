use std::io;
use std::path::Path;

pub fn with_its_repair(path: &Path, err: io::Error) -> io::Error {
    if err.raw_os_error().is_none() {
        return err;
    }
    io::Error::new(err.kind(), format!("{} could not be used ({err}). The owner handles this repair: {} The manual explains file repair under \"When a shared file cannot be written\".", path.display(), repair(path, &err)))
}

fn repair(path: &Path, err: &io::Error) -> String {
    match err.raw_os_error() {
        Some(libc::EEXIST | libc::ENOTDIR) => format!(
            "Something that is not a directory stands at {} or a folder above it: move it aside and run the command again, and the directory is made then.",
            path.display()
        ),
        Some(libc::EISDIR) => format!(
            "A directory stands at {} where a file belongs: move it aside and run the command again.",
            path.display()
        ),
        Some(libc::EACCES | libc::EPERM) => "This account may not write there. Give it ownership of the folder; a command once run with sudo can leave folders owned by root.".to_string(),
        Some(libc::EROFS) => "The disk holding it is mounted read-only.".to_string(),
        Some(libc::ENOSPC | libc::EDQUOT) => "The disk holding it is full: free space on it and run the command again.".to_string(),
        Some(libc::ENAMETOOLONG) => "The path is too long for the filesystem: choose a shorter data home.".to_string(),
        _ => "Check that the disk is mounted and the folder is writable by this account, then run the command again.".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bare_operating_system_error_is_given_its_path_and_what_to_do() {
        let in_the_way = with_its_repair(Path::new("/data/agents"), io::Error::from_raw_os_error(libc::EEXIST));
        assert_eq!(in_the_way.kind(), io::ErrorKind::AlreadyExists, "the kind was lost: {in_the_way}");
        let said = in_the_way.to_string();
        assert!(said.contains("/data/agents") && said.contains("move it aside"), "{said}");
        for (errno, repair) in [(libc::ENOTDIR, "move it aside"), (libc::EISDIR, "where a file belongs"), (libc::EACCES, "Give it ownership"), (libc::EROFS, "read-only"), (libc::ENOSPC, "free space"), (libc::EIO, "Check that the disk")] {
            let said = with_its_repair(Path::new("/data/x"), io::Error::from_raw_os_error(errno)).to_string();
            assert!(said.contains(repair), "errno {errno}: {said}");
        }
    }

    #[test]
    fn an_error_that_already_says_what_to_do_is_left_as_it_is() {
        let said = io::Error::other("Tool recovery refused: the operator restores the directory.");
        let kept = with_its_repair(Path::new("/data/x"), said).to_string();
        assert_eq!(kept, "Tool recovery refused: the operator restores the directory.");
    }
}

thread_local! {
    static TOOL_REFUSAL: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

pub(crate) struct ToolRefusals {
    previous: Option<bool>,
    same_thread: std::marker::PhantomData<std::rc::Rc<()>>,
}

impl ToolRefusals {
    pub(crate) fn collect() -> Self {
        Self { previous: TOOL_REFUSAL.with(|held| held.replace(Some(false))), same_thread: std::marker::PhantomData }
    }

    pub(crate) fn was_refused(&self) -> bool {
        TOOL_REFUSAL.with(|held| held.get() == Some(true))
    }
}

impl Drop for ToolRefusals {
    fn drop(&mut self) {
        TOOL_REFUSAL.with(|held| held.set(self.previous));
    }
}

pub(crate) fn refuse<T>(error: T) -> T {
    TOOL_REFUSAL.with(|held| {
        if held.get().is_some() { held.set(Some(true)); }
    });
    error
}

#[cfg(test)]
mod refusal_tests {
    use super::*;

    #[test]
    fn source_marks_are_call_local_nested_thread_local_and_unwind_safe() {
        refuse(());
        let outer = ToolRefusals::collect();
        assert!(!outer.was_refused());
        {
            let inner = ToolRefusals::collect();
            refuse(());
            assert!(inner.was_refused());
        }
        assert!(!outer.was_refused());
        assert!(std::panic::catch_unwind(|| {
            let _inner = ToolRefusals::collect();
            refuse(());
            panic!("leave the native call");
        }).is_err());
        assert!(!outer.was_refused());
        refuse(());
        std::thread::spawn(|| {
            let parallel = ToolRefusals::collect();
            assert!(!parallel.was_refused());
        }).join().unwrap();
        assert!(outer.was_refused());
        drop(outer);
        let next = ToolRefusals::collect();
        assert!(!next.was_refused());
    }
}
