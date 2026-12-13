use std::path::PathBuf;

pub(crate) fn current_home() -> Result<PathBuf, String> {
    if let Some(home) = std::env::var_os("HOME").filter(|home| !home.is_empty()) {
        return Ok(PathBuf::from(home));
    }
    // SAFETY: getuid takes no arguments and returns the real user id.
    home_of(unsafe { libc::getuid() })
}

pub(crate) fn home_of(uid: u32) -> Result<PathBuf, String> {
    home_from(uid, &passwd_home, &getent_record)
}

fn home_from(
    uid: u32,
    passwd: &dyn Fn(u32) -> Option<PathBuf>,
    getent: &dyn Fn(u32) -> Option<Vec<u8>>,
) -> Result<PathBuf, String> {
    passwd(uid).filter(|home| home.is_absolute()).or_else(|| getent(uid).and_then(|record| home_in_record(uid, &record))).ok_or_else(|| format!("The account with user id {uid} has no absolute home directory from the password database or /usr/bin/getent or /bin/getent. Nothing was changed. The operator sets HOME to that account's absolute home, names RESOLUTE_HOME explicitly, or repairs the account lookup and getent installation."))
}

fn home_in_record(uid: u32, record: &[u8]) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let record = record.strip_suffix(b"\n").unwrap_or(record);
    if record.iter().any(|byte| matches!(*byte, 0 | b'\n' | b'\r')) {
        return None;
    }
    let fields: Vec<&[u8]> = record.split(|byte| *byte == b':').collect();
    if fields.len() != 7 || fields[2] != uid.to_string().as_bytes() {
        return None;
    }
    let home = PathBuf::from(std::ffi::OsStr::from_bytes(fields[5]));
    home.is_absolute().then_some(home)
}

fn getent_record(uid: u32) -> Option<Vec<u8>> {
    getent_record_from(uid, &|program, uid| {
        let output = std::process::Command::new(program)
            .args(["passwd", &uid.to_string()])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        output.status.success().then_some(output.stdout)
    })
}

fn getent_record_from(
    uid: u32,
    run: &dyn Fn(&std::path::Path, u32) -> Option<Vec<u8>>,
) -> Option<Vec<u8>> {
    ["/usr/bin/getent", "/bin/getent"]
        .into_iter()
        .find_map(|program| {
            let record = run(std::path::Path::new(program), uid)?;
            home_in_record(uid, &record).map(|_| record)
        })
}

fn passwd_home(uid: u32) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let mut buffer: Vec<libc::c_char> = vec![0; 1 << 16];
    // SAFETY: passwd holds only integers and pointers, so all zero bytes are a valid value for getpwuid_r to fill.
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: every pointer names live memory of the length given, and getpwuid_r writes only into them.
    let status = unsafe {
        libc::getpwuid_r(
            uid,
            &mut entry,
            buffer.as_mut_ptr(),
            buffer.len(),
            &mut found,
        )
    };
    if status != 0 || found.is_null() || entry.pw_dir.is_null() {
        return None;
    }
    // SAFETY: getpwuid_r succeeded, so pw_dir points at a NUL-terminated string inside the buffer, which is still alive.
    let dir = unsafe { std::ffi::CStr::from_ptr(entry.pw_dir) };
    let dir = PathBuf::from(std::ffi::OsStr::from_bytes(dir.to_bytes()));
    dir.is_absolute().then_some(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_lookup_refuses_missing_relative_mismatched_or_multiple_records() {
        for record in [
            b"".as_slice(),
            b"remote:x:4242:4242::relative:/bin/sh\n",
            b"remote:x:7:4242::/home/other:/bin/sh\n",
            b"remote:x:4242:4242::/home/remote:/bin/sh\nextra:x:4242:4242::/home/extra:/bin/sh\n",
            b"remote:x:4242:4242::/home/bad\0:/bin/sh\n",
            b"remote:x:4242:4242:::/bin/sh\n",
        ] {
            let refused = home_from(4242, &|_| None, &|_| Some(record.to_vec())).unwrap_err();
            assert!(
                refused.contains("The operator")
                    && refused.contains("RESOLUTE_HOME")
                    && refused.contains("getent"),
                "{refused}"
            );
        }
        assert!(home_from(4242, &|_| None, &|_| None).is_err());
        assert!(home_from(4242, &|_| Some(PathBuf::from("relative")), &|_| None).is_err());
    }

    #[test]
    fn account_lookup_uses_only_the_absolute_system_programs_and_checks_their_record() {
        let called = std::cell::RefCell::new(Vec::new());
        let found = getent_record_from(4242, &|program, uid| {
            called.borrow_mut().push(program.to_path_buf());
            assert_eq!(uid, 4242);
            Some(match program.to_str().unwrap() {
                "/usr/bin/getent" => b"remote:x:7:7::/home/wrong:/bin/sh\n".to_vec(),
                "/bin/getent" => b"remote:x:4242:4242::/home/remote:/bin/sh\n".to_vec(),
                other => panic!("unexpected executable {other}"),
            })
        });
        assert_eq!(
            found.and_then(|record| home_in_record(4242, &record)),
            Some(PathBuf::from("/home/remote"))
        );
        assert_eq!(
            *called.borrow(),
            vec![
                PathBuf::from("/usr/bin/getent"),
                PathBuf::from("/bin/getent")
            ]
        );
        assert!(getent_record_from(4242, &|_, _| None).is_none());
    }

    #[test]
    fn a_nonlocal_account_home_selects_the_sudo_installation() {
        let lookup = |uid| {
            home_from(uid, &|_| None, &|_| {
                Some(b"remote:x:4242:4242::/home/remote:/bin/sh\n".to_vec())
            })
            .ok()
        };
        let selected = crate::setup::credentials::the_installation_a_root_reset_means(
            0,
            None,
            None,
            Some(std::ffi::OsStr::new("4242")),
            &lookup,
            "resolute",
        );
        assert_eq!(selected, Ok(Some(PathBuf::from("/home/remote/.resolute"))));
    }

    #[test]
    fn account_lookup_preserves_home_directory_bytes() {
        use std::os::unix::ffi::OsStrExt;
        let home = home_in_record(4242, b"remote:x:4242:4242::/home/\xff:/bin/sh\n").unwrap();
        assert_eq!(home.as_os_str().as_bytes(), b"/home/\xff");
    }

    #[test]
    fn an_account_absent_from_passwd_uses_the_system_account_lookup() {
        let control = home_from(4242, &|_| Some(PathBuf::from("/home/local")), &|_| {
            panic!("a known account reached getent")
        });
        assert_eq!(control, Ok(PathBuf::from("/home/local")));
        let looked_up = std::cell::Cell::new(None);
        let home = home_from(4242, &|_| None, &|uid| {
            looked_up.set(Some(uid));
            Some(b"remote:x:4242:4242::/home/remote:/bin/sh\n".to_vec())
        });
        assert_eq!(
            home,
            Ok(PathBuf::from("/home/remote")),
            "an account outside the local passwd database lost its home"
        );
        assert_eq!(looked_up.get(), Some(4242));
    }
}
