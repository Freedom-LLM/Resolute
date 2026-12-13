use std::io;

use super::prompt::Prompt;

pub fn isolation_doctor_line(namespaces: bool, landlock: u32) -> &'static str {
    if namespaces {
        "Namespace isolation is active."
    } else {
        crate::sandbox::landlock::isolation_notice(landlock)
    }
}

pub fn changeable_without_root(binary: &std::path::Path) -> Option<std::path::PathBuf> {
    use std::os::unix::fs::MetadataExt;
    binary
        .ancestors()
        .find(|held| match std::fs::metadata(held) {
            Ok(meta) => meta.uid() != 0 || meta.mode() & 0o022 != 0,
            Err(_) => true,
        })
        .map(std::path::Path::to_path_buf)
}

pub fn offer_namespace_profile(p: &mut dyn Prompt) -> io::Result<()> {
    if crate::sandbox::spawn::Sandbox::available() {
        return Ok(());
    }
    p.say(isolation_doctor_line(false, crate::sandbox::landlock::abi()));
    offer_where_a_profile_helps(
        p,
        crate::sandbox::spawn::apparmor_restricts_user_namespaces(),
        crate::sandbox::spawn::unavailable_reason().unwrap_or("this host refuses them"),
        || std::env::current_exe()?.canonicalize(),
    )
}

fn no_profile_helps(why: &str) -> String {
    format!("AppArmor profile: not offered ({why}). Fix: the host administrator allows unprivileged user namespaces. Status: resolute doctor")
}

fn only_a_root_owned_binary(weak: &std::path::Path, binary: &std::path::Path) -> String {
    format!(
        "AppArmor profile: not offered. It is installed only for a root-owned binary, and {} is writable without root, so a profile for {} would cover any program put there. Fix: install the .deb or .rpm, which puts Resolute in /usr/bin, then run resolute setup again; or use the manual alternative above (sysctl).",
        weak.display(),
        binary.display()
    )
}

fn offer_where_a_profile_helps(p: &mut dyn Prompt, restricted_by_apparmor: bool, why: &str, binary: impl FnOnce() -> io::Result<std::path::PathBuf>) -> io::Result<()> {
    if !restricted_by_apparmor {
        p.say(&no_profile_helps(why));
        return Ok(());
    }
    p.say(crate::sandbox::spawn::APPARMOR_REPAIR);
    let binary = binary()?;
    if let Some(weak) = changeable_without_root(&binary) {
        p.say(&only_a_root_owned_binary(&weak, &binary));
        return Ok(());
    }
    let accepted = match p.confirm("Enable stronger isolation with a narrow AppArmor profile for this binary (runs sudo sh to install /etc/apparmor.d/resolute and load it with apparmor_parser -r; permits user namespaces for this binary only)?", false) {
        Ok(accepted) => accepted,
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => false,
        Err(error) => return Err(error),
    };
    if !accepted {
        p.say("AppArmor profile: declined. Landlock stays active where supported.");
        return Ok(());
    }
    let binary = binary.to_str().ok_or_else(|| io::Error::other("AppArmor profile: not installed; the binary path is not UTF-8. Fix: install Resolute at a UTF-8 path and run resolute setup again."))?;
    if binary.contains(['\n', '\r']) {
        return Err(io::Error::other("AppArmor profile: not installed; the binary path holds a line break. Fix: install Resolute at a path without one and run resolute setup again."));
    }
    let quoted = binary.replace('\\', "\\\\").replace('"', "\\\"");
    let profile = include_str!("../../packaging/apparmor/resolute").replace("/usr/bin/resolute", &format!("\"{quoted}\""));
    let mut script = String::from("set -eu\n");
    script.push_str(include_str!("../../packaging/apparmor/manage.sh"));
    script.push_str("\ntemporary=$(mktemp)\ntrap 'rm -f \"$temporary\"' EXIT HUP INT TERM\ncat > \"$temporary\"\nresolute_profile_install \"$temporary\"\n");
    use std::io::Write;
    let mut child = std::process::Command::new("sudo").args(["sh", "-c", &script])
        .stdin(std::process::Stdio::piped()).spawn().map_err(|error| io::Error::other(format!("AppArmor profile: install could not start: {error}. Landlock stays active where supported. Fix: install sudo and run resolute setup again, or have the administrator install /etc/apparmor.d/resolute.")))?;
    child.stdin.take().ok_or_else(|| io::Error::other("AppArmor profile: the installer opened no input pipe. Fix: run resolute setup again."))?.write_all(profile.as_bytes())?;
    if child.wait()?.success() {
        p.say("AppArmor profile: installed. After a daemon restart, check: resolute doctor");
    } else {
        p.say("AppArmor profile: install failed. Landlock stays active where supported. Fix: the administrator installs AppArmor with userns support, then run resolute setup again.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    const PROFILE_QUESTION: &str = "Enable stronger isolation with a narrow AppArmor profile";

    fn root_owned() -> std::path::PathBuf {
        std::path::Path::new("/usr/bin/env").canonicalize().unwrap()
    }

    #[test]
    fn a_binary_that_cannot_be_found_stops_only_a_host_that_would_offer_the_profile() {
        let gone = || -> std::io::Result<std::path::PathBuf> { Err(std::io::Error::new(std::io::ErrorKind::NotFound, "the running binary was replaced")) };
        let mut quiet = crate::setup::prompt::Scripted::new(&[]);
        super::offer_where_a_profile_helps(&mut quiet, false, "the kernel has no unprivileged user namespaces", gone)
            .expect("a host that offers no profile stopped setup over a binary it never needed to find");
        assert!(quiet.output().contains("AppArmor profile: not offered"), "{}", quiet.output());
        let mut offered = crate::setup::prompt::Scripted::new(&[]);
        assert!(
            super::offer_where_a_profile_helps(&mut offered, true, "AppArmor restriction", gone).is_err(),
            "the control failed: a host that would offer the profile went on without the binary it is for"
        );
    }

    #[test]
    fn a_binary_the_operator_can_replace_is_not_asked_about_a_profile_it_cannot_have() {
        let here = std::env::current_exe().unwrap().canonicalize().unwrap();
        let mut prompt = crate::setup::prompt::Scripted::new(&[]);
        super::offer_where_a_profile_helps(&mut prompt, true, "AppArmor restriction", || Ok(here)).unwrap();
        let said = prompt.output();
        assert!(!said.contains(PROFILE_QUESTION), "the profile was offered for a binary it is never installed for: {said}");
        assert!(said.contains("AppArmor profile: not offered") && said.contains(".deb or .rpm") && said.contains("sysctl"), "{said}");
        assert!(!said.contains("packaged copy in /usr/bin"), "{said}");
    }

    #[test]
    fn an_apparmor_restriction_is_named_with_the_exact_fix_and_its_effect() {
        let mut prompt = crate::setup::prompt::Scripted::new(&["n"]);
        super::offer_where_a_profile_helps(&mut prompt, true, "AppArmor restriction", || Ok(root_owned())).unwrap();
        let said = prompt.output();
        assert!(said.contains("kernel.apparmor_restrict_unprivileged_userns=1"), "{said}");
        assert!(said.contains("sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0"), "{said}");
        assert!(said.contains("all unprivileged programs") && said.contains("until reboot"), "{said}");
        let mut control = crate::setup::prompt::Scripted::new(&[]);
        super::offer_where_a_profile_helps(&mut control, false, "kernel refuses namespaces", || Ok(root_owned())).unwrap();
        assert!(!control.output().contains("sudo sysctl"));
    }

    #[test]
    fn a_host_whose_kernel_refuses_namespaces_is_not_offered_a_profile_that_cannot_help() {
        let mut declined = crate::setup::prompt::Scripted::new(&["n"]);
        super::offer_where_a_profile_helps(&mut declined, true, "AppArmor restricts unprivileged user namespaces on this host", || Ok(root_owned()))
            .expect("the offer runs");
        assert!(
            declined.output().contains(PROFILE_QUESTION),
            "the control failed: a host AppArmor restricts was not offered the profile: {}",
            declined.output()
        );
        let mut asked_nothing = crate::setup::prompt::Scripted::new(&[]);
        super::offer_where_a_profile_helps(&mut asked_nothing, false, "the kernel has no unprivileged user namespaces", || Ok(root_owned()))
            .expect("the offer runs");
        let said = asked_nothing.output();
        assert!(
            !said.contains(PROFILE_QUESTION),
            "a host whose kernel refuses user namespaces was offered an AppArmor profile, which cannot give them: {said}"
        );
        assert!(
            said.contains("the kernel has no unprivileged user namespaces") && said.contains("administrator"),
            "the operator was not told why no profile is offered, or who can change it: {said}"
        );
    }

    #[test]
    fn a_binary_the_operator_can_replace_is_not_given_the_profile() {
        let here = std::env::current_exe().unwrap().canonicalize().unwrap();
        assert!(
            super::changeable_without_root(&here).is_some(),
            "a binary in a build directory the operator owns was found safe to attach the profile to: {}",
            here.display()
        );
        let system = std::path::Path::new("/usr/bin/env").canonicalize().unwrap();
        assert_eq!(
            super::changeable_without_root(&system),
            None,
            "the control failed: a root-owned system binary was read as changeable"
        );
    }
}
