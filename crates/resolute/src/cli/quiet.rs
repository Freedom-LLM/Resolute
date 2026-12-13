use std::io::{Read, Seek, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

pub const QUIET_FORMS: &[&[&str]] = &[
    &["config", "set"],
    &["config", "unset"],
    &["cache", "clear"],
    &["hooks", "on"],
    &["hooks", "off"],
    &["mcp", "add"],
    &["mcp", "remove"],
    &["grants", "revoke"],
    &["kill"],
    &["end"],
    &["detach"],
];

pub fn quiet_reads(argv: &[&str]) -> bool {
    QUIET_FORMS
        .iter()
        .any(|form| argv.len() >= form.len() && argv[..form.len()] == **form)
}

pub fn quiet_forms_listed() -> String {
    let forms: Vec<String> = QUIET_FORMS
        .iter()
        .map(|form| format!("`{}`", form.join(" ")))
        .collect();
    forms.join(", ")
}

pub fn quiet_not_read(argv: &[&str]) -> String {
    let command = argv
        .iter()
        .take_while(|word| !word.starts_with('-'))
        .take(2)
        .copied()
        .collect::<Vec<_>>()
        .join(" ");
    super::Message::error(
        &format!("resolute {command}"),
        &format!(
            "`--quiet` leaves out what a command says when it has done what it was \
             asked, and everything `resolute {command}` prints is its answer"
        ),
        &format!(
            "`--quiet` is read by {}. Run `resolute {command}` without it.",
            quiet_forms_listed()
        ),
    )
}

pub struct HeldOutput {
    held: std::os::fd::RawFd,
    saved: OwnedFd,
    kept: std::fs::File,
}

pub fn hold_output() -> std::io::Result<HeldOutput> {
    hold_descriptor(1)
}

fn hold_descriptor(held: std::os::fd::RawFd) -> std::io::Result<HeldOutput> {
    let _ = std::io::stdout().flush();
    // SAFETY: a nul-terminated name and a flag; the descriptor returned is owned below.
    let raw = unsafe { libc::memfd_create(c"resolute-quiet".as_ptr(), libc::MFD_CLOEXEC) };
    if raw < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: the kernel has just returned this descriptor and nothing else holds it.
    let kept = unsafe { std::fs::File::from_raw_fd(raw) };
    // SAFETY: the caller hands over a descriptor that stays open while it is held.
    let saved = unsafe { libc::fcntl(held, libc::F_DUPFD_CLOEXEC, 0) };
    if saved < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: the kernel has just returned this descriptor and nothing else holds it.
    let saved = unsafe { OwnedFd::from_raw_fd(saved) };
    // SAFETY: both descriptors are open and owned by this function.
    if unsafe { libc::dup2(kept.as_raw_fd(), held) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(HeldOutput { held, saved, kept })
}

impl HeldOutput {
    pub fn restore_output(mut self, succeeded: bool) -> Option<String> {
        let _ = std::io::stdout().flush();
        // SAFETY: `saved` is an open descriptor this value owns, and `held` is still open.
        unsafe { libc::dup2(self.saved.as_raw_fd(), self.held) };
        if succeeded {
            return None;
        }
        let mut said = String::new();
        let _ = self.kept.seek(std::io::SeekFrom::Start(0));
        let _ = self.kept.read_to_string(&mut said);
        Some(said)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quiet_form_is_matched_by_its_leading_words_only() {
        assert!(quiet_reads(&["config", "set", "a.b", "1"]));
        assert!(quiet_reads(&["kill", "s_1"]));
        assert!(!quiet_reads(&["config", "show"]));
        assert!(!quiet_reads(&["config"]));
        assert!(!quiet_reads(&["sessions"]));
    }

    #[test]
    fn a_child_started_while_output_is_held_does_not_inherit_the_real_output() {
        let path = crate::storage::scratch::root().join(format!(
            "resolute-quiet-inherit-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let target = std::fs::File::create(&path).unwrap();
        let open_in_a_child = || {
            let listed = std::process::Command::new("/bin/sh")
                .args(["-c", "for f in /proc/self/fd/*; do readlink \"$f\"; done"])
                .stdin(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .output()
                .unwrap();
            String::from_utf8_lossy(&listed.stdout).lines().any(|line| std::path::Path::new(line) == path)
        };

        let leaked = unsafe { libc::dup(target.as_raw_fd()) };
        assert!(open_in_a_child(), "the control failed: a descriptor left open across exec was not seen");
        unsafe { libc::close(leaked) };
        assert!(!open_in_a_child(), "the control failed: the file is seen with nothing left open");

        let held = hold_descriptor(target.as_raw_fd()).expect("the descriptor could not be held");
        let inherited = open_in_a_child();
        let _ = held.restore_output(true);
        let _ = std::fs::remove_file(&path);
        assert!(
            !inherited,
            "a process started while output was held inherited the real output, and holds it open after resolute exits"
        );
    }

    #[test]
    fn held_output_is_dropped_on_success_and_given_back_on_failure() {
        let path = crate::storage::scratch::root().join(format!(
            "resolute-quiet-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let mut target = std::fs::File::create(&path).unwrap();

        let held = hold_descriptor(target.as_raw_fd()).expect("the descriptor could not be held");
        target.write_all(b"kept back\n").unwrap();
        assert_eq!(held.restore_output(false).as_deref(), Some("kept back\n"));

        let held = hold_descriptor(target.as_raw_fd()).expect("the descriptor could not be held");
        target.write_all(b"dropped\n").unwrap();
        assert_eq!(held.restore_output(true), None);

        target.write_all(b"after\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "after\n");
        let _ = std::fs::remove_file(&path);
    }
}
