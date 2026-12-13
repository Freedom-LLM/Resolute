use std::io;

use super::prompt::Prompt;
use crate::storage::Layout;

pub const ASKED_FOR: &str = "User password (12+ characters; for owner-only actions and lifting a lockdown).";

pub fn the_password_step_skipped() -> String {
    format!("The user password was not changed. The operator can reset it on Linux with: {}", crate::daemon::credentials::reset_command())
}

pub fn the_installation_a_root_reset_means(
    euid: u32,
    resolute_home: Option<&std::ffi::OsStr>,
    data_root: Option<&std::path::Path>,
    sudo_uid: Option<&std::ffi::OsStr>,
    home_of: &dyn Fn(u32) -> Option<std::path::PathBuf>,
    program: &str,
) -> Result<Option<std::path::PathBuf>, String> {
    if euid != 0 || resolute_home.is_some_and(|named| !named.is_empty()) || data_root.is_some_and(|root| !root.as_os_str().is_empty()) {
        return Ok(None);
    }
    let Some(sudo_uid) = sudo_uid.filter(|held| !held.is_empty()) else {
        return Ok(None);
    };
    let named = |why: String| format!("{why} Nothing was changed. The operator names the installation: `sudo RESOLUTE_HOME=<its data home, e.g. /home/<you>/.resolute> {program} setup credentials`.");
    let uid = sudo_uid
        .to_str()
        .and_then(|text| text.trim().parse::<u32>().ok())
        .ok_or_else(|| named(format!("SUDO_UID `{}` is not a user id, so the installation to reset is not known.", sudo_uid.to_string_lossy())))?;
    if uid == 0 {
        return Ok(None);
    }
    let home = home_of(uid).ok_or_else(|| named(format!("The account with user id {uid} that ran sudo has no absolute home directory from the password database or /usr/bin/getent or /bin/getent, so the installation to reset is not known. The operator repairs the account lookup and getent installation, or names the installation explicitly.")))?;
    Ok(Some(home.join(".resolute")))
}

pub(crate) fn the_home_of(uid: u32) -> Option<std::path::PathBuf> {
    crate::storage::account::home_of(uid).ok()
}

pub fn the_installation_root_resets() -> Result<Option<std::path::PathBuf>, String> {
    let program = crate::daemon::credentials::this_program();
    let found = the_installation_a_root_reset_means(
        // SAFETY: geteuid takes no arguments and returns the effective user id.
        unsafe { libc::geteuid() },
        std::env::var_os("RESOLUTE_HOME").as_deref(),
        crate::config::load::system_data_root().as_deref(),
        std::env::var_os("SUDO_UID").as_deref(),
        &the_home_of,
        &program,
    )?;
    match found {
        Some(root) if !root.is_dir() => Err(format!("{} is not a directory, so the account that ran sudo has no installation there. Nothing was changed. The operator names the installation: `sudo RESOLUTE_HOME=<its data home> {program} setup credentials`.", root.display())),
        found => Ok(found),
    }
}

pub fn run(p: &mut dyn Prompt, layout: &Layout, may_skip: bool) -> io::Result<bool> {
    run_with_privilege(p, layout, may_skip, is_root())
}

fn run_with_privilege(p: &mut dyn Prompt, layout: &Layout, may_skip: bool, privileged: bool) -> io::Result<bool> {
    let home = layout.root();
    let _owner = FilesystemOwner::for_reset(home)?;
    p.say("");
    p.say(ASKED_FOR);
    let existing = match std::fs::symlink_metadata(home.join("admin_password.json")) {
        Ok(_) => true,
        Err(why) if why.kind() == io::ErrorKind::NotFound => false,
        Err(why) => return Err(why),
    };
    let mut earlier = None;
    if existing
        && !privileged {
            let current = match p.input("Current user password", true) {
                Ok(value) => value,
                Err(why) if why.kind() == io::ErrorKind::UnexpectedEof => {
                    return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("Password unchanged. The operator must enter the current password; a forgotten password requires `{}`.", crate::daemon::credentials::reset_command())));
                }
                Err(why) => return Err(why),
            };
            if let Err(why) = crate::daemon::credentials::check_sign_in_password(home, &current, "Linux password change") {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("Password unchanged. {why} A forgotten password requires `{}`.", crate::daemon::credentials::reset_command())));
            }
            earlier = Some(current);
        }
    let root_key_answer = if privileged && crate::projects::person::person_key_store_is_present(home).map_err(io::Error::other)? {
        p.say("An existing Projects person key needs its earlier password to follow this reset. The operator can enter it below. Leaving it blank keeps the sealed key but resets sign-in only; replacing that key would create a new identity that needs fresh project invites.");
        Some(p.input("Earlier password for the Projects person key (Enter if unavailable)", true).map_err(|why| io::Error::new(why.kind(), format!("The Projects key password could not be read ({why}), so the user password was not changed. The operator repeats this Linux password reset and supplies the key password, or presses Enter if it is unavailable.")))?)
    } else { None };
    for _ in 0..3 {
        let first = match p.input(
            if may_skip { "User password (Enter to skip)" } else { "User password" },
            true,
        ) {
            Ok(typed) => typed,
            Err(why) if why.kind() == io::ErrorKind::UnexpectedEof => {
                p.say(&the_password_step_skipped());
                return Ok(false);
            }
            Err(why) => return Err(why),
        };
        if first.trim().is_empty() && may_skip {
            p.say(&the_password_step_skipped());
            return Ok(false);
        }
        if let Some(why) = crate::daemon::credentials::too_weak(&first) {
            p.say(&why);
            continue;
        }
        let again = match p.input("Repeat password", true) {
            Ok(again) => again,
            Err(why) if why.kind() == io::ErrorKind::UnexpectedEof => {
                p.say(&the_password_step_skipped());
                return Ok(false);
            }
            Err(why) => return Err(why),
        };
        if again != first {
            p.say("Passwords did not match.");
            continue;
        }
        let person_key = match earlier.as_deref() {
            Some(earlier) => crate::projects::person::with_the_person_key_rewrapped(home, earlier, &first, || crate::daemon::credentials::set_the_password_if_current(home, earlier, &first)),
            None => {
                let set = || if existing {
                    crate::daemon::credentials::set_the_password(home, &first)
                } else if privileged {
                    crate::daemon::credentials::set_initial_password_for_root_reset(home, &first)
                } else {
                    crate::daemon::credentials::set_initial_password(home, &first)
                };
                if privileged {
                    let key = match root_key_answer.as_deref() {
                        None => crate::projects::person::RootResetKey::Absent,
                        Some("") => crate::projects::person::RootResetKey::Unavailable,
                        Some(earlier) => crate::projects::person::RootResetKey::Password(earlier),
                    };
                    crate::projects::person::with_the_person_key_for_root_reset(home, key, &first, set)
                } else {
                    set().map(|()| crate::projects::person::keep_the_person_key_after_the_password_is_set(home, &first).unwrap_or_else(|why| why))
                }
            }
        }
        .map_err(io::Error::other)?;
        if privileged || !existing {
            crate::daemon::credentials::reset_sign_in_hold(home).map_err(io::Error::other)?;
            p.say("User password set. Dashboard sign-in is unlocked.");
        } else {
            p.say("User password set. A page or device held after wrong passwords stays held until its countdown ends or the Linux reset clears it.");
        }
        p.say(&person_key);
        return Ok(true);
    }
    p.say(&the_password_step_skipped());
    Ok(false)
}

struct FilesystemOwner { uid: u32, gid: u32 }

impl FilesystemOwner {
    fn for_reset(home: &std::path::Path) -> io::Result<Option<Self>> {
        use std::os::unix::fs::MetadataExt;
        if !is_root() { return Ok(None); }
        let metadata = match crate::storage::atomic::open_regular_file(&home.join("admin_password.json"), true) {
            Ok(file) => file.metadata()?,
            Err(why) if why.kind() == io::ErrorKind::NotFound => std::fs::symlink_metadata(home)?,
            Err(why) => return Err(why),
        };
        let (uid, gid) = (metadata.uid(), metadata.gid());
        let ran_sudo = std::env::var_os("SUDO_UID").and_then(|held| held.to_str().and_then(|text| text.trim().parse::<u32>().ok()));
        if let Some(why) = a_root_owned_installation_of_another_account(uid, ran_sudo, home, &the_home_of) { return Err(io::Error::new(io::ErrorKind::PermissionDenied, why)); }
        // SAFETY: filesystem IDs affect only this thread, and root may select the data owner's IDs.
        let owner = unsafe { Self { gid: libc::setfsgid(gid) as u32, uid: libc::setfsuid(uid) as u32 } };
        // SAFETY: the invalid ID only queries the current filesystem IDs.
        let changed = unsafe { libc::setfsuid(u32::MAX) as u32 == uid && libc::setfsgid(u32::MAX) as u32 == gid };
        if !changed {
            drop(owner);
            return Err(io::Error::other("Password unchanged: root could not select the data owner's filesystem identity. The Linux administrator must repair the data directory ownership before retrying."));
        }
        Ok(Some(owner))
    }
}

fn a_root_owned_installation_of_another_account(owner: u32, ran_sudo: Option<u32>, home: &std::path::Path, home_of: &dyn Fn(u32) -> Option<std::path::PathBuf>) -> Option<String> {
    let account = ran_sudo.filter(|account| owner == 0 && *account != 0)?;
    let account_home = home_of(account).filter(|path| path.is_absolute() && path.parent().is_some())?;
    let inside = home.starts_with(&account_home) || std::fs::canonicalize(home).ok().zip(std::fs::canonicalize(&account_home).ok()).is_some_and(|(home, account_home)| home.starts_with(account_home));
    if !inside { return None; }
    Some(format!("Password unchanged: {} is owned by root, but it lies in the home directory of the account with user id {account} that ran sudo, so a reset written as root would leave files that account's Resolute cannot read. The Linux administrator gives the data back to that account with `sudo chown -R {account}: {}` and then repeats the reset.", home.display(), crate::daemon::credentials::as_a_shell_word(&home.to_string_lossy())))
}

impl Drop for FilesystemOwner {
    fn drop(&mut self) {
        // SAFETY: this restores the thread's filesystem IDs saved before the reset.
        unsafe { libc::setfsuid(self.uid); libc::setfsgid(self.gid); }
    }
}

fn is_root() -> bool {
    // SAFETY: geteuid takes no arguments and returns the effective user id.
    unsafe { libc::geteuid() == 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reset_refuses_to_write_as_root_into_a_root_owned_installation_of_another_account() {
        let home_of = |uid: u32| (uid == 1000).then(|| std::path::PathBuf::from("/home/op"));
        let home = std::path::Path::new("/home/op/.resolute");
        let refused = super::a_root_owned_installation_of_another_account(0, Some(1000), home, &home_of).unwrap_or_default();
        assert!(refused.contains("owned by root") && refused.contains("sudo chown -R 1000: /home/op/.resolute"), "a root-owned installation in the home of the account that ran sudo was reset as root, or the refusal does not name the repair: {refused}");
        for (owner, ran_sudo) in [(0, None), (1000, Some(1000)), (0, Some(0)), (1000, None), (0, Some(2000))] {
            assert_eq!(super::a_root_owned_installation_of_another_account(owner, ran_sudo, home, &home_of), None, "the control failed: owner {owner} with sudo from {ran_sudo:?} was refused");
        }
        for named in ["/root/.resolute", "/srv/resolute", "/home/operator/.resolute", "/home"] {
            assert_eq!(super::a_root_owned_installation_of_another_account(0, Some(1000), std::path::Path::new(named), &home_of), None, "a root-owned installation outside the home of the account that ran sudo was refused, and its repair would hand root's data to that account: {named}");
        }
        let a_root_home_of = |uid: u32| (uid == 1000).then(|| std::path::PathBuf::from("/"));
        assert_eq!(super::a_root_owned_installation_of_another_account(0, Some(1000), std::path::Path::new("/root/.resolute"), &a_root_home_of), None, "an account whose home is / was taken to hold every installation, and the repair would hand root's data to that account");
    }

    #[test]
    fn a_reset_run_with_sudo_resets_the_installation_of_the_account_that_ran_it() {
        let home_of = |uid: u32| (uid == 1000).then(|| std::path::PathBuf::from("/home/op"));
        let uid = std::ffi::OsStr::new("1000");
        assert_eq!(
            the_installation_a_root_reset_means(0, None, None, Some(uid), &home_of, "resolute"),
            Ok(Some(std::path::PathBuf::from("/home/op/.resolute"))),
            "a reset under sudo resolves root's own HOME instead of the installation of the account that ran sudo"
        );
        assert_eq!(the_installation_a_root_reset_means(0, Some(std::ffi::OsStr::new("")), Some(std::path::Path::new("")), Some(uid), &home_of, "resolute"), Ok(Some(std::path::PathBuf::from("/home/op/.resolute"))));
        assert_eq!(the_installation_a_root_reset_means(1000, None, None, Some(uid), &home_of, "resolute"), Ok(None), "an operator who is not root resets their own home");
        assert_eq!(the_installation_a_root_reset_means(0, Some(std::ffi::OsStr::new("/srv/data")), None, Some(uid), &home_of, "resolute"), Ok(None), "a named RESOLUTE_HOME is replaced");
        assert_eq!(the_installation_a_root_reset_means(0, None, Some(std::path::Path::new("/srv/site")), Some(uid), &home_of, "resolute"), Ok(None), "the system data root is replaced");
        assert_eq!(the_installation_a_root_reset_means(0, None, None, None, &home_of, "resolute"), Ok(None), "root without sudo keeps its own home");
        assert_eq!(the_installation_a_root_reset_means(0, None, None, Some(std::ffi::OsStr::new("0")), &home_of, "resolute"), Ok(None));
        let unknown = the_installation_a_root_reset_means(0, None, None, Some(std::ffi::OsStr::new("2000")), &home_of, "/home/op/.local/bin/resolute").unwrap_err();
        assert!(unknown.contains("2000") && unknown.contains("sudo RESOLUTE_HOME=") && unknown.contains("/home/op/.local/bin/resolute setup credentials") && unknown.contains("Nothing was changed"), "{unknown}");
        let garbled = the_installation_a_root_reset_means(0, None, None, Some(std::ffi::OsStr::new("op")), &home_of, "resolute").unwrap_err();
        assert!(garbled.contains("SUDO_UID") && garbled.contains("sudo RESOLUTE_HOME="), "{garbled}");
    }

    fn layout(tag: &str) -> Layout {
        let dir = crate::storage::scratch::root().join(format!("setup-credentials-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Layout::at(&dir)
    }

    #[test]
    fn a_damaged_verifier_requires_root_recovery_too() {
        let held = layout("damaged-current");
        let path = held.root().join("admin_password.json");
        std::fs::write(&path, "damaged verifier").unwrap();
        let mut p = crate::setup::prompt::Scripted::new(&["replacement horse battery", "replacement horse battery"]);
        assert!(run(&mut p, &held, false).is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "damaged verifier");
        let _ = std::fs::remove_dir_all(held.root());
    }

    #[test]
    fn changing_an_existing_password_needs_the_current_password() {
        let held = layout("current-required");
        crate::daemon::credentials::set_the_password(held.root(), "original horse battery").unwrap();
        let before = std::fs::read(held.root().join("admin_password.json")).unwrap();
        let mut p = crate::setup::prompt::Scripted::new(&["replacement horse battery", "replacement horse battery"]);
        assert!(run(&mut p, &held, false).is_err());
        assert_eq!(std::fs::read(held.root().join("admin_password.json")).unwrap(), before);
        let _ = std::fs::remove_dir_all(held.root());
    }

    #[test]
    fn the_password_is_asked_twice_and_a_short_or_mismatched_one_is_asked_again() {
        let held = layout("asked");
        let mut p = crate::setup::prompt::Scripted::new(&["short", "a long enough phrase", "a long enough phrasE", "a long enough phrase", "a long enough phrase"]);
        assert!(run(&mut p, &held, false).unwrap(), "the password was not set:\n{}", p.output());
        assert!(p.exhausted(), "a step was skipped:\n{}", p.output());
        let said = p.output();
        assert!(said.contains("needs at least 12") && said.contains("did not match"), "{said}");
        assert!(crate::daemon::credentials::check_sign_in_password(held.root(), "a long enough phrase", "test").is_ok());
        let _ = std::fs::remove_dir_all(held.root());
    }

    #[test]
    fn setting_the_password_makes_the_person_key_once_and_a_change_keeps_it_opening() {
        let held = layout("person-key");
        let mut first = crate::setup::prompt::Scripted::new(&["original horse battery", "original horse battery"]);
        assert!(run(&mut first, &held, false).unwrap(), "{}", first.output());
        let said = first.output();
        let member = said.split("Your key for shared Projects was made; nothing to do now. It is sealed under your user password, and shared Projects know you by its member id ").nth(1).and_then(|rest| rest.split('.').next()).unwrap_or_else(|| panic!("setting the password made no person key:\n{said}")).to_string();
        assert_eq!(member.len(), 64, "{said}");
        let store = held.root().join(crate::projects::person::STORE_DIR).join(crate::projects::person::STORE_FILE);
        let made = std::fs::read(&store).unwrap();
        let mut change = crate::setup::prompt::Scripted::new(&["original horse battery", "replacement horse battery", "replacement horse battery"]);
        assert!(run(&mut change, &held, false).unwrap(), "{}", change.output());
        assert!(change.output().contains(&format!("Your key for shared Projects was kept; nothing to do now. It is sealed under your user password, and shared Projects know you by its member id {member}.")), "a password change left the person key sealed under the old password:\n{}", change.output());
        assert_ne!(std::fs::read(&store).unwrap(), made, "the person key was not rewrapped under the new password");
        let _ = std::fs::remove_dir_all(held.root());
    }

    #[test]
    fn the_full_setup_may_skip_it_and_says_what_stays_refused() {
        let held = layout("skipped");
        let mut p = crate::setup::prompt::Scripted::new(&[""]);
        assert!(!run(&mut p, &held, true).unwrap());
        assert!(p.output().contains(&the_password_step_skipped()), "{}", p.output());
        assert!(!crate::daemon::credentials::is_set(held.root()));
        let mut spaced = crate::setup::prompt::Scripted::new(&["   "]);
        assert!(!run(&mut spaced, &held, true).unwrap());
        assert!(spaced.output().contains(&the_password_step_skipped()) && !spaced.output().contains("needs at least 12"), "spaces at the skip prompt were not a skip:\n{}", spaced.output());
        let mut ended = crate::setup::prompt::Scripted::new(&[]);
        assert!(!run(&mut ended, &held, true).unwrap(), "the end of the input was not taken as a skip");
        let _ = std::fs::remove_dir_all(held.root());
    }
}

#[cfg(test)]
mod an_initial_password_cannot_replace_one_selected_while_prompting {
    use super::*;

    const FIRST: &str = "first selected password phrase";
    const SECOND: &str = "second selected password phrase";

    struct Home(std::path::PathBuf);
    impl Home {
        fn new(label: &str) -> Self {
            let root = crate::storage::scratch::root().join(format!("initial-password-{label}-{}", crate::session::live::new_id()));
            std::fs::create_dir_all(&root).unwrap();
            Self(root)
        }
    }
    impl Drop for Home {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }

    struct Selection<'a> {
        home: &'a std::path::Path,
        competing: bool,
        first_answer: bool,
        verifier: Option<Vec<u8>>,
    }
    impl Prompt for Selection<'_> {
        fn select(&mut self, _: &str, _: &[crate::setup::prompt::Choice]) -> io::Result<&'static str> { panic!("the password step asked an unrelated selection"); }
        fn confirm(&mut self, _: &str, _: bool) -> io::Result<bool> { panic!("the password step asked an unrelated confirmation"); }
        fn say(&mut self, _: &str) {}
        fn input(&mut self, _: &str, secret: bool) -> io::Result<String> {
            assert!(secret);
            if self.first_answer && self.competing {
                crate::daemon::credentials::set_initial_password(self.home, FIRST).unwrap();
                crate::projects::person::keep_the_person_key_after_the_password_is_set(self.home, FIRST).unwrap();
                self.verifier = Some(std::fs::read(self.home.join("admin_password.json")).unwrap());
            }
            self.first_answer = false;
            Ok(SECOND.into())
        }
    }

    #[test]
    fn a_password_change_cannot_overwrite_a_concurrent_initial_selection() {
        let control = Home::new("control");
        let mut prompt = Selection { home: &control.0, competing: false, first_answer: true, verifier: None };
        assert!(run(&mut prompt, &Layout::at(&control.0), false).unwrap());
        crate::daemon::credentials::check_sign_in_password(&control.0, SECOND, "fixture").unwrap();
        assert!(crate::projects::person::unlock_the_person_key(&control.0, SECOND).is_ok());
        crate::projects::person::lock_the_person_key(&control.0);

        let raced = Home::new("race");
        let mut prompt = Selection { home: &raced.0, competing: true, first_answer: true, verifier: None };
        let result = run(&mut prompt, &Layout::at(&raced.0), false);
        assert!(result.is_err(), "the terminal replaced an initial password selected while it was prompting");
        assert!(std::fs::read(raced.0.join("admin_password.json")).unwrap() == *prompt.verifier.as_ref().unwrap(), "the refused initial selection replaced the verifier");
        crate::daemon::credentials::check_sign_in_password(&raced.0, FIRST, "fixture").unwrap();
        assert!(crate::projects::person::unlock_the_person_key(&raced.0, FIRST).is_ok());
        crate::projects::person::lock_the_person_key(&raced.0);
    }
}

#[cfg(test)]
mod a_root_password_reset_keeps_or_discloses_the_person_key {
    use super::*;

    const EARLIER: &str = "earlier person key password phrase";
    const CURRENT: &str = "current user password phrase";
    const NEXT: &str = "next selected password phrase";
    const WRONG: &str = "different person key password phrase";

    struct Home {
        root: std::path::PathBuf,
        member: Option<String>,
    }
    impl Home {
        fn new(label: &str, key: bool) -> Self {
            let root = crate::storage::scratch::root().join(format!("root-password-key-{label}-{}", crate::session::live::new_id()));
            std::fs::create_dir_all(&root).unwrap();
            crate::daemon::credentials::set_the_password(&root, EARLIER).unwrap();
            let member = key.then(|| {
                let said = crate::projects::person::keep_the_person_key_after_the_password_is_set(&root, EARLIER).unwrap();
                said.split("member id ").nth(1).unwrap().trim_end_matches('.').to_string()
            });
            Self { root, member }
        }
        fn key(&self) -> std::path::PathBuf { self.root.join(crate::projects::person::STORE_DIR).join(crate::projects::person::STORE_FILE) }
    }
    impl Drop for Home {
        fn drop(&mut self) {
            crate::projects::person::lock_the_person_key(&self.root);
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    struct Selection {
        earlier: &'static str,
        asked: usize,
        said: String,
        appearing: Option<std::path::PathBuf>,
        made: Option<Vec<u8>>,
    }
    impl Selection {
        fn new(earlier: &'static str) -> Self { Self { earlier, asked: 0, said: String::new(), appearing: None, made: None } }
    }
    impl Prompt for Selection {
        fn select(&mut self, _: &str, _: &[crate::setup::prompt::Choice]) -> io::Result<&'static str> { panic!("the password step asked an unrelated selection"); }
        fn confirm(&mut self, _: &str, _: bool) -> io::Result<bool> { panic!("the password step asked an unrelated confirmation"); }
        fn say(&mut self, line: &str) { self.said.push_str(line); self.said.push('\n'); }
        fn input(&mut self, question: &str, secret: bool) -> io::Result<String> {
            assert!(secret);
            if question.contains("Projects") {
                self.asked += 1;
                Ok(self.earlier.into())
            } else {
                if let Some(home) = self.appearing.take() {
                    crate::projects::person::keep_the_person_key_after_the_password_is_set(&home, EARLIER).unwrap();
                    self.made = Some(std::fs::read(home.join(crate::projects::person::STORE_DIR).join(crate::projects::person::STORE_FILE)).unwrap());
                }
                Ok(NEXT.into())
            }
        }
    }

    #[test]
    fn a_password_change_by_root_rewraps_the_existing_key_with_its_earlier_password() {
        let control = Home::new("no-key", false);
        let mut prompt = Selection::new(EARLIER);
        assert!(run_with_privilege(&mut prompt, &Layout::at(&control.root), false, true).unwrap());
        assert_eq!(prompt.asked, 0);
        assert!(crate::projects::person::unlock_the_person_key(&control.root, NEXT).is_ok());

        let recovery = Home::new("missing-verifier-held", false);
        for _ in 0..3 { assert!(crate::daemon::credentials::check_sign_in_password(&recovery.root, WRONG, "fixture").is_err()); }
        assert!(crate::daemon::credentials::sign_in_seconds_left_for(&recovery.root, "fixture").unwrap() > 0);
        std::fs::remove_file(recovery.root.join("admin_password.json")).unwrap();
        let mut prompt = Selection::new(EARLIER);
        assert!(run_with_privilege(&mut prompt, &Layout::at(&recovery.root), false, true).unwrap(), "Linux root could not recover a missing verifier during a sign-in hold");
        assert_eq!(prompt.asked, 0);
        assert_eq!(crate::daemon::credentials::sign_in_seconds_left_for(&recovery.root, "fixture").unwrap(), 0);
        crate::daemon::credentials::check_sign_in_password(&recovery.root, NEXT, "fixture").unwrap();
        assert!(crate::projects::person::unlock_the_person_key(&recovery.root, NEXT).is_ok());

        let home = Home::new("rewrap", true);
        crate::daemon::credentials::set_the_password(&home.root, CURRENT).unwrap();
        for _ in 0..3 { assert!(crate::daemon::credentials::check_sign_in_password(&home.root, WRONG, "fixture").is_err()); }
        assert!(crate::daemon::credentials::sign_in_seconds_left_for(&home.root, "fixture").unwrap() > 0);
        let mut prompt = Selection::new(EARLIER);
        assert!(run_with_privilege(&mut prompt, &Layout::at(&home.root), false, true).unwrap());
        assert_eq!(prompt.asked, 1, "root was not asked for the existing Projects key password");
        crate::daemon::credentials::check_sign_in_password(&home.root, NEXT, "fixture").unwrap();
        let opened = crate::projects::person::unlock_the_person_key(&home.root, NEXT).expect("root reset left the original person key sealed under its earlier password");
        assert!(opened.contains(home.member.as_ref().unwrap()), "root reset replaced the Projects identity");
        assert!(crate::projects::person::unlock_the_person_key(&home.root, EARLIER).is_err());
    }

    #[test]
    fn a_password_change_by_root_with_a_wrong_person_key_password_changes_nothing() {
        let home = Home::new("wrong-key-password", true);
        let password = std::fs::read(home.root.join("admin_password.json")).unwrap();
        let key = std::fs::read(home.key()).unwrap();
        let mut prompt = Selection::new(WRONG);
        let result = run_with_privilege(&mut prompt, &Layout::at(&home.root), false, true);
        assert!(result.is_err(), "a root reset ignored the supplied wrong Projects key password");
        assert_eq!(prompt.asked, 1);
        assert!(std::fs::read(home.root.join("admin_password.json")).unwrap() == password, "the refused reset changed the verifier");
        assert!(std::fs::read(home.key()).unwrap() == key, "the refused reset changed the existing key");
        let why = result.unwrap_err().to_string();
        assert!(why.contains("operator") && why.contains("password"), "{why}");
    }

    #[test]
    fn a_password_change_by_root_without_the_key_password_keeps_the_store_and_says_what_is_lost() {
        let home = Home::new("unavailable-key-password", true);
        let key = std::fs::read(home.key()).unwrap();
        let mut prompt = Selection::new("");
        assert!(run_with_privilege(&mut prompt, &Layout::at(&home.root), false, true).unwrap());
        assert_eq!(prompt.asked, 1, "the operator was not offered a way to preserve the existing Projects key");
        assert!(std::fs::read(home.key()).unwrap() == key, "the reset silently replaced the sealed Projects identity");
        crate::daemon::credentials::check_sign_in_password(&home.root, NEXT, "fixture").unwrap();
        assert!(crate::projects::person::unlock_the_person_key(&home.root, NEXT).is_err());
        assert!(crate::projects::person::unlock_the_person_key(&home.root, EARLIER).is_ok());
        assert!(prompt.said.contains("Projects") && prompt.said.contains("identity") && prompt.said.contains("invite") && prompt.said.contains("earlier password"), "the reset did not disclose the identity-recovery consequence");
    }
    #[test]
    fn a_password_change_by_root_refuses_a_person_key_created_while_prompting() {
        let home = Home::new("appeared-key", false);
        let password = std::fs::read(home.root.join("admin_password.json")).unwrap();
        let mut prompt = Selection::new(EARLIER);
        prompt.appearing = Some(home.root.clone());
        let result = run_with_privilege(&mut prompt, &Layout::at(&home.root), false, true);
        assert!(result.is_err(), "the reset passed a new Projects key without asking how to preserve it");
        assert!(std::fs::read(home.root.join("admin_password.json")).unwrap() == password);
        assert!(std::fs::read(home.key()).unwrap() == *prompt.made.as_ref().unwrap());
        let why = result.unwrap_err().to_string();
        assert!(why.contains("changed") && why.contains("operator"), "{why}");
        crate::daemon::credentials::check_sign_in_password(&home.root, EARLIER, "fixture").unwrap();
        assert!(crate::projects::person::unlock_the_person_key(&home.root, EARLIER).is_ok());
    }

}
