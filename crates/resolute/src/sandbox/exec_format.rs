use std::collections::BTreeMap;
use std::ffi::{CString, OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::process::Command;

static NEXT_LAUNCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
std::thread_local! { static CURRENT_LAUNCH: std::cell::Cell<u64> = const { std::cell::Cell::new(0) }; }

fn default_path() -> OsString {
    "/usr/local/bin:/usr/bin:/bin".into()
}

struct CArray {
    _strings: Vec<CString>,
    addresses: Vec<usize>,
}

impl CArray {
    fn new(strings: Vec<CString>) -> Self {
        let mut addresses: Vec<_> = strings
            .iter()
            .map(|string| string.as_ptr() as usize)
            .collect();
        addresses.push(0);
        Self {
            _strings: strings,
            addresses,
        }
    }

    fn as_ptr(&self) -> *const *const libc::c_char {
        self.addresses.as_ptr().cast()
    }
}

struct Prepared {
    paths: Vec<CString>,
    search: bool,
    args: CArray,
    environment: CArray,
}

fn environment_of(command: &mut Command) -> BTreeMap<OsString, OsString> {
    let inherited: BTreeMap<_, _> = std::env::vars_os().collect();
    let declared: Vec<_> = command
        .get_envs()
        .map(|(key, value)| (key.to_os_string(), value.map(OsStr::to_os_string)))
        .collect();
    let mut probe = OsString::from("RESOLUTE_ENVIRONMENT_CLEAR_PROBE");
    while inherited.contains_key(&probe) || declared.iter().any(|(key, _)| key == &probe) {
        probe.push("_");
    }
    command.env_remove(&probe);
    let inherits = command
        .get_envs()
        .any(|(key, value)| key == probe.as_os_str() && value.is_none());
    let mut environment = if inherits { inherited } else { BTreeMap::new() };
    for (key, value) in declared {
        match value {
            Some(value) => {
                environment.insert(key, value);
            }
            None => {
                environment.remove(&key);
            }
        }
    }
    environment
}

impl Prepared {
    fn new(command: &mut Command) -> std::io::Result<Self> {
        let environment = environment_of(command);
        let program = command.get_program();
        if program.is_empty() {
            return Err(std::io::Error::from_raw_os_error(libc::ENOENT));
        }
        let search = !program.as_bytes().contains(&b'/');
        let paths = if search {
            let path = environment
                .get(OsStr::new("PATH"))
                .cloned()
                .unwrap_or_else(default_path);
            std::env::split_paths(&path)
                .map(|dir| CString::new(dir.join(program).as_os_str().as_bytes()))
                .collect::<Result<Vec<_>, _>>()?
        } else {
            vec![CString::new(program.as_bytes())?]
        };
        let args = CArray::new(
            std::iter::once(program)
                .chain(command.get_args())
                .map(|arg| CString::new(arg.as_bytes()))
                .collect::<Result<_, _>>()?,
        );
        let environment = CArray::new(
            environment
                .into_iter()
                .map(|(mut key, value)| {
                    key.push("=");
                    key.push(value);
                    CString::new(key.as_bytes())
                })
                .collect::<Result<_, _>>()?,
        );
        Ok(Self {
            paths,
            search,
            args,
            environment,
        })
    }

    fn exec(&self) -> std::io::Result<()> {
        let mut denied = false;
        for path in &self.paths {
            // SAFETY: all C strings and pointer arrays were allocated before fork and remain owned by self; execve is async-signal-safe.
            unsafe {
                libc::execve(path.as_ptr(), self.args.as_ptr(), self.environment.as_ptr());
            }
            let error = std::io::Error::last_os_error();
            if !self.search {
                return Err(error);
            }
            match error.raw_os_error() {
                Some(libc::EACCES) => denied = true,
                Some(
                    libc::ENOENT | libc::ENOTDIR | libc::ESTALE | libc::ENODEV | libc::ETIMEDOUT,
                ) => {}
                _ => return Err(error),
            }
        }
        Err(std::io::Error::from_raw_os_error(if denied {
            libc::EACCES
        } else {
            libc::ENOENT
        }))
    }
}

pub(crate) fn prepare(command: &mut Command) -> std::io::Result<()> {
    let prepared = Prepared::new(command)?;
    let launch = NEXT_LAUNCH.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    CURRENT_LAUNCH.with(|current| current.set(launch));
    // SAFETY: the initialized constant Cell has no destructor and is read without allocation or locks; execve uses prepared storage and only errno is read after it.
    unsafe {
        command.pre_exec(move || {
            if CURRENT_LAUNCH.with(|current| current.get()) != launch {
                return Ok(());
            }
            prepared.exec()
        });
    }
    Ok(())
}

pub(crate) fn refusal(command: &Command, error: std::io::Error) -> std::io::Error {
    if error.raw_os_error() == Some(libc::ENOEXEC) {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "Program `{}` has no `#!` line or has an invalid executable format. The operator must add a first line such as #!/bin/sh to a script, or replace the program with a valid executable.",
                command.get_program().to_string_lossy(),
            ),
        )
    } else {
        error
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn executable_format_path_search_uses_the_child_cwd_and_declared_path() {
        let root = crate::storage::scratch::root()
            .join(format!("format-path-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(root.join("bin")).unwrap();
        let program = root.join("bin/tool");
        std::fs::write(&program, "exit 0\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        for (program, path) in [("tool", "bin"), ("./bin/tool", "/unused")] {
            let mut command = Command::new(program);
            command.current_dir(&root).env_clear().env("PATH", path);
            prepare(&mut command).unwrap();
            let result = command.spawn();
            let error = match result {
                Err(error) => error,
                Ok(mut child) => {
                    let _ = child.wait();
                    panic!("a headerless program ran through an implicit shell");
                }
            };
            assert_eq!(error.raw_os_error(), Some(libc::ENOEXEC));
            assert!(refusal(&command, error).to_string().contains(program));
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn executable_format_keeps_native_binaries_and_explicit_script_interpreters() {
        let mut native = Command::new("/bin/true");
        prepare(&mut native).unwrap();
        assert!(native.status().unwrap().success());
        let mut script = Command::new("/bin/sh");
        script
            .args([
                "-c",
                "printf '%s:%s' \"$VALUE\" \"$1\"",
                "script",
                "argument",
            ])
            .env_clear()
            .env("VALUE", "environment");
        prepare(&mut script).unwrap();
        let output = script.output().unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"environment:argument");
    }

    #[test]
    fn executable_format_keeps_cleared_removed_and_changed_environments() {
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", "printf '%s:%s' \"${HOME+set}\" \"$VALUE\""])
            .env_clear()
            .env("VALUE", "first");
        prepare(&mut command).unwrap();
        assert_eq!(command.output().unwrap().stdout, b":first");
        command.env("HOME", "private").env("VALUE", "second");
        prepare(&mut command).unwrap();
        assert_eq!(command.output().unwrap().stdout, b"set:second");
        command.env_remove("HOME").env("VALUE", "third");
        prepare(&mut command).unwrap();
        assert_eq!(command.output().unwrap().stdout, b":third");
        let mut empty = Command::new("/usr/bin/env");
        empty.env_clear();
        prepare(&mut empty).unwrap();
        assert!(empty.output().unwrap().stdout.is_empty());
        let mut explicit_probe = Command::new("/usr/bin/env");
        explicit_probe
            .env_clear()
            .env("RESOLUTE_ENVIRONMENT_CLEAR_PROBE", "kept");
        prepare(&mut explicit_probe).unwrap();
        assert!(
            explicit_probe.output().unwrap().stdout == b"RESOLUTE_ENVIRONMENT_CLEAR_PROBE=kept\n",
            "the child environment did not preserve the explicit probe-name value exactly"
        );
        let mut inherited = Command::new("/bin/sh");
        inherited.args(["-c", "printf '%s' \"${HOME+set}\""]);
        let expected = if std::env::var_os("HOME").is_some() {
            b"set".as_slice()
        } else {
            b"".as_slice()
        };
        prepare(&mut inherited).unwrap();
        assert_eq!(inherited.output().unwrap().stdout, expected);
        inherited.env_remove("HOME");
        prepare(&mut inherited).unwrap();
        assert!(inherited.output().unwrap().stdout.is_empty());
    }

    #[test]
    fn executable_format_keeps_callbacks_added_before_a_reused_commands_next_launch() {
        let mut command = Command::new("/bin/true");
        prepare(&mut command).unwrap();
        assert!(command.status().unwrap().success());
        // SAFETY: the callback only returns a raw errno, without allocation or locks.
        unsafe {
            command.pre_exec(|| Err(std::io::Error::from_raw_os_error(libc::EACCES)));
        }
        prepare(&mut command).unwrap();
        assert_eq!(
            command.status().unwrap_err().raw_os_error(),
            Some(libc::EACCES)
        );
    }

    #[test]
    fn executable_format_path_search_preserves_permission_errors_and_skips_non_directories() {
        let root = crate::storage::scratch::root().join(format!(
            "format-permissions-{}",
            crate::session::live::new_id()
        ));
        std::fs::create_dir_all(root.join("bin")).unwrap();
        let program = root.join("bin/tool");
        std::fs::write(&program, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o600)).unwrap();
        let mut denied = Command::new("tool");
        denied.env_clear().env(
            "PATH",
            format!(
                "{}:{}",
                root.join("bin").display(),
                root.join("missing").display()
            ),
        );
        prepare(&mut denied).unwrap();
        assert_eq!(
            denied.status().unwrap_err().raw_os_error(),
            Some(libc::EACCES)
        );
        let not_a_directory = root.join("file");
        std::fs::write(&not_a_directory, "not a directory").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut found = Command::new("tool");
        found.env_clear().env(
            "PATH",
            format!(
                "{}:{}",
                not_a_directory.display(),
                root.join("bin").display()
            ),
        );
        prepare(&mut found).unwrap();
        assert!(found.status().unwrap().success());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn executable_format_does_not_replace_unrelated_spawn_errors() {
        let command = Command::new("tool");
        for code in [libc::ENOENT, libc::EACCES, libc::ENOMEM] {
            assert_eq!(
                refusal(&command, std::io::Error::from_raw_os_error(code)).raw_os_error(),
                Some(code)
            );
        }
        let error = refusal(&command, std::io::Error::from_raw_os_error(libc::ENOEXEC)).to_string();
        for phrase in [
            "tool",
            "no `#!` line",
            "operator",
            "add a first line such as #!/bin/sh",
        ] {
            assert!(error.contains(phrase), "{error}");
        }
    }
}
