use std::path::Path;

use crate::refusal::Refusal;

pub fn or_the_daemons(paths: &[&Path], daemons: Refusal) -> Refusal {
    paths.iter().find_map(|path| problem(path)).unwrap_or(daemons)
}

pub fn problem(path: &Path) -> Option<Refusal> {
    let bytes = match crate::storage::atomic::read_regular(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let dir = path.parent().filter(|dir| !dir.as_os_str().is_empty())?;
            return (dir.exists() && !writable(dir)).then(|| unwritable(dir));
        }
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
            return Some(Refusal::of_the_caller(format!(
                "{} cannot be read by the account the daemon runs as: {err}. Nothing was \
                 written. The file is yours: give that account read and write permission \
                 on it, then try again.",
                path.display()
            )));
        }
        Err(err) if path.is_dir() => {
            return Some(Refusal::of_the_caller(format!(
                "{} is a directory, and a file belongs at that path ({err}). Nothing was \
                 written. Move the directory away, then try again.",
                path.display()
            )));
        }
        Err(err) => {
            return Some(Refusal::of_the_daemon(format!(
                "{} could not be read: {err}. Nothing was written.",
                path.display()
            )));
        }
    };
    let text = String::from_utf8_lossy(&bytes);
    let unparsed = match path.extension().and_then(|ext| ext.to_str()) {
        Some("toml") => text.parse::<toml_edit::DocumentMut>().err().map(|err| {
            let at = err.span().map(|span| span.start).unwrap_or(0).min(text.len());
            let before = &text[..at];
            let line = before.matches('\n').count() + 1;
            let column = before.rsplit('\n').next().map_or(0, |held| held.chars().count()) + 1;
            (line, column, "TOML")
        }),
        Some("json") => serde_json::from_str::<serde_json::Value>(&text)
            .err()
            .map(|err| (err.line().max(1), err.column().max(1), "JSON")),
        _ => None,
    };
    if let Some((line, column, language)) = unparsed {
        let what = if language == "JSON" {
            format!("is not valid JSON: it does not parse at line {line}, column {column}")
        } else {
            format!("is not valid {language} at line {line}, column {column}")
        };
        return Some(Refusal::of_the_caller(format!(
            "{} {what}. Nothing was written, and what the line holds is not repeated \
             here, because a file like this can hold a credential. The file is yours: fix \
             or remove that line and try again{}.",
            path.display(),
            if language == "TOML" {
                "; `resolute config check` reads the whole file"
            } else {
                ""
            }
        )));
    }
    (!writable(path)).then(|| unwritable(path))
}

fn writable(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::CString::new(path.as_os_str().as_bytes())
        .is_ok_and(|named| unsafe { libc::access(named.as_ptr(), libc::W_OK) } == 0)
}

fn unwritable(path: &Path) -> Refusal {
    Refusal::of_the_caller(format!(
        "{} cannot be written by the account the daemon runs as. Nothing was written. It \
         is yours: give that account write permission on it, then try again.",
        path.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> std::path::PathBuf {
        let dir = crate::storage::scratch::root().join(format!(
            "operators-file-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_line_the_operator_broke_is_named_and_resolute_is_not_blamed() {
        let dir = scratch("toml");
        let config = dir.join("config.toml");
        std::fs::write(&config, "[model]\nid = \"m\"\nthis is = = not toml\n").unwrap();
        let refusal = problem(&config).expect("a file that does not parse was passed as fine");
        let told = refusal.told();
        assert!(refusal.is_the_callers_fault(), "{told}");
        assert!(
            told.contains("line 3, column 6") && told.contains(&config.display().to_string()),
            "the refusal does not name the file and the place in it: {told}"
        );
        assert!(!told.contains("not toml"), "the refusal repeats what the operator's file holds: {told}");
        assert!(!told.contains("fault on Resolute's side"), "{told}");
    }

    #[test]
    fn a_setting_written_into_a_broken_file_blames_the_file_and_names_the_line() {
        let dir = scratch("write");
        let config = dir.join("config.toml");
        std::fs::write(&config, "[operator]\nname = \"a\"\nhalf a line =\n").unwrap();
        let told = super::super::settings::write(&config, "operator.name", "b")
            .expect_err("a setting was written into a file that does not parse")
            .told();
        assert!(
            told.contains("line 3") && !told.contains("half a line") && !told.contains("fault on Resolute's side"),
            "the refusal for a file the operator broke does not point at the operator's line: {told}"
        );
    }

    #[test]
    fn a_file_that_parses_and_can_be_written_is_no_problem() {
        let dir = scratch("fine");
        let config = dir.join("config.toml");
        std::fs::write(&config, "[model]\nid = \"m\"\n").unwrap();
        assert_eq!(problem(&config), None);
        assert_eq!(problem(&dir.join("absent.toml")), None);
        let mail = dir.join("mail.json");
        std::fs::write(&mail, "{\"a\": 1,\n\"secret-looking\" 2}\n").unwrap();
        let told = problem(&mail).expect("broken JSON was passed as fine").told();
        assert!(told.contains("line 2") && !told.contains("secret-looking"), "{told}");
    }
}

#[cfg(test)]
mod regular_file_gate {
    use super::*;
    use crate::storage::atomic::regular_file_tests::check;

    #[test]
    fn operator_files_refuse_a_fifo() {
        check(b"{}", |path| problem(path).map_or(Ok(()), |why| Err(why.message().to_string())));
    }

}
