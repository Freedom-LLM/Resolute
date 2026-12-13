#![allow(dead_code)]

use std::path::Path;

pub fn absent_or_try_read(path: &Path) -> Result<String, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(err) => Err(format!(
            "{} cannot be read, so nothing read out of it says what it does or does \
             not hold: {err}",
            path.display()
        )),
    }
}

pub fn absent_or_read(path: &Path) -> String {
    absent_or_try_read(path).unwrap_or_else(|why| panic!("{why}"))
}

pub fn must_read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|err| {
        panic!(
            "{} cannot be read, so nothing read out of it says what it does or does \
             not hold: {err}",
            path.display()
        )
    })
}

pub fn absent_or_read_bytes(path: &Path) -> Vec<u8> {
    match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(err) => panic!(
            "{} cannot be read, so nothing read out of it says what it does or does \
             not hold: {err}",
            path.display()
        ),
    }
}

pub fn must_read_bytes(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap_or_else(|err| {
        panic!(
            "{} cannot be read, so nothing read out of it says what it does or does \
             not hold: {err}",
            path.display()
        )
    })
}

pub fn unreadable_process(err: &std::io::Error) -> bool {
    matches!(
        err.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
    ) || err.raw_os_error() == Some(libc::ESRCH)
}

pub fn a_process_file(path: &Path) -> Option<Vec<u8>> {
    match std::fs::read(path) {
        Ok(bytes) => Some(bytes),
        Err(err) if unreadable_process(&err) => None,
        Err(err) => panic!(
            "{} cannot be read, so what that process is running is not known: {err}",
            path.display()
        ),
    }
}

pub fn must_read_text(path: &Path) -> Option<String> {
    String::from_utf8(must_read_bytes(path)).ok()
}

pub fn read_for_a_message(path: &Path) -> String {
    match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) => format!("<{} cannot be read: {err}>", path.display()),
    }
}

pub fn absent_or_list(dir: &Path) -> Vec<std::fs::DirEntry> {
    let listing = match std::fs::read_dir(dir) {
        Ok(listing) => listing,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(err) => panic!(
            "{} cannot be listed, so nothing found under it says what is or is not \
             there: {err}",
            dir.display()
        ),
    };
    listing
        .map(|entry| {
            entry.unwrap_or_else(|err| {
                panic!(
                    "an entry under {} cannot be read, so what is under it is not \
                     known: {err}",
                    dir.display()
                )
            })
        })
        .collect()
}
