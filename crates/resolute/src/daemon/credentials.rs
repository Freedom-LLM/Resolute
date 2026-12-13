use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

pub const FILE: &str = "admin_password.json";

pub const ITERATIONS: u32 = 600_000;

pub const SHORTEST: usize = 12;

pub const NOT_SET: &str = "No user password is set. The operator must open a launch link from `resolute dashboard` and select the user password, or select it at the machine with `resolute setup credentials`. The manual explains administrator authentication under \"When administrator authentication is held\".";

pub const SUDO_SECURE_PATH: &[&str] = &["/usr/local/sbin", "/usr/local/bin", "/usr/sbin", "/usr/bin", "/sbin", "/bin", "/snap/bin"];

pub(crate) fn as_a_shell_word(text: &str) -> String {
    if !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || "/._-+,:=@%".contains(c)) {
        text.to_string()
    } else {
        format!("'{}'", text.replace('\'', "'\\''"))
    }
}

pub fn program_for(exe: Option<&Path>) -> String {
    match exe {
        Some(exe) if !exe.parent().is_some_and(|dir| SUDO_SECURE_PATH.iter().any(|searched| Path::new(searched) == dir)) => {
            as_a_shell_word(&exe.to_string_lossy())
        }
        _ => "resolute".to_string(),
    }
}

pub fn reset_command_naming(exe: Option<&Path>, resolute_home: Option<&std::ffi::OsStr>) -> String {
    match resolute_home.filter(|named| !named.is_empty()) {
        Some(home) => format!("sudo RESOLUTE_HOME={} {} setup credentials", as_a_shell_word(&home.to_string_lossy()), program_for(exe)),
        None => format!("sudo {} setup credentials", program_for(exe)),
    }
}

fn this_binary() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    Some(match exe.to_str().and_then(|text| text.strip_suffix(" (deleted)")) {
        Some(kept) => PathBuf::from(kept),
        None => exe,
    })
}

pub fn this_program() -> String {
    program_for(this_binary().as_deref())
}

pub fn reset_command() -> String {
    let held = crate::storage::Layout::held_by_this_process().map(|held| held.root().to_path_buf());
    let named = held.map(std::path::PathBuf::into_os_string).or_else(|| std::env::var_os("RESOLUTE_HOME").filter(|named| !named.is_empty())).map(|named| std::path::absolute(&named).map(std::path::PathBuf::into_os_string).unwrap_or(named));
    reset_command_naming(this_binary().as_deref(), named.as_deref())
}

pub const WRONG: &str = "That is not the user password. A forgotten one is reset by the operator on Linux; the manual explains how under \"When the user password is held\".";

pub fn password_path(home: &Path) -> PathBuf {
    home.join(FILE)
}

pub(super) fn password_generation(home: &Path) -> Result<String, String> {
    let bytes=crate::storage::atomic::read_regular(password_path(home)).map_err(|why| format!("The user password generation cannot be read: {why}. The operator must repair the password file on Linux and sign in again."))?;
    let stored: Value=serde_json::from_slice(&bytes).map_err(|_| "The user password file is unreadable. The operator must repair it on Linux and sign in again.".to_string())?;
    Ok(format!("{}:{}",stored["generation"].as_u64().unwrap_or(0),crate::events::log::sha256_hex(&bytes)))
}

pub fn is_set(home: &Path) -> bool {
    crate::storage::atomic::read_regular_text(password_path(home)).is_ok_and(|text| a_usable_verifier(&text).is_some())
}

fn a_usable_verifier(text: &str) -> Option<(Vec<u8>, Vec<u8>, NonZeroU32)> {
    let stored: Value = serde_json::from_str(text).ok()?;
    let salt = stored["salt"].as_str().and_then(unhex)?;
    let hash = stored["hash"].as_str().and_then(unhex)?;
    let rounds = stored["iterations"].as_u64().and_then(|n| u32::try_from(n).ok()).and_then(NonZeroU32::new)?;
    Some((salt, hash, rounds))
}

#[cfg(test)]
pub(crate) fn set_a_one_round_password(home: &Path) {
    let salt = [1u8; 16];
    let mut hash = [0u8; 32];
    ring::pbkdf2::derive(ring::pbkdf2::PBKDF2_HMAC_SHA256, NonZeroU32::new(1).unwrap(), &salt, b"correct horse battery", &mut hash);
    std::fs::create_dir_all(home).unwrap();
    std::fs::write(password_path(home), json!({"iterations": 1, "salt": hex(&salt), "hash": hex(&hash)}).to_string()).unwrap();
}

pub fn too_weak(password: &str) -> Option<String> {
    let length = password.chars().count();
    if length < SHORTEST {
        return Some(format!(
            "The user password is {length} characters long; it needs at least {SHORTEST}. A phrase of a few \
             words is easy to type and hard to guess."
        ));
    }
    None
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len()).step_by(2).map(|at| u8::from_str_radix(text.get(at..at + 2)?, 16).ok()).collect()
}

fn iterations() -> NonZeroU32 {
    NonZeroU32::new(ITERATIONS).unwrap_or(NonZeroU32::MIN)
}

pub fn set_the_password(home: &Path, password: &str) -> Result<(), String> {
    #[cfg(test)]
    { set_the_password_checked(home, password, &|_| {}) }
    #[cfg(not(test))]
    { set_the_password_checked(home, password) }
}

pub(crate) fn set_the_password_checked(home: &Path, password: &str, #[cfg(test)] writing: &dyn Fn(usize)) -> Result<(), String> {
    #[cfg(test)]
    { set_the_password_authorized_checked(home, password, None, writing) }
    #[cfg(not(test))]
    { set_the_password_authorized_checked(home, password, None) }
}

pub(crate) fn set_the_password_if_current(home: &Path, earlier: &str, password: &str) -> Result<(), String> {
    #[cfg(test)]
    { set_the_password_authorized_checked(home, password, Some(earlier), &|_| {}) }
    #[cfg(not(test))]
    { set_the_password_authorized_checked(home, password, Some(earlier)) }
}

pub(crate) fn recheck_a_password_change_with_key_held(home: &Path, earlier: &str) -> Result<(), String> {
    recheck_password_with_key_held(home, earlier, "password change").map_err(|why| {
        if why == WRONG || why.starts_with("The user password changed while") {
            format!("The user password changed while this ran, so it was not changed again. The operator signs in with the current password and changes it from there. {why}")
        } else {
            format!("The current user password could not be rechecked, so the password was not changed. {why} The operator repairs the reported password record before changing it again.")
        }
    })
}

fn set_the_password_authorized_checked(home: &Path, password: &str, earlier: Option<&str>, #[cfg(test)] writing: &dyn Fn(usize)) -> Result<(), String> {
    if let Some(why) = too_weak(password) {
        return Err(why);
    }
    let key_guard = crate::storage::lock::exclusive(&home.join(crate::backup::BACKUP_MACHINE_KEY));
    if !key_guard.was_taken() { return Err("The machine backup key is busy or cannot be locked. Try again when the other key operation finishes.".into()); }
    crate::backup::finish_backup_password_change(home)?;
    if let Some(earlier) = earlier { recheck_a_password_change_with_key_held(home, earlier)?; }
    let mut salt = [0u8; 16];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut salt)
        .map_err(|_| "This machine gave no random bytes, so no password was set.".to_string())?;
    let mut hash = [0u8; 32];
    ring::pbkdf2::derive(ring::pbkdf2::PBKDF2_HMAC_SHA256, iterations(), &salt, password.as_bytes(), &mut hash);
    let mut held = json!({
        "algorithm": "pbkdf2-sha256",
        "iterations": ITERATIONS,
        "salt": hex(&salt),
        "hash": hex(&hash),
    });
    let path = password_path(home);
    let previous = match crate::storage::atomic::read_regular(&path) {
        Ok(bytes) => Some(bytes),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => return Err(format!("{} could not be read before changing the password: {err}. The operator checks that the account Resolute runs as owns {} and its folder, then changes the password again; the old password still works until this succeeds.", path.display(), path.display())),
    };
    let generation=previous.as_deref().and_then(|bytes| serde_json::from_slice::<Value>(bytes).ok()).and_then(|stored| stored["generation"].as_u64()).unwrap_or(0).checked_add(1).ok_or("The password generation is exhausted. The operator must repair the password record on Linux.")?;
    held["generation"]=json!(generation);
    let next = held.to_string().into_bytes();
    crate::backup::prepare_backup_password_change(home, password, previous.as_deref(), &next)?;
    crate::storage::atomic::write_replace(
        &path,
        &next,
        crate::storage::perms::Policy::default(),
        crate::storage::perms::Class::Private,
    )
    .map_err(|err| format!("{} could not be written: {err}. The operator checks that the account Resolute runs as owns {} and its folder and that the disk has room, then changes the password again; the old password still works until this succeeds.", path.display(), path.display()))?;
    #[cfg(test)]
    let rewrapped = crate::backup::rewrap_backup_password_checked(home, password, writing);
    #[cfg(not(test))]
    let rewrapped = crate::backup::rewrap_backup_password(home, password);
    if let Err(why) = rewrapped {
        let restored = match previous {
            Some(bytes) => crate::storage::atomic::write_replace(&path, &bytes, crate::storage::perms::Policy::default(), crate::storage::perms::Class::Private),
            None => std::fs::remove_file(&path),
        };
        return Err(rewrap_failure_message(&why, restored));
    }
    Ok(())
}

pub(crate) fn rewrap_failure_message(why: &crate::backup::RewrapFailure, restored: std::io::Result<()>) -> String {
    match restored {
        Ok(()) if why.fully_restored => format!("The password was not changed because a backup folder could not be rewrapped: {why}. Reconnect every backup drive and try again."),
        Ok(()) => format!("The previous password verifier was restored, but some backup folders still use the new password. {why}"),
        Err(err) => format!("The backup folders could not be rewrapped ({why}), and the previous password verifier could not be restored ({err}). Keep both passwords and repair the data root before trying again."),
    }
}

pub fn kept_on_this_machine_only(relative: &Path) -> bool {
    relative == Path::new("platforms/telegram-webhook-secret")
        || relative == Path::new(SIGN_IN_ATTEMPTS_FILE)
        || relative.parent().is_some_and(|parent| parent.as_os_str().is_empty())
        && relative.file_name().and_then(|name| name.to_str()).is_some_and(|name| {
            name == crate::backup::PASSWORD_CHANGE_FILE || (name.starts_with("admin_password_local_") && name.ends_with(".json"))
        })
}

fn seconds_now() -> Result<u64, String> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| since.as_secs())
        .map_err(|_| "The machine clock cannot count password attempts. The manual explains administrator authentication under \"When administrator authentication is held\".".to_string())
}

fn read_attempts(path: &Path) -> Result<PasswordAttempts, String> {
    match crate::storage::atomic::read_regular(path) {
        Ok(bytes) => PasswordAttempts::password_attempts_from_bytes(&bytes).ok_or_else(|| {
            format!("User password attempts cannot be read. Repair {} on this machine before trying again. The manual explains administrator authentication under \"When administrator authentication is held\".",path.display())
        }),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(PasswordAttempts::default()),
        Err(err) => Err(format!("User password attempts cannot be read: {err}. Nothing was tried. The manual explains administrator authentication under \"When administrator authentication is held\".")),
    }
}

fn held(attempts: &PasswordAttempts, now: u64) -> bool {
    now < attempts.locked_until
}

pub(crate) fn recheck_password_with_key_held(home: &Path, password: &str, _from: &str) -> Result<(), String> {
    #[cfg(test)]
    { verify_password(home, password, true, &|| {}) }
    #[cfg(not(test))]
    { verify_password(home, password, true) }
}

fn finish_verified_password_change(home: &Path, verifier: &[u8], key_held: bool) -> Result<(), String> {
    let notice = |why: String| {
        crate::daemon::log::note(&crate::storage::Layout::at(home), &format!("The user password was accepted. Backup password recovery is pending: {why}. The intent is kept and recovery will be retried on a later correct password check. `resolute doctor` names the pending folders."));
    };
    match crate::backup::password_change_pending(home) {
        Ok(false) => return Ok(()),
        Err(why) => { notice(why); return Ok(()); }
        Ok(true) => {}
    }
    let key_guard = if key_held { None } else { Some(crate::storage::lock::exclusive(&home.join(crate::backup::BACKUP_MACHINE_KEY))) };
    if crate::storage::atomic::read_regular(password_path(home)).map_err(|why| why.to_string())? != verifier {
        return Err("The user password changed while it was checked. Retry with the current password.".into());
    }
    if key_guard.as_ref().is_some_and(|key_guard| !key_guard.was_taken()) {
        notice("The machine backup key is busy; retry when its other operation finishes".into());
        return Ok(());
    }
    if let Err(why) = crate::backup::recover_backup_password_change(home) { notice(why); }
    Ok(())
}

pub fn damaged_verifier(home: &Path) -> String {
    format!(
        "The user password file {} is damaged, so no password can be checked against it. Nothing was tried. The operator can select a new user password on Linux with `{}`.",
        password_path(home).display(),
        reset_command()
    )
}

fn verify_password(home: &Path, password: &str, key_held: bool, #[cfg(test)] before_verify: &dyn Fn()) -> Result<(), String> {
    let text = match crate::storage::atomic::read_regular_text(password_path(home)) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Err(NOT_SET.to_string()),
        Err(err) => return Err(format!("The user password file {} could not be read: {err}. Repair the file at this path on this machine before retrying; it must be a readable regular file. No password was checked.", password_path(home).display())),
    };
    let (salt, hash, rounds) = a_usable_verifier(&text).ok_or_else(|| damaged_verifier(home))?;
    #[cfg(test)]
    before_verify();
    if ring::pbkdf2::verify(ring::pbkdf2::PBKDF2_HMAC_SHA256, rounds, &salt, password.as_bytes(), &hash).is_ok() {
        return finish_verified_password_change(home, text.as_bytes(), key_held);
    }
    Err(WRONG.to_string())
}

#[derive(Default)]
struct PasswordAttempts {
    recent: Vec<u64>,
    locked_until: u64,
    clock: u64,
    sources: std::collections::BTreeMap<String, SourceAttempts>,
}

#[derive(Default, Clone)]
struct SourceAttempts {
    recent: Vec<u64>,
    locked_until: u64,
}

impl SourceAttempts {
    fn attempts_from_json(value: &Value) -> Option<Self> {
        Some(Self { recent: value["recent"].as_array()?.iter().map(Value::as_u64).collect::<Option<Vec<_>>>()?, locked_until: value["locked_until"].as_u64()? })
    }
}

pub const SIGN_IN_TRIES_PER_SOURCE: usize = 3;

pub const SIGN_IN_TRIES_EVERY_SOURCE: usize = 10;

const THE_MACHINE_BUCKET: &str = "this machine and its other callers";

fn the_bucket_of(from: &str) -> &str {
    if from.starts_with("the paired device ") || from.starts_with("the pages opened from link ") { from } else { THE_MACHINE_BUCKET }
}

impl PasswordAttempts {
    fn rebase_clock(&mut self, now: u64) {
        let last = self.clock.max(self.recent.iter().copied().max().unwrap_or(0));
        if now < last {
            let moved = last - now;
            for at in &mut self.recent { *at = at.saturating_sub(moved); }
            self.locked_until = self.locked_until.saturating_sub(moved);
            for source in self.sources.values_mut() {
                for at in &mut source.recent { *at = at.saturating_sub(moved); }
                source.locked_until = source.locked_until.saturating_sub(moved);
            }
        }
        self.clock = now;
        self.recent.retain(|at| now.saturating_sub(*at) < SIGN_IN_LOCK_SECS);
        self.sources.retain(|_, source| {
            source.recent.retain(|at| now.saturating_sub(*at) < SIGN_IN_LOCK_SECS);
            !source.recent.is_empty() || source.locked_until > now
        });
    }
    fn source_held_for(&self, from: &str, now: u64) -> u64 {
        self.sources.get(the_bucket_of(from)).map_or(0, |source| source.locked_until.saturating_sub(now))
    }
    fn password_attempts_from_bytes(bytes: &[u8]) -> Option<Self> {
        let value: Value = serde_json::from_slice(bytes).ok()?;
        let sources = match value.get("sources") {
            None => Default::default(),
            Some(sources) => sources.as_object()?.iter().map(|(name, source)| Some((name.clone(), SourceAttempts::attempts_from_json(source)?))).collect::<Option<_>>()?,
        };
        Some(Self { recent: value["recent"].as_array()?.iter().map(Value::as_u64).collect::<Option<Vec<_>>>()?, locked_until: value["locked_until"].as_u64()?, clock: value["clock"].as_u64().unwrap_or(0), sources })
    }
}

fn save_attempts(path: &Path, attempts: &PasswordAttempts) -> Result<(), String> {
    let sources: serde_json::Map<String, Value> = attempts.sources.iter().map(|(name, source)| (name.clone(), json!({"recent":source.recent,"locked_until":source.locked_until}))).collect();
    let bytes = json!({"recent":attempts.recent,"locked_until":attempts.locked_until,"clock":attempts.clock,"sources":sources}).to_string().into_bytes();
    crate::storage::atomic::write_replace(path, &bytes, crate::storage::perms::Policy::default(), crate::storage::perms::Class::Data)
        .map_err(|err| format!("User password attempts could not be counted: {err}. Repair the data root before trying again. The manual explains administrator authentication under \"When administrator authentication is held\"."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reset_command_names_a_binary_sudo_does_not_search_by_its_path() {
        assert_eq!(reset_command_naming(Some(Path::new("/usr/bin/resolute")), None), "sudo resolute setup credentials");
        assert_eq!(reset_command_naming(Some(Path::new("/usr/local/bin/resolute")), None), "sudo resolute setup credentials");
        assert_eq!(
            reset_command_naming(Some(Path::new("/home/op/.local/bin/resolute")), None),
            "sudo /home/op/.local/bin/resolute setup credentials",
            "the reset command names a bare `resolute`, which sudo's secure_path does not find in ~/.local/bin"
        );
        assert_eq!(reset_command_naming(Some(Path::new("/home/the owner/bin/resolute")), None), "sudo '/home/the owner/bin/resolute' setup credentials");
        assert_eq!(reset_command_naming(Some(Path::new("/opt/it's/resolute")), None), "sudo '/opt/it'\\''s/resolute' setup credentials");
        assert_eq!(reset_command_naming(None, None), "sudo resolute setup credentials");
    }

    #[test]
    fn a_reset_for_a_daemon_with_its_own_home_names_that_home() {
        let own = std::ffi::OsStr::new("/srv/the team/.resolute");
        assert_eq!(
            reset_command_naming(Some(Path::new("/usr/local/bin/resolute")), Some(own)),
            "sudo RESOLUTE_HOME='/srv/the team/.resolute' resolute setup credentials"
        );
        assert_eq!(reset_command_naming(Some(Path::new("/usr/local/bin/resolute")), Some(std::ffi::OsStr::new(""))), "sudo resolute setup credentials");
        assert_eq!(reset_command_naming(Some(Path::new("/usr/local/bin/resolute")), None), "sudo resolute setup credentials");
    }

    #[test]
    fn a_wrong_password_points_at_the_section_on_a_held_or_forgotten_password() {
        assert!(WRONG.starts_with("That is not the user password."), "{WRONG}");
        assert!(WRONG.contains("\"When the user password is held\""), "{WRONG}");
        assert!(!WRONG.contains("administrator authentication"), "{WRONG}");
    }

    #[test]
    fn a_password_with_spaces_at_its_ends_is_kept_as_typed_by_setup() {
        let dir = home("edge-spaces");
        let mut setup = crate::setup::prompt::Terminal::new(std::io::Cursor::new(b"  correct horse battery \n".to_vec()), Vec::new());
        let stored = crate::setup::prompt::Prompt::input(&mut setup, "User password", true).unwrap();
        set_the_password(&dir, &stored).unwrap();
        assert!(
            check_sign_in_password(&dir, "  correct horse battery ", "this machine").is_ok(),
            "the password exactly as it was typed into setup is refused, so the owner cannot lift a lockdown"
        );
        assert!(check_sign_in_password(&dir, "correct horse batter", "this machine").is_err(), "the control failed: a wrong password was accepted");
    }





    fn home(tag: &str) -> PathBuf {
        let dir = crate::storage::scratch::root().join(format!("credentials-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_pending_password_check_rechecks_the_verifier_under_the_key_lock() {
        let root = home("pending-verifier");
        let dir = root.join("home");
        let other = root.join("other");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        set_the_password(&dir, "original horse battery").unwrap();
        set_the_password(&other, "different horse battery").unwrap();
        let folder = root.join("backup");
        crate::backup::initialize_backup_folder(&dir, &folder, "original horse battery", "this machine").unwrap();
        let before = std::fs::read(password_path(&dir)).unwrap();
        let after = std::fs::read(password_path(&other)).unwrap();
        crate::backup::prepare_backup_password_change(&dir, "different horse battery", Some(&before), &after).unwrap();
        let checked = verify_password(&dir, "original horse battery", false, &|| {
            crate::storage::atomic::write_replace(&password_path(&dir), &after, Default::default(), crate::storage::perms::Class::Data).unwrap();
        });
        assert!(checked.unwrap_err().contains("changed while it was checked"));
        assert!(crate::backup::password_change_pending(&dir).unwrap());
        check_sign_in_password(&dir, "different horse battery", "this machine").unwrap();
        assert!(!crate::backup::password_change_pending(&dir).unwrap());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_damaged_verifier_names_the_reset_and_is_not_called_unset_or_counted_as_a_guess() {
        for damaged in ["damaged verifier", "{}", r#"{"salt":"zz","hash":"00","iterations":1}"#, r#"{"salt":"00","hash":"00","iterations":0}"#] {
            let dir = home("damaged");
            std::fs::write(password_path(&dir), damaged).unwrap();
            let tried: Vec<String> = (0..4).map(|_| check_sign_in_password(&dir, "correct horse battery", "here").unwrap_err()).collect();
            let held = sign_in_seconds_left(&dir).unwrap();
            std::fs::remove_dir_all(&dir).unwrap();
            for why in &tried {
                assert_ne!(why, NOT_SET, "an existing verifier that does not read is described as no password set: {damaged}");
                assert!(why.contains(&reset_command()) && why.contains("damaged"), "the refusal for a damaged verifier does not name the reset that repairs it: {why}");
            }
            assert_eq!(held, 0, "checks against a damaged verifier were counted as wrong guesses: {damaged}");
        }
    }

    #[test]
    fn the_password_is_kept_as_a_slow_hash_and_checked_against_it() {
        let dir = home("kept");
        assert_eq!(check_sign_in_password(&dir, "anything at all", "here").unwrap_err(), NOT_SET);
        assert!(set_the_password(&dir, "short").is_err(), "a short password was taken");
        set_the_password(&dir, "correct horse battery").unwrap();
        let held = std::fs::read_to_string(password_path(&dir)).unwrap();
        assert!(!held.contains("correct horse"), "the password itself was written: {held}");
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(password_path(&dir)).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(check_sign_in_password(&dir, "correct horse battery", "here").is_ok(), "the right password was refused");
        assert_eq!(check_sign_in_password(&dir, "correct horse batterY", "here").unwrap_err(), WRONG);
        let _ = std::fs::remove_dir_all(&dir);
    }

}

#[cfg(test)]
mod a_known_reset_root_does_not_requery_the_account {
    #[test]
    fn a_home_lookup_failure_preserves_the_known_reset_command() {
        let root = crate::storage::scratch::root().join(format!("reset-home-control-{}", crate::session::live::new_id()));
        let _held = crate::storage::Layout::hold_for_this_thread(&root);
        let why = "Account lookup unavailable. The operator sets HOME or repairs getent before retrying.";
        let reset = crate::storage::with_operator_lookup_failure(why, || std::panic::catch_unwind(super::reset_command));
        let reset = reset.expect("a known reset root caused another account lookup to unwind");
        assert!(reset.contains(&root.display().to_string()) && reset.contains("setup credentials"), "{reset}");
    }
}

#[cfg(test)]
mod durable_values {
    use super::*;

    #[test]
    fn the_terminals_password_hold_is_read_back_from_disk() {
        let root=crate::storage::scratch::root().join(format!("local-password-restart-{}",crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        set_the_password(&root,"correct horse battery").unwrap();
        for _ in 0..3 { assert!(check_sign_in_password(&root,"wrong horse battery","this machine").is_err()); }
        let after=check_sign_in_password(&root,"correct horse battery","another page").unwrap_err();
        std::fs::remove_dir_all(root).unwrap();
        assert!(after.contains("Sign-in is locked"),"{after}");
    }

    #[test]
    fn a_password_hold_survives_a_clock_step_back_and_a_reopen() {
        let root=crate::storage::scratch::root().join(format!("password-clock-{}",crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        set_the_password(&root,"correct horse battery").unwrap();
        let now=seconds_now().unwrap();
        let path=root.join(SIGN_IN_ATTEMPTS_FILE);
        save_attempts(&path,&PasswordAttempts {recent:Vec::new(),locked_until:now+3600+SIGN_IN_LOCK_SECS,clock:now+3600,..Default::default()}).unwrap();
        assert!(check_sign_in_password(&root,"correct horse battery","the paired device one").unwrap_err().contains("Sign-in is locked"));
        let held=read_attempts(&path).unwrap();
        assert!(held.locked_until>=now+SIGN_IN_LOCK_SECS-2);
        assert!(check_sign_in_password(&root,"correct horse battery","the pages opened from link two").unwrap_err().contains("Sign-in is locked"));
        save_attempts(&path,&PasswordAttempts {recent:Vec::new(),locked_until:now.saturating_sub(1),clock:now,..Default::default()}).unwrap();
        assert!(check_sign_in_password(&root,"correct horse battery","the pages opened from link two").is_ok());
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod regular_file_gate {
    use super::*;

    fn verifier(home: &Path) {
        let salt = [1u8; 16];
        let mut hash = [0u8; 32];
        ring::pbkdf2::derive(ring::pbkdf2::PBKDF2_HMAC_SHA256, NonZeroU32::new(1).unwrap(), &salt, b"correct horse battery", &mut hash);
        std::fs::write(password_path(home), json!({"iterations": 1, "salt": hex(&salt), "hash": hex(&hash)}).to_string()).unwrap();
    }

    #[test]
    fn password_attempts_refuse_a_fifo_without_holding_recovery() {
        crate::storage::atomic::regular_file_tests::check(br#"{"recent":[],"locked_until":0}"#, |path| {
            let home = path.parent().unwrap();
            verifier(home);
            let attempts = home.join(SIGN_IN_ATTEMPTS_FILE);
            std::fs::rename(path, &attempts).unwrap();
            let result = check_sign_in_password(home, "correct horse battery", "this machine");
            std::fs::rename(&attempts, path).unwrap();
            result.map_err(|why| why.replace(&attempts.display().to_string(), &path.display().to_string()))
        });
    }

    #[test]
    fn password_verifier_refuses_a_fifo() {
        let salt = [1u8; 16];
        let mut hash = [0u8; 32];
        ring::pbkdf2::derive(ring::pbkdf2::PBKDF2_HMAC_SHA256, NonZeroU32::new(1).unwrap(), &salt, b"correct horse battery", &mut hash);
        let bytes = json!({"iterations": 1, "salt": hex(&salt), "hash": hex(&hash)}).to_string();
        crate::storage::atomic::regular_file_tests::check(bytes.as_bytes(), |path| {
            let home = path.parent().unwrap();
            let verifier = password_path(home);
            std::fs::rename(path, &verifier).unwrap();
            let result = check_sign_in_password(home, "correct horse battery", "this machine");
            std::fs::rename(&verifier, path).unwrap();
            result.map_err(|why| why.replace(&verifier.display().to_string(), &path.display().to_string()))
        });
    }
    #[test]
    fn checking_whether_a_password_is_set_finishes_on_a_fifo() {
        let usable = json!({"iterations": 1, "salt": "01".repeat(16), "hash": "00".repeat(32)}).to_string();
        crate::storage::atomic::regular_file_tests::check_outcome(usable.as_bytes(), |path, fifo| {
            let home = path.parent().unwrap();
            crate::storage::atomic::regular_file_tests::relocated(path, &password_path(home), || {
                assert_eq!(is_set(home), !fifo);
                Ok(())
            }).unwrap();
        });
    }

    #[test]
    fn replacing_a_password_refuses_a_fifo_verifier() {
        crate::storage::atomic::regular_file_tests::check(b"{}", |path| {
            let home = path.parent().unwrap();
            crate::storage::atomic::regular_file_tests::relocated(path, &password_path(home), || set_the_password(home, "correct horse battery"))
        });
    }

    #[test]
    fn a_nonregular_verifier_names_repair_without_claiming_no_password_is_set() {
        let salt = [1u8; 16];
        let mut hash = [0u8; 32];
        ring::pbkdf2::derive(ring::pbkdf2::PBKDF2_HMAC_SHA256, NonZeroU32::new(1).unwrap(), &salt, b"correct horse battery", &mut hash);
        let bytes = json!({"iterations":1,"salt":hex(&salt),"hash":hex(&hash)}).to_string();
        crate::storage::atomic::regular_file_tests::check(bytes.as_bytes(), |path| {
            let home = path.parent().unwrap();
            crate::storage::atomic::regular_file_tests::relocated(path, &password_path(home), || {
                let result = check_sign_in_password(home, "correct horse battery", "this machine");
                if let Err(why) = &result {
                    assert!(!why.contains(NOT_SET), "an existing unreadable verifier is described as an unset password: {why}");
                    assert!(why.contains("Repair") || why.contains("repair"), "the refusal must describe repair: {why}");
                }
                result
            })
        });
    }

}

pub fn already_set() -> String {
    format!("A user password is already set on this Resolute. The operator unlocks with it, or resets a forgotten one on the Linux machine with `{}`.", reset_command())
}

pub fn a_paired_browser_may_not_choose_the_first_password(device: &str) -> String {
    format!("No user password is set yet, but this browser is already paired, and a paired browser may not choose the first password. The operator removes this browser on the Linux machine with `{} devices revoke {device}`, which needs no sudo, then opens a fresh `resolute dashboard` link in a browser that is not paired and selects the password there.", the_program_the_operator_types())
}

pub fn the_program_the_operator_types() -> String {
    the_program_typed_with(this_binary().as_deref(), std::env::var_os("PATH").as_deref())
}

pub(crate) fn the_program_typed_with(exe: Option<&Path>, search: Option<&std::ffi::OsStr>) -> String {
    let found_first = search.and_then(|search| std::env::split_paths(search).map(|dir| dir.join("resolute")).find(|candidate| candidate.is_file()));
    let same = |one: &Path, other: &Path| one.canonicalize().ok().is_some_and(|one| other.canonicalize().ok().is_some_and(|other| one == other));
    match (exe, found_first) {
        (Some(exe), Some(found)) if same(exe, &found) => "resolute".to_string(),
        (Some(exe), _) => as_a_shell_word(&exe.to_string_lossy()),
        (None, _) => "resolute".to_string(),
    }
}

pub fn set_initial_password(home: &Path, password: &str) -> Result<(), String> {
    set_initial_password_with_authority(home, password, false)
}

pub(crate) fn set_initial_password_for_root_reset(home: &Path, password: &str) -> Result<(), String> {
    set_initial_password_with_authority(home, password, true)
}

fn set_initial_password_with_authority(home: &Path, password: &str, root_reset: bool) -> Result<(), String> {
    let guard = crate::storage::lock::exclusive(&home.join("user_password_setup"));
    if !guard.was_taken() { return Err(format!("The user password cannot be selected because another browser or terminal holds the selection lock, or that lock cannot be opened. The operator retries after the other selection finishes, or repairs ownership and permissions under {} for the account that runs Resolute.", home.display())); }
    if !root_reset && sign_in_seconds_left(home)? > 0 {
        return Err(format!("Sign-in is locked. The operator must wait for the countdown or reset on Linux with `{}`. The manual explains this under \"When the user password is held\".", reset_command()));
    }
    match crate::storage::atomic::read_regular(password_path(home)) {
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => set_the_password(home, password),
        Ok(bytes) if std::str::from_utf8(&bytes).ok().and_then(a_usable_verifier).is_some() => Err(already_set()),
        Ok(_) => Err(damaged_verifier(home)),
        Err(why) => Err(format!("The user password file cannot be read: {why}. The operator must repair {} on Linux before continuing.", password_path(home).display())),
    }
}

pub const SIGN_IN_LOCK_SECS: u64 = 30 * 60;

pub const SIGN_IN_ATTEMPTS_FILE: &str = "user_password_sign_in.json";

pub fn sign_in_seconds_left(home: &Path) -> Result<u64, String> {
    let mut attempts = read_attempts(&home.join(SIGN_IN_ATTEMPTS_FILE))?;
    let now = seconds_now()?;
    attempts.rebase_clock(now);
    Ok(attempts.locked_until.saturating_sub(now))
}

pub fn reset_sign_in_hold(home: &Path) -> Result<(), String> {
    let path = home.join(SIGN_IN_ATTEMPTS_FILE);
    let guard = crate::storage::lock::exclusive(&path);
    if !guard.was_taken() { return Err(format!("The user password sign-in counter is busy. The operator can retry `{}` on Linux.", reset_command())); }
    save_attempts(&path, &PasswordAttempts::default())
}

pub fn sign_in_seconds_left_for(home: &Path, from: &str) -> Result<u64, String> {
    let mut attempts = read_attempts(&home.join(SIGN_IN_ATTEMPTS_FILE))?;
    let now = seconds_now()?;
    attempts.rebase_clock(now);
    Ok(attempts.locked_until.saturating_sub(now).max(attempts.source_held_for(from, now)))
}

pub fn check_sign_in_password(home: &Path, password: &str, from: &str) -> Result<(), String> {
    let path = home.join(SIGN_IN_ATTEMPTS_FILE);
    let guard = crate::storage::lock::exclusive(&path);
    if !guard.was_taken() { return Err("The user password sign-in counter is busy. Retry in a moment.".into()); }
    let now = seconds_now()?;
    let mut attempts = read_attempts(&path)?;
    attempts.rebase_clock(now);
    let bucket = the_bucket_of(from);
    if held(&attempts, now) && bucket != THE_MACHINE_BUCKET {
        save_attempts(&path, &attempts)?;
        return Err(format!("Sign-in is locked for {} seconds on every page and paired device after {SIGN_IN_TRIES_EVERY_SOURCE} wrong entries within thirty minutes; this machine's own terminal can still sign in. The operator waits that long and signs in again, or, on the Linux machine, runs `{}` and sets the password; the reset asks for the earlier Projects key password so the key can follow a new sign-in password. Leaving that answer blank resets sign-in only and keeps the key sealed under its earlier password. The manual explains this under \"When the user password is held\".", attempts.locked_until.saturating_sub(now), reset_command()));
    }
    let source_held = attempts.source_held_for(from, now);
    if source_held > 0 {
        save_attempts(&path, &attempts)?;
        let elsewhere = if bucket == THE_MACHINE_BUCKET {
            "paired pages can still sign in. The operator waits that long".to_string()
        } else {
            "other paired devices and this machine can still sign in. The operator waits that long, or signs in from another paired device and removes this one in Settings > Devices if it is not theirs".to_string()
        };
        return Err(format!("Sign-in is locked for {source_held} seconds for {bucket} after {SIGN_IN_TRIES_PER_SOURCE} wrong entries there; {elsewhere}, or, on the Linux machine, runs `{}` and sets the password; the reset asks for the earlier Projects key password so the key can follow a new sign-in password. The manual explains this under \"When the user password is held\".", reset_command()));
    }
    #[cfg(test)]
    let verified = verify_password(home, password, false, &|| {});
    #[cfg(not(test))]
    let verified = verify_password(home, password, false);
    match verified {
        Ok(()) => { attempts.sources.remove(bucket); save_attempts(&path, &attempts) }
        Err(why) if why == NOT_SET || why == damaged_verifier(home) => Err(why),
        Err(why) => {
            attempts.recent.push(now);
            if attempts.recent.len() >= SIGN_IN_TRIES_EVERY_SOURCE { attempts.locked_until = now.saturating_add(SIGN_IN_LOCK_SECS); attempts.recent.clear(); }
            let source = attempts.sources.entry(bucket.to_string()).or_default();
            source.recent.push(now);
            if source.recent.len() >= SIGN_IN_TRIES_PER_SOURCE { source.locked_until = now.saturating_add(SIGN_IN_LOCK_SECS); source.recent.clear(); }
            save_attempts(&path, &attempts)?;
            Err(why)
        }
    }
}

#[cfg(test)]
mod user_password_gate {
    use super::*;

    #[test]
    fn the_revoke_command_says_resolute_when_that_is_this_binary_on_the_path_and_the_full_path_otherwise() {
        let root = crate::storage::scratch::root().join(format!("program-typed-{}", crate::session::live::new_id()));
        let (installed, other) = (root.join("installed"), root.join("other"));
        std::fs::create_dir_all(&installed).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(installed.join("resolute"), "").unwrap();
        std::fs::write(other.join("resolute"), "").unwrap();
        let exe = installed.join("resolute");
        let search = |dirs: &[&Path]| std::env::join_paths(dirs).unwrap();
        let on_the_path = the_program_typed_with(Some(&exe), Some(&search(&[&root.join("empty"), &installed])));
        let shadowed = the_program_typed_with(Some(&exe), Some(&search(&[&other, &installed])));
        let not_found = the_program_typed_with(Some(&exe), Some(&search(&[&root.join("empty")])));
        let no_path = the_program_typed_with(Some(&exe), None);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(on_the_path, "resolute", "the binary `resolute` finds on the PATH is this one, yet the command was spelled with its full path");
        let full = as_a_shell_word(&exe.to_string_lossy());
        assert_eq!(shadowed, full, "another `resolute` comes first on the PATH, so a bare `resolute` would run that one");
        assert_eq!(not_found, full, "no `resolute` is on the PATH, so a bare `resolute` would not run at all");
        assert_eq!(no_path, full, "with no PATH, a bare `resolute` cannot be found");
    }

    #[test]
    fn a_correct_entry_in_one_place_does_not_reset_the_count_across_every_place() {
        let home = crate::storage::scratch::root().join(format!("user-password-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&home).unwrap();
        set_the_password(&home, "correct horse battery").unwrap();
        let device = |name: &str| format!("the paired device {name}");
        for name in ["one", "two", "three"] {
            for _ in 0..SIGN_IN_TRIES_PER_SOURCE { assert!(check_sign_in_password(&home, "wrong horse battery", &device(name)).is_err()); }
        }
        assert_eq!(sign_in_seconds_left(&home).unwrap(), 0, "the control failed: nine wrong entries held every page");
        check_sign_in_password(&home, "correct horse battery", &device("owner")).unwrap();
        assert!(check_sign_in_password(&home, "wrong horse battery", &device("four")).is_err());
        assert!(sign_in_seconds_left(&home).unwrap() >= 1790, "the owner's correct entry on another device reset the count across every place, so a holder of several ids gets three wrong entries per id per thirty minutes, past the ceiling of ten");
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn wrong_passwords_hold_their_own_source_and_ten_everywhere_hold_every_page_but_this_machine() {
        let home = crate::storage::scratch::root().join(format!("user-password-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&home).unwrap();
        set_the_password(&home, "correct horse battery").unwrap();
        let device = |name: &str| format!("the paired device {name}");
        for _ in 0..SIGN_IN_TRIES_PER_SOURCE { assert!(check_sign_in_password(&home, "wrong horse battery", &device("one")).is_err()); }
        assert!(sign_in_seconds_left_for(&home, &device("one")).unwrap() >= 1790, "three wrong entries from one device did not hold it");
        let held = check_sign_in_password(&home, "correct horse battery", &device("one")).unwrap_err();
        assert!(held.contains("Sign-in is locked"), "a held device signed in: {held}");
        assert_eq!(sign_in_seconds_left(&home).unwrap(), 0, "one device's wrong entries held every page");
        check_sign_in_password(&home, "correct horse battery", &device("two")).unwrap();
        let mut sources = vec![device("two"), device("three"), device("four")].into_iter().flat_map(|source| std::iter::repeat_n(source, SIGN_IN_TRIES_PER_SOURCE)).collect::<Vec<_>>();
        sources.push("the pages opened from link L".into());
        assert_eq!(sources.len(), SIGN_IN_TRIES_EVERY_SOURCE);
        for source in &sources { assert!(check_sign_in_password(&home, "wrong horse battery", source).is_err()); }
        assert!(sign_in_seconds_left(&home).unwrap() >= 1790, "ten wrong entries across sources did not hold every page");
        assert!(check_sign_in_password(&home, "correct horse battery", &device("five")).unwrap_err().contains("Sign-in is locked"), "a fresh device signed in through a hold on every page");
        check_sign_in_password(&home, "correct horse battery", "this machine").unwrap();
        reset_sign_in_hold(&home).unwrap();
        check_sign_in_password(&home, "correct horse battery", &device("one")).unwrap();
        assert_eq!(sign_in_seconds_left(&home).unwrap(), 0);
        std::fs::remove_dir_all(home).unwrap();
    }
}

#[cfg(test)]
mod a_password_change_is_rechecked_at_the_verifier {
    #[test]
    fn a_password_change_rechecks_the_verifier_under_the_backup_key() {
        let home = crate::storage::scratch::root().join(format!("password-write-authority-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&home).unwrap();
        let earlier = "earlier verified password phrase";
        let current = "current replacement password phrase";
        let refused = "stale replacement password phrase";
        super::set_the_password(&home, earlier).unwrap();
        super::check_sign_in_password(&home, earlier, "fixture").unwrap();
        super::set_the_password(&home, current).unwrap();
        let before = std::fs::read(home.join("admin_password.json")).unwrap();
        let result = super::set_the_password_if_current(&home, earlier, refused);
        let after = std::fs::read(home.join("admin_password.json")).unwrap();
        let survived = super::check_sign_in_password(&home, current, "fixture");
        std::fs::remove_dir_all(home).unwrap();
        assert!(result.is_err(), "the verifier write reused a superseded password check");
        assert!(after == before, "the stale verifier write changed the password");
        assert!(survived.is_ok(), "the surviving password stopped opening the installation");
    }
}
