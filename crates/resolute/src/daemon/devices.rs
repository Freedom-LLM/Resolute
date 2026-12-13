use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::storage::perms::{Class, Policy};

use super::levels::Level;

pub const FILE: &str = "devices.json";

pub const PAIRING_LIFETIME_SECS: i64 = 10 * 60;

pub const MOST_WAITING: usize = 8;

pub const MOST_WAITING_FROM_ONE_ADDRESS: usize = 1;

pub const ONE_PAIRING_FROM_AN_ADDRESS: &str = "When a pairing from this address is already waiting";

const CODE_LETTERS: &[u8] = b"ACDEFHJKMNPRTWXY3479";

const CODE_LENGTH: usize = 8;

pub const NO_LONGER_WAITING: &str = "This device is no longer waiting to be paired: the \
     code was not approved within ten minutes, or the pairing was taken back. Ask for a \
     new code on this device.";

pub const WITHDRAWN_FOR_A_NEARER_ASKER: &str = "This device's pairing was withdrawn: every place in the queue of devices \
     waiting to be paired was taken, and a device asking from nearer took its place: the machine Resolute runs on \
     comes first, then its home network, then away, and the longest waiting from farthest gives way. Ask for a new code on this device \
     from the home network. The manual says more under \
     \"When a pairing from this address is already waiting\".";

pub const NOT_PAIRED: &str = "This device is not paired with this Resolute any more: it \
     was taken off the list from a signed-in window, or the list was cleared. Pair it \
     again to sign in.";

pub const NOT_FROM_THIS_MACHINE: &str = "This page is open on the machine Resolute runs on, \
     where `resolute dashboard` prints an address that signs it in. Pairing is for another \
     device on this machine's home network, such as a tablet on the same Wi-Fi.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paired {
    pub id: String,
    pub label: String,
    pub level: Level,
    pub secret_sha256: String,
    pub paired_at: i64,
    pub last_seen: i64,
    pub networks: Vec<String>,
    pub public_key: Option<String>,
    pub sign_in_key: Option<String>,
    pub former_sign_in_key: Option<String>,
    pub enrollment_unheard: bool,
    pub wrong_pins: u32,
    pub suspended_at: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Waiting {
    pub id: String,
    pub code: String,
    pub label: String,
    pub from: String,
    pub made_at: i64,
    pub handed: Option<String>,
    pub public_key: Option<String>,
    pub sign_in_key: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Withdrawn {
    pub id: String,
    pub made_at: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Book {
    pub paired: Vec<Paired>,
    pub waiting: Vec<Waiting>,
    pub withdrawn: Vec<Withdrawn>,
    pub unread: Vec<Value>,
    pub lockdown: Option<i64>,
    pub home_device: Option<String>,
    original: Value,
}

pub const INACTIVE_AFTER_SECS: i64 = 30 * 24 * 60 * 60;

pub const UNUSED_TOO_LONG: &str = "This device was not used for 30 days, so it is no longer paired. Pair it again from home.";

pub const A_CHAT_IN_A_LOCKDOWN: &str = "Resolute is locked down, so a chat starts no work and approves \
     nothing until the lockdown is lifted; Deny still works. The operator lifts it from home with the \
     user password, in Settings > Devices on a dashboard at home.";

pub const LOCKED_DOWN: &str = "Resolute is locked down, and this device is away from home, so it is \
     suspended until the lockdown is lifted from home. The operator can lift it from an unsuspended home dashboard with the user password, or run `resolute devices lift` on the Linux machine.";

fn waiting_is_live(row: &Waiting, at: i64) -> bool {
    made_within_its_lifetime(row.made_at, at)
}

fn made_within_its_lifetime(made_at: i64, at: i64) -> bool {
    at >= 0 && made_at >= 0 && at >= made_at && at.saturating_sub(made_at) < PAIRING_LIFETIME_SECS
}

fn last_pairing_use(row: &Paired) -> i64 {
    if row.last_seen == 0 { row.paired_at } else { row.last_seen }
}

fn rebase_pairing_clock(row: &mut Paired, at: i64) {
    if at < last_pairing_use(row) {
        row.last_seen = at;
    }
}

fn unused_too_long(row: &Paired, now: i64) -> bool {
    let since = last_pairing_use(row);
    now < since || now.saturating_sub(since) > INACTIVE_AFTER_SECS
}

pub fn locked_down(home: &Path) -> bool {
    match read_the_book(home) {
        Ok(book) => book.lockdown.is_some(),
        Err(_) => true,
    }
}

type BookStamp = (u64, u64, u64, i64, i64, i64, i64);

static LOCKDOWN_AS_OF: std::sync::Mutex<Vec<(PathBuf, Option<BookStamp>, bool)>> = std::sync::Mutex::new(Vec::new());

#[cfg(test)]
thread_local! {
    static BOOK_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn stamp_of_the_book(at: &Path) -> std::io::Result<Option<BookStamp>> {
    use std::os::unix::fs::MetadataExt;
    match std::fs::symlink_metadata(at) {
        Ok(meta) => Ok(Some((meta.dev(), meta.ino(), meta.len(), meta.mtime(), meta.mtime_nsec(), meta.ctime(), meta.ctime_nsec()))),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

pub fn locked_down_unless_unchanged(home: &Path) -> bool {
    let at = book_path(home);
    let Ok(stamp) = stamp_of_the_book(&at) else { return locked_down(home); };
    let mut held = LOCKDOWN_AS_OF.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, _, locked)) = held.iter().find(|(path, seen, _)| *path == at && *seen == stamp) {
        return *locked;
    }
    #[cfg(test)]
    BOOK_READS.with(|reads| reads.set(reads.get() + 1));
    let locked = locked_down(home);
    if stamp_of_the_book(&at).ok() == Some(stamp) {
        held.retain(|(path, _, _)| *path != at);
        if held.len() >= 64 { held.remove(0); }
        held.push((at, stamp, locked));
    }
    locked
}

pub fn lock_down(home: &Path) -> Result<(), String> {
    crate::projects::person::lock_the_person_key(home);
    with_the_book(home, |book| {
        book.lockdown.get_or_insert(now());
        Ok(())
    })
}

pub fn lift_the_lockdown(home: &Path) -> Result<(), String> {
    with_the_book(home, |book| {
        book.lockdown = None;
        Ok(())
    })
}

pub fn book_path(home: &Path) -> PathBuf {
    home.join(FILE)
}

fn now() -> i64 { pairing_clock_seconds(std::time::SystemTime::now()) }
fn pairing_clock_seconds(clock: std::time::SystemTime) -> i64 {
    clock.duration_since(std::time::UNIX_EPOCH)
        .map(|held| held.as_secs() as i64)
        .unwrap_or(-1)
}

fn text_field(value: &Value, field: &str) -> String {
    value.get(field).and_then(Value::as_str).unwrap_or_default().to_string()
}

fn number_field(value: &Value, field: &str) -> i64 {
    value.get(field).and_then(Value::as_i64).unwrap_or(0)
}

pub fn read_the_book(home: &Path) -> Result<Book, String> {
    let at = book_path(home);
    let body = match crate::storage::atomic::read_regular_text(&at) {
        Ok(body) => body,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Book::default()),
        Err(err) => return Err(format!("{} could not be read ({err}). The operator checks that the account Resolute runs as owns it and can read it (mode 600), then acts again.", at.display())),
    };
    let held: Value = serde_json::from_str(&body)
        .map_err(|err| format!("{} is not the list of devices this build writes ({err}). The operator moves it aside on the Linux machine; every browser must then pair again (`resolute devices approve <code>` or a launch link from `resolute dashboard`), and a lockdown that was on is lifted by this, so start it again from a signed-in page if it is still needed.", at.display()))?;
    let rows = |field: &str| held.get(field).and_then(Value::as_array).cloned().unwrap_or_default();
    let unread: Vec<Value> = rows("paired")
        .into_iter()
        .filter(|row| Level::parse(&text_field(row, "level")).is_none())
        .collect();
    Ok(Book {
        original: held.clone(),
        lockdown: held.get("lockdown").and_then(Value::as_i64),
        home_device: held.get("home_device").and_then(Value::as_str).map(str::to_string),
        unread,
        paired: rows("paired")
            .iter()
            .filter_map(|row| Some(Paired {
                id: text_field(row, "id"),
                label: text_field(row, "label"),
                level: Level::parse(&text_field(row, "level"))?,
                secret_sha256: text_field(row, "secret_sha256"),
                paired_at: number_field(row, "paired_at"),
                last_seen: number_field(row, "last_seen"),
                networks: row
                    .get("networks")
                    .and_then(Value::as_array)
                    .map(|held| held.iter().filter_map(Value::as_str).map(str::to_string).collect())
                    .unwrap_or_default(),
                public_key: row.get("public_key").and_then(Value::as_str).map(str::to_string),
                sign_in_key: row.get("sign_in_key").and_then(Value::as_str).map(str::to_string),
                former_sign_in_key: row.get("former_sign_in_key").and_then(Value::as_str).map(str::to_string),
                enrollment_unheard: row.get("enrollment_unheard").and_then(Value::as_bool).unwrap_or(false),
                wrong_pins: row.get("wrong_pins").and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()).unwrap_or(0),
                suspended_at: row.get("suspended_at").and_then(Value::as_i64),
            }))
            .collect(),
        waiting: rows("waiting")
            .iter()
            .map(|row| Waiting {
                id: text_field(row, "id"),
                code: text_field(row, "code"),
                label: text_field(row, "label"),
                from: text_field(row, "from"),
                made_at: number_field(row, "made_at"),
                handed: row.get("handed").and_then(Value::as_str).map(str::to_string),
                public_key: row.get("public_key").and_then(Value::as_str).map(str::to_string),
                sign_in_key: row.get("sign_in_key").and_then(Value::as_str).map(str::to_string),
            })
            .collect(),
        withdrawn: rows("withdrawn")
            .iter()
            .map(|row| Withdrawn { id: text_field(row, "id"), made_at: number_field(row, "made_at") })
            .collect(),
    })
}

fn keep_unknown_fields(original: &Value, named: Value) -> Value {
    let mut fields = original.as_object().cloned().unwrap_or_default();
    fields.extend(named.as_object().unwrap().clone());
    Value::Object(fields)
}

fn write_the_book(home: &Path, book: &Book) -> Result<(), String> {
    let at = book_path(home);
    let original_row = |field: &str, id: &str| book.original.get(field).and_then(Value::as_array)
        .and_then(|rows| rows.iter().find(|row| row.get("id").and_then(Value::as_str) == Some(id)))
        .unwrap_or(&Value::Null);
    let held = keep_unknown_fields(&book.original, json!({
        "lockdown": book.lockdown,
        "home_device": book.home_device,
        "paired": book.paired.iter().map(|row| keep_unknown_fields(original_row("paired", &row.id), json!({
            "id": row.id,
            "label": row.label,
            "level": row.level.as_str(),
            "secret_sha256": row.secret_sha256,
            "paired_at": row.paired_at,
            "last_seen": row.last_seen,
            "networks": row.networks,
            "public_key": row.public_key,
            "sign_in_key": row.sign_in_key,
            "former_sign_in_key": row.former_sign_in_key,
            "enrollment_unheard": row.enrollment_unheard,
            "wrong_pins": row.wrong_pins,
            "suspended_at": row.suspended_at,
        }))).chain(book.unread.iter().cloned()).collect::<Vec<_>>(),
        "waiting": book.waiting.iter().map(|row| keep_unknown_fields(original_row("waiting", &row.id), json!({
            "id": row.id,
            "code": row.code,
            "code": row.code,
            "label": row.label,
            "from": row.from,
            "made_at": row.made_at,
            "handed": row.handed,
            "public_key": row.public_key,
            "sign_in_key": row.sign_in_key,
        }))).collect::<Vec<_>>(),
        "withdrawn": book.withdrawn.iter().map(|row| json!({"id": row.id, "made_at": row.made_at})).collect::<Vec<_>>(),
    }));
    let bytes = serde_json::to_vec_pretty(&held).map_err(|err| format!("the list of devices could not be written out: {err}. The operator checks that the disk has room, then acts again."))?;
    crate::storage::atomic::write_replace(&at, &bytes, Policy::default(), Class::Private)
        .map_err(|err| format!("{} could not be written: {err}. The operator checks that the account Resolute runs as owns {} and its folder and that the disk has room, then acts again.", at.display(), at.display()))
}

pub const THE_BOOK_IS_BUSY: &str = "is held by something else right now, so nothing was changed. Try again in a moment.";

pub fn the_book_was_busy(why: &str) -> bool {
    why.ends_with(THE_BOOK_IS_BUSY)
}

fn with_the_book<R>(home: &Path, change: impl FnOnce(&mut Book) -> Result<R, String>) -> Result<R, String> {
    let at = book_path(home);
    let guard = crate::storage::lock::exclusive_within(&at, std::time::Duration::from_millis(100));
    if !guard.was_taken() {
        return Err(match guard.refused_kind() {
            std::io::ErrorKind::TimedOut => format!("{} {THE_BOOK_IS_BUSY}", at.display()),
            kind => format!(
                "{} cannot be locked ({kind}), so nothing was changed. The operator must check the owner \
                 and mode of {} and its lock file.",
                at.display(),
                home.display()
            ),
        });
    }
    let mut book = read_the_book(home)?;
    let before = book.clone();
    let at = now();
    book.waiting.retain(|row| waiting_is_live(row, at));
    book.withdrawn.retain(|row| made_within_its_lifetime(row.made_at, at));
    let answer = change(&mut book)?;
    if book != before { write_the_book(home, &book)?; }
    Ok(answer)
}

fn a_code() -> Result<String, String> {
    let raw = super::browser::mint()?;
    let bytes: Vec<u8> = (0..CODE_LENGTH)
        .map(|at| u8::from_str_radix(&raw[at * 2..at * 2 + 2], 16).unwrap_or(0))
        .collect();
    Ok(bytes.iter().map(|byte| CODE_LETTERS[*byte as usize % CODE_LETTERS.len()] as char).collect())
}

fn as_typed(code: &str) -> String {
    code.chars().filter(|ch| ch.is_ascii_alphanumeric()).map(|ch| ch.to_ascii_uppercase()).collect()
}

pub fn as_shown(code: &str) -> String {
    let half = code.len() / 2;
    format!("{}-{}", &code[..half], &code[half..])
}

pub fn ask_to_pair(home: &Path, label: &str, from: &str) -> Result<(String, String), String> {
    ask_to_pair_at(home,label,from,std::time::SystemTime::now())
}
fn ask_to_pair_at(home: &Path, label: &str, from: &str, clock: std::time::SystemTime) -> Result<(String, String), String> {
    ask_to_pair_where(home, label, from, clock, &a_home_address, &one_of_this_machines_addresses)
}

fn a_home_address(from: &str) -> bool {
    from.parse::<std::net::IpAddr>().is_ok_and(super::home_network::this_peer_is_home)
}

fn one_of_this_machines_addresses(from: &str) -> bool {
    from.parse::<std::net::IpAddr>().is_ok_and(|peer| {
        super::home_network::the_boxs_own_subnets().iter().any(|(address, _)| *address == peer)
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Nearness {
    Away,
    HomeNetwork,
    TheMachine,
}

fn how_near(from: &str, at_home: &dyn Fn(&str) -> bool, on_this_machine: &dyn Fn(&str) -> bool) -> Nearness {
    if from.parse::<std::net::IpAddr>().is_ok_and(|address| address.is_loopback()) {
        Nearness::Away
    } else if on_this_machine(from) {
        Nearness::TheMachine
    } else if at_home(from) {
        Nearness::HomeNetwork
    } else {
        Nearness::Away
    }
}

fn a_device_label(label: &str) -> String {
    label
        .chars()
        .filter(|ch| !ch.is_control() && !crate::cli::ui::sanitize::reorders_or_hides(*ch))
        .take(80)
        .collect::<String>()
        .trim()
        .to_string()
}

fn one_asker(from: &str) -> String {
    match from.parse::<std::net::IpAddr>().map(|address| address.to_canonical()) {
        Ok(std::net::IpAddr::V6(v6)) if !v6.is_loopback() => format!("{}/64", std::net::Ipv6Addr::from(u128::from(v6) & (u128::MAX << 64))),
        Ok(address) => address.to_string(),
        Err(_) => from.to_string(),
    }
}

fn ask_to_pair_where(
    home: &Path,
    label: &str,
    from: &str,
    clock: std::time::SystemTime,
    at_home: &dyn Fn(&str) -> bool,
    on_this_machine: &dyn Fn(&str) -> bool,
) -> Result<(String, String), String> {
    let at=pairing_clock_seconds(clock);
    if at<0 { return Err("The machine clock is before 1970, so a ten-minute pairing cannot be timed. Ask the operator to correct its clock before requesting a pairing.".into()); }
    let id = super::browser::mint()?;
    let code = a_code()?;
    let label = a_device_label(label);
    with_the_book(home, |book| {
        if book.waiting.iter().filter(|row| row.handed.is_none() && one_asker(&row.from) == one_asker(from)).count() >= MOST_WAITING_FROM_ONE_ADDRESS {
            return Err(format!(
                "A pairing from {from} is already waiting, and each address (an IPv6 address counted with the rest of its /64) may have one waiting at a time. \
                 Approve that code or let it lapse (ten minutes), then ask again. The manual says how under \
                 \"{ONE_PAIRING_FROM_AN_ADDRESS}\"."
            ));
        }
        if book.waiting.iter().filter(|row| row.handed.is_none()).count() >= MOST_WAITING {
            let asking = how_near(from, at_home, on_this_machine);
            let gives_way = book.waiting.iter().enumerate()
                .filter(|(_, row)| row.handed.is_none())
                .map(|(at, row)| (how_near(&row.from, at_home, on_this_machine), row.made_at, at))
                .filter(|(near, _, _)| *near < asking)
                .min()
                .map(|(_, _, at)| at);
            if let Some(at) = gives_way {
                let withdrawn = book.waiting.remove(at);
                book.withdrawn.push(Withdrawn { id: withdrawn.id, made_at: withdrawn.made_at });
            } else {
                return Err(format!(
                "{MOST_WAITING} devices are already waiting to be paired. Approve or let them \
                 lapse (ten minutes) from a signed-in window, then ask again; on the machine, \
                 `resolute devices decline --all` clears the queue. The manual says more under \
                 \"{ONE_PAIRING_FROM_AN_ADDRESS}\"."
                ));
            }
        }
        book.waiting.push(Waiting {
            id: id.clone(),
            code: code.clone(),
            label: if label.is_empty() { "A device".to_string() } else { label },
            from: from.to_string(),
            made_at: at,
            handed: None,
            public_key: None,
            sign_in_key: None,
        });
        Ok((id, as_shown(&code)))
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Handed {
    pub device_id: String,
    secret: Option<String>,
}

impl Handed {
    pub fn secret(&self) -> Option<&str> {
        self.secret.as_deref()
    }
}

pub fn approval_for(home: &Path, pairing: &str) -> Result<Option<Handed>, String> {
    let pairing = pairing.trim();
    let book = read_the_book(home)?;
    let Some(waiting) = book.waiting.iter().find(|row| waiting_is_live(row, now()) && super::browser::same_secret(&row.id, pairing)) else {
        let withdrawn = book.withdrawn.iter().any(|row| made_within_its_lifetime(row.made_at, now()) && super::browser::same_secret(&row.id, pairing));
        return Err(if withdrawn { WITHDRAWN_FOR_A_NEARER_ASKER } else { NO_LONGER_WAITING }.to_string());
    };
    if waiting.handed.is_none() { return Ok(None); }
    with_the_book(home, |book| {
        let at = book.waiting.iter().position(|row| super::browser::same_secret(&row.id, pairing)).ok_or_else(|| NO_LONGER_WAITING.to_string())?;
        let Some(handed) = book.waiting[at].handed.clone() else { return Ok(None); };
        let row = book.paired.iter_mut().find(|row| row.id == handed).ok_or_else(|| NOT_PAIRED.to_string())?;
        let secret = match row.sign_in_key {
            Some(_) => None,
            None => {
                let secret = super::browser::mint()?;
                row.secret_sha256 = crate::events::log::sha256_hex(secret.as_bytes());
                Some(secret)
            }
        };
        book.waiting.remove(at);
        Ok(Some(Handed { device_id: handed, secret }))
    })
}

pub fn label_waiting_with(home: &Path, code: &str) -> Result<String, String> {
    let typed = as_typed(code);
    read_the_book(home)?
        .waiting
        .iter()
        .find(|row| row.handed.is_none() && row.code == typed)
        .map(|row| row.label.clone())
        .ok_or_else(|| format!(
            "No device is waiting with the code `{code}`. A code lasts ten minutes; check \
             the one the device shows now, or ask for a new one on it."
        ))
}

pub fn decline_waiting(home: &Path, code: Option<&str>) -> Result<usize, String> {
    let typed = code.map(as_typed);
    with_the_book(home, |book| {
        let before = book.waiting.len();
        book.waiting.retain(|row| row.handed.is_some() || typed.as_ref().is_some_and(|typed| &row.code != typed));
        let declined = before - book.waiting.len();
        if declined == 0 && let Some(code) = code {
            return Err(format!("No device is waiting with the code `{code}`. Check the code the device shows now, or run `resolute devices decline --all` to clear every waiting pairing."));
        }
        Ok(declined)
    })
}

pub const NO_PASSWORD_TO_GUARD_IT: &str = "No user password is set yet, and an approved device has full access, so no device is paired until the user password exists. The operator selects it first: on the page opened from a `resolute dashboard` link, which pairs that browser in the same step, or at the machine with `resolute setup credentials`, which needs no sudo for the first password. Then approve the code again; a code lasts ten minutes.";

fn a_password_guards_full_access(home: &Path) -> Result<(), String> {
    if super::credentials::is_set(home) { Ok(()) } else { Err(NO_PASSWORD_TO_GUARD_IT.to_string()) }
}

pub fn approve_code(home: &Path, code: &str, level: Level) -> Result<String, String> {
    let typed = as_typed(code);
    let device = super::browser::mint()?;
    with_the_book(home, |book| {
        a_password_guards_full_access(home)?;
        let Some(waiting) = book.waiting.iter_mut().find(|row| row.handed.is_none() && row.code == typed) else {
            return Err(format!(
                "No device is waiting with the code `{code}`. A code lasts ten minutes; check \
                 the one the device shows now, or ask for a new one on it."
            ));
        };
        waiting.handed = Some(device[..12].to_string());
        let label = waiting.label.clone();
        let public_key = waiting.public_key.clone();
        let sign_in_key = waiting.sign_in_key.clone();
        book.paired.push(Paired {
            id: device[..12].to_string(),
            label: label.clone(),
            level,
            secret_sha256: String::new(),
            paired_at: now(),
            last_seen: 0,
            networks: Vec::new(),
            public_key,
            sign_in_key,
            former_sign_in_key: None,
            enrollment_unheard: false,
            wrong_pins: 0,
            suspended_at: None,
        });
        Ok(label)
    })
}

pub const A_LAUNCH_PAGE_LABEL: &str = "Browser";

pub fn pair_a_launch_page(home: &Path, label: &str, _level: Level, sign_in_key: &str, network: Option<String>) -> Result<String, String> {
    if !is_a_sign_in_key(sign_in_key) {
        return Err(A_SIGN_IN_KEY_IS.to_string());
    }
    let label = a_device_label(label);
    let device = super::browser::mint()?;
    with_the_book(home, |book| {
        a_password_guards_full_access(home)?;
        if book.lockdown.is_some() {
            return Err(LOCKED_DOWN.to_string());
        }
        if book.paired.iter().any(|row| row.sign_in_key.as_deref().is_some_and(|held| super::browser::same_secret(held, sign_in_key))) {
            return Err("That sign-in key is already enrolled.".to_string());
        }
        let at = now();
        book.paired.retain(|row| !unused_too_long(row, at));
        if book.home_device.as_deref().is_some_and(|home| !book.paired.iter().any(|row| row.id == home)) {
            book.home_device = None;
        }
        let id = device[..12].to_string();
        book.paired.push(Paired {
            id: id.clone(),
            label: if label.is_empty() { A_LAUNCH_PAGE_LABEL.to_string() } else { label },
            level: Level::Admin,
            secret_sha256: String::new(),
            paired_at: now(),
            last_seen: at,
            networks: network.into_iter().collect(),
            public_key: None,
            sign_in_key: Some(sign_in_key.to_string()),
            former_sign_in_key: None,
            enrollment_unheard: false,
            wrong_pins: 0,
            suspended_at: None,
        });
        Ok(id)
    })
}

pub fn take_off(home: &Path, id: &str) -> Result<String, String> {
    with_the_book(home, |book| {
        let Some(at) = book.paired.iter().position(|row| row.id == id.trim()) else {
            return Err(format!("No paired device has the id `{id}`. `resolute devices` lists them."));
        };
        if book.home_device.as_deref() == Some(id.trim()) {
            book.home_device = None;
        }
        Ok(book.paired.remove(at).label)
    })
}

pub fn set_the_home_device(home: &Path, id: &str) -> Result<String, String> {
    with_the_book(home, |book| {
        let id = id.trim();
        if id.is_empty() {
            book.home_device = None;
            return Ok(String::new());
        }
        let Some(row) = book.paired.iter().find(|row| row.id == id) else {
            return Err(format!("No paired device has the id `{id}`. `resolute devices` lists them."));
        };
        book.home_device = Some(row.id.clone());
        Ok(row.label.clone())
    })
}

pub const NETWORKS_KEPT: usize = 16;

pub fn network_of(peer: std::net::IpAddr) -> String {
    if peer.is_loopback() {
        return "this machine".to_string();
    }
    if super::home_network::this_peer_is_home(peer) {
        return "home".to_string();
    }
    match peer {
        std::net::IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            format!("{a}.{b}.{c}.0/24")
        }
        std::net::IpAddr::V6(v6) => {
            let [a, b, c, d, ..] = v6.segments();
            format!("{a:x}:{b:x}:{c:x}:{d:x}::/64")
        }
    }
}

pub struct FirstSeen {
    pub label: String,
    pub before: Vec<String>,
}

pub fn first_time_on(home: &Path, id: &str, network: &str) -> Result<Option<FirstSeen>, String> {
    with_the_book(home, |book| {
        let Some(row) = book.paired.iter_mut().find(|row| row.id == id) else {
            return Ok(None);
        };
        if row.networks.iter().any(|held| held == network) {
            return Ok(None);
        }
        let before = row.networks.clone();
        row.networks.push(network.to_string());
        if row.networks.len() > NETWORKS_KEPT {
            row.networks.remove(0);
        }
        Ok(Some(FirstSeen { label: row.label.clone(), before }))
    })
}

pub fn the_home_device(home: &Path) -> Option<String> {
    read_the_book(home).ok().and_then(|book| {
        book.home_device.filter(|id| book.paired.iter().any(|row| &row.id == id && row.acting_level() >= Level::Write))
    })
}

pub fn most_recently_active_first(home: &Path) -> Vec<String> {
    let Ok(book) = read_the_book(home) else {
        return Vec::new();
    };
    let last = super::device_record::last_work_of_each(home);
    let mut rows: Vec<(i64, String)> = book
        .paired
        .iter()
        .filter(|row| row.acting_level() >= Level::Write)
        .map(|row| {
            let worked = last
                .get(&row.id)
                .and_then(|done| done["ts"].as_str())
                .and_then(crate::events::clock::epoch_from_iso8601)
                .unwrap_or(0);
            (worked, row.id.clone())
        })
        .collect();
    rows.sort_by(|one, two| two.0.cmp(&one.0).then_with(|| one.1.cmp(&two.1)));
    rows.into_iter().map(|(_, id)| id).collect()
}

pub const SIGNED_HELLO: &str = "resolute-device-hello/1";

pub fn signed_hello_bytes(nonce: &str, device_id: &str, origin: &str, moves_to: Option<&str>) -> String {
    match moves_to {
        Some(key) => format!("{SIGNED_HELLO}\n{nonce}\n{device_id}\n{origin}\n{key}"),
        None => format!("{SIGNED_HELLO}\n{nonce}\n{device_id}\n{origin}"),
    }
}

pub const OLD_SECRET_IS_RETIRED: &str = "This device signs in with its own key, so a sign-in that sends its old \
     secret is refused. On the device's own page, reload it; if it still cannot sign in, take the device off and pair it \
     again from home. A sign-in nobody made on that page was seen on the network and sent again. See \
     \"When a device's sign-in is refused\" in the manual.";

pub const NOT_SIGNED_BY_THE_DEVICE: &str = "That sign-in is not signed by the key this device enrolled, so it is \
     refused. On the device's own page, reload it; if it still cannot sign in, its key was lost with the site's data: \
     take the device off and pair it again from home. See \"When a device's sign-in is refused\" in the manual.";

pub fn signs_in(home: &Path, secret: &str) -> Result<String, String> {
    signs_in_by_its_secret(home, secret, None).map(|(id, _)| id)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Enrollment {
    Made,
    Repeated,
}

pub fn signs_in_and_enrolls(home: &Path, secret: &str, sign_in_key: &str) -> Result<(String, Enrollment), String> {
    if !is_a_sign_in_key(sign_in_key) {
        return Err(A_SIGN_IN_KEY_IS.to_string());
    }
    let (id, enrollment) = signs_in_by_its_secret(home, secret, Some(sign_in_key))?;
    Ok((id, enrollment.unwrap_or(Enrollment::Repeated)))
}

pub fn take_back_an_enrollment(home: &Path, id: &str, sign_in_key: &str, enrollment: Enrollment) -> Result<(), String> {
    with_the_book(home, |book| {
        let Some(row) = book.paired.iter_mut().find(|row| row.id == id && row.sign_in_key.as_deref().is_some_and(|held| super::browser::same_secret(held, sign_in_key))) else { return Ok(()); };
        match enrollment {
            Enrollment::Made => { row.sign_in_key = None; row.enrollment_unheard = false; }
            Enrollment::Repeated => {}
        }
        Ok(())
    })
}

pub fn an_enrollment_was_heard(home: &Path, id: &str, sign_in_key: &str) -> Result<(), String> {
    with_the_book(home, |book| {
        if let Some(row) = book.paired.iter_mut().find(|row| row.id == id && row.sign_in_key.as_deref().is_some_and(|held| super::browser::same_secret(held, sign_in_key))) {
            row.enrollment_unheard = false;
            row.former_sign_in_key = None;
        }
        Ok(())
    })
}

fn signs_in_by_its_secret(home: &Path, secret: &str, enrolls: Option<&str>) -> Result<(String, Option<Enrollment>), String> {
    let secret = secret.trim();
    if secret.len() != 64 || !secret.bytes().all(|byte| byte.is_ascii_hexdigit()) { return Err(NOT_PAIRED.to_string()); }
    let presented = crate::events::log::sha256_hex(secret.as_bytes());
    let held = |row: &Paired| !row.secret_sha256.is_empty() && super::browser::same_secret(&row.secret_sha256, &presented);
    if !read_the_book(home)?.paired.iter().any(held) { return Err(NOT_PAIRED.to_string()); }
    with_the_book(home, |book| {
        let Some(index) = book.paired.iter().position(held) else { return Err(NOT_PAIRED.to_string()); };
        let row = &mut book.paired[index];
        let enrollment = match (row.sign_in_key.as_deref(), enrolls) {
            (Some(enrolled), Some(key)) if row.enrollment_unheard && super::browser::same_secret(key, enrolled) => Some(Enrollment::Repeated),
            (Some(_), _) => return Ok(Err(OLD_SECRET_IS_RETIRED.to_string())),
            (None, Some(key)) => {
                row.sign_in_key = Some(key.to_string());
                row.enrollment_unheard = true;
                Some(Enrollment::Made)
            }
            (None, None) => None,
        };
        Ok(seen_signing_in(book, index).map(|id| (id, enrollment)))
    })?
}

pub fn takes_a_signed_hello(home: &Path, device_id: &str) -> bool {
    read_the_book(home).is_ok_and(|book| book.paired.iter().any(|row| row.id == device_id.trim() && row.sign_in_key.is_some()))
}

pub const A_SIGN_IN_KEY_IS: &str = "`sign_in_key` is a device's sign-in key: an Ed25519 key as 64 lowercase hex characters, or `p256:` and an uncompressed P-256 key as 130 lowercase hex characters.";

pub fn is_a_sign_in_key(text: &str) -> bool {
    is_a_public_key(text)
        || text.strip_prefix("p256:").is_some_and(|key| key.len() == 130 && key.starts_with("04") && key.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()))
}

fn a_sign_in_signed_by(key: &str, signed: &[u8], signature: &str) -> bool {
    let Ok(signature) = super::protocol::from_hex(signature.trim()) else { return false };
    match key.strip_prefix("p256:") {
        Some(point) => super::protocol::from_hex(point).is_ok_and(|point| {
            ring::signature::UnparsedPublicKey::new(&ring::signature::ECDSA_P256_SHA256_FIXED, point).verify(signed, &signature).is_ok()
        }),
        None => super::protocol::from_hex(key).ok()
            .and_then(|bytes| ed25519_dalek::VerifyingKey::try_from(bytes.as_slice()).ok())
            .zip(ed25519_dalek::Signature::from_slice(&signature).ok())
            .is_some_and(|(key, signature)| key.verify_strict(signed, &signature).is_ok()),
    }
}

pub fn signs_in_by_key(home: &Path, device_id: &str, signed: &str, signature: &str, moves_to: Option<&str>) -> Result<String, String> {
    let device_id = device_id.trim();
    if moves_to.is_some_and(|key| !is_a_sign_in_key(key)) {
        return Err(A_SIGN_IN_KEY_IS.to_string());
    }
    let Some(row) = read_the_book(home)?.paired.into_iter().find(|row| row.id == device_id && row.sign_in_key.is_some()) else {
        return Err(NOT_PAIRED.to_string());
    };
    let key = row.sign_in_key.clone().unwrap_or_default();
    let by_the_key = a_sign_in_signed_by(&key, signed.as_bytes(), signature);
    let by_the_former_key = !by_the_key
        && row.enrollment_unheard
        && moves_to.is_some_and(|moving| super::browser::same_secret(moving, &key))
        && row.former_sign_in_key.as_deref().is_some_and(|former| a_sign_in_signed_by(former, signed.as_bytes(), signature));
    if !by_the_key && !by_the_former_key {
        return Err(NOT_SIGNED_BY_THE_DEVICE.to_string());
    }
    with_the_book(home, |book| {
        let Some(index) = book.paired.iter().position(|row| row.id == device_id && row.sign_in_key.as_deref() == Some(key.as_str())) else { return Err(NOT_PAIRED.to_string()); };
        let row = &mut book.paired[index];
        match moves_to {
            Some(moving) if by_the_key && moving != key => {
                row.former_sign_in_key = Some(key.clone());
                row.sign_in_key = Some(moving.to_string());
                row.enrollment_unheard = true;
            }
            Some(_) if by_the_former_key => {}
            _ => {
                row.former_sign_in_key = None;
                row.enrollment_unheard = false;
            }
        }
        Ok(seen_signing_in(book, index))
    })?
}

fn seen_signing_in(book: &mut Book, index: usize) -> Result<String, String> {
    {
        let at = now();
        let row = &mut book.paired[index];
        rebase_pairing_clock(row, at);
        if unused_too_long(row, at) {
            let removed = book.paired.remove(index);
            if book.home_device.as_deref() == Some(removed.id.as_str()) {
                book.home_device = None;
            }
            return Err(UNUSED_TOO_LONG.to_string());
        }
        row.last_seen = at;
        let id = row.id.clone();
        book.waiting.retain(|waiting| waiting.handed.as_deref() != Some(id.as_str()));
        Ok(id)
    }
}

pub fn a_sign_in_key_for_the_waiting(home: &Path, pairing: &str, sign_in_key: &str) -> Result<(), String> {
    if !is_a_sign_in_key(sign_in_key) {
        return Err(A_SIGN_IN_KEY_IS.to_string());
    }
    with_the_book(home, |book| {
        let Some(row) = book.waiting.iter_mut().find(|row| super::browser::same_secret(&row.id, pairing) && row.handed.is_none()) else {
            return Err("That pairing is not waiting.".to_string());
        };
        row.sign_in_key = Some(sign_in_key.to_string());
        Ok(())
    })
}

pub fn level_of(home: &Path, id: &str) -> Option<Level> {
    read_the_book(home)
        .ok()?
        .paired
        .into_iter()
        .find(|row| row.id == id)
        .map(|row| row.acting_level())
}

pub const WRONG_PINS_BEFORE_SUSPENSION: u32 = 3;

pub const SUSPENDED: &str = "Device PINs are not supported. The operator can enter the user password to unlock an approved dashboard. Remove a browser in Settings > Devices or with `resolute devices revoke <id>` on Linux.";

pub fn is_a_public_key(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

impl Paired {
    pub(crate) fn acting_level(&self) -> Level {
        Level::Admin
    }

}

#[cfg(test)]
pub(crate) fn set_level(home: &Path, id: &str, level: Level) -> Result<String, String> {
    with_the_book(home, |book| {
        let Some(row) = book.paired.iter_mut().find(|row| row.id == id.trim()) else {
            return Err(format!("No paired device has the id `{id}`. `resolute devices` lists them."));
        };
        if level < Level::Write && book.home_device.as_deref() == Some(row.id.as_str()) {
            return Err(format!("`{}` is the home device and must stay at write or admin to answer questions. Choose another device with `resolute devices home <id>`, or clear the home device with `resolute devices home` so unheld sessions ask this machine, then lower this device's level.", row.label));
        }
        row.level = level;
        Ok(row.label.clone())
    })
}

pub fn still_paired(home: &Path, id: &str) -> Result<bool, String> {
    let checked = || {
        let at = now();
        let book = read_the_book(home)?;
        let Some(row) = book.paired.iter().find(|row| row.id == id) else { return Ok(false); };
        if at >= last_pairing_use(row) {
            return Ok(!unused_too_long(row, at));
        }
        with_the_book(home, |book| {
            let Some(row) = book.paired.iter_mut().find(|row| row.id == id) else { return Ok(false); };
            let at = now();
            rebase_pairing_clock(row, at);
            Ok(!unused_too_long(row, at))
        })
    };
    checked().map_err(|why| {
        format!("The list of paired devices could not be read, so this request was refused and the device stays paired: {why}. The operator must make it readable again; then try again.")
    })
}

pub fn retire_pin_keys(home: &Path) -> Result<bool, String> {
    if !book_path(home).exists() { return Ok(false); }
    with_the_book(home, |book| {
        let mut retired = false;
        for row in &mut book.paired {
            retired |= row.public_key.is_some() || row.wrong_pins != 0 || row.suspended_at.is_some();
            row.public_key = None;
            row.wrong_pins = 0;
            row.suspended_at = None;
        }
        for row in &mut book.waiting { retired |= row.public_key.is_some(); row.public_key = None; }
        Ok(retired)
    })
}

pub fn the_devices(home: &Path) -> Result<Value, String> {
    retire_pin_keys(home)?;
    let at = book_path(home);
    let guard = crate::storage::lock::exclusive_within(&at, std::time::Duration::from_millis(100));
    if !guard.was_taken() { return Err(format!("The device list {THE_BOOK_IS_BUSY}")); }
    let mut book = read_the_book(home)?;
    let warnings: std::collections::HashMap<String,String> = book.paired.iter().filter(|row| row.level < Level::Admin && !book.original["paired"].as_array().is_some_and(|rows| rows.iter().any(|saved| saved["id"] == row.id && saved["full_access_notice_shown"] == true))).map(|row| (row.id.clone(), "was watch-only; now full access; Remove if that is not wanted".to_string())).collect();
    let notices = book.paired.iter().filter_map(|row| warnings.get(&row.id).map(|notice| format!("{}: {notice}", row.label))).collect::<Vec<_>>().join(" ");
    let last = super::device_record::last_of_each(home);
    let waiting_at = now();
    let listed = json!({
        "paired": book.paired.iter().map(|row| json!({
            "id": row.id,
            "migration_notice": warnings.get(&row.id),
            "label": row.label,
            "level": row.acting_level().as_str(),
            "paired_at": row.paired_at,
            "last_seen": row.last_seen,
            "last_action": last.get(&row.id).map(|done| json!({"action": done["action"], "at": done["ts"], "from": done["from"], "outcome": done["outcome"]})),
            "enrolled": row.public_key.is_some(),
            "signs_in_by_key": row.sign_in_key.is_some(),
            "suspended": false,
        })).collect::<Vec<_>>(),
        "locked_down": book.lockdown.is_some(),
        "user_password": super::credentials::is_set(home),
        "notice": format!("Paired devices remain approved; every browser enters the user password at each open. {notices}"),
        "home_device": book.home_device,
        "waiting": book.waiting.iter().filter(|row| waiting_is_live(row, waiting_at) && row.handed.is_none()).map(|row| json!({
            "code": as_shown(&row.code),
            "label": row.label,
            "from": row.from,
            "expires_in": (row.made_at + PAIRING_LIFETIME_SECS - now()).max(0),
        })).collect::<Vec<_>>(),
    });
    if let Some(rows) = book.original["paired"].as_array_mut() {
        for row in rows { if row["id"].as_str().is_some_and(|id| warnings.contains_key(id)) { row["full_access_notice_shown"] = json!(true); } }
    }
    if !warnings.is_empty() { write_the_book(home, &book)?; }
    Ok(listed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_signs_in_after_a_backward_clock_step_and_its_dates_are_rebased() {
        let dir = home("signin-clock-step");
        let (pairing, code) = ask_to_pair(&dir, "Tablet", "100.64.0.7").unwrap();
        approve_code(&dir, &code, Level::Write).unwrap();
        let secret = approval_for(&dir, &pairing).unwrap().expect("a secret").secret().unwrap().to_string();
        let id = signs_in(&dir, &secret).unwrap();
        let mut book = read_the_book(&dir).unwrap();
        book.paired[0].last_seen = now() + 5;
        let paired_at = now() + INACTIVE_AFTER_SECS * 2;
        book.paired[0].paired_at = paired_at;
        write_the_book(&dir, &book).unwrap();
        let result = signs_in(&dir, &secret);
        let book = read_the_book(&dir).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(result, Ok(id), "a backward wall-clock step unpaired the device");
        let row = &book.paired[0];
        assert!(row.last_seen <= now());
        assert_eq!(row.paired_at, paired_at, "clock correction rewrote the displayed pairing date");
        assert!(!unused_too_long(row, row.last_seen));
        assert!(unused_too_long(row, row.last_seen + INACTIVE_AFTER_SECS + 1), "rebasing must keep the thirty-day lifetime bounded");
    }

    #[test]
    fn an_open_page_stays_paired_after_a_backward_clock_step() {
        let dir = home("page-clock-step");
        let (pairing, code) = ask_to_pair(&dir, "Tablet", "100.64.0.7").unwrap();
        approve_code(&dir, &code, Level::Write).unwrap();
        let secret = approval_for(&dir, &pairing).unwrap().unwrap().secret().unwrap().to_string();
        let id = signs_in(&dir, &secret).unwrap();
        let mut book = read_the_book(&dir).unwrap();
        book.paired[0].last_seen = now() + 5;
        let paired_at = now() + INACTIVE_AFTER_SECS * 2;
        book.paired[0].paired_at = paired_at;
        write_the_book(&dir, &book).unwrap();
        let result = still_paired(&dir, &id);
        let book = read_the_book(&dir).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(result, Ok(true), "the open page was bounced after a backward wall-clock step");
        let row = &book.paired[0];
        assert!(row.last_seen <= now());
        assert_eq!(row.paired_at, paired_at);
        assert!(unused_too_long(row, row.last_seen + INACTIVE_AFTER_SECS + 1), "the preserved pairing date extended the rebased inactivity window");
    }

    #[test]
    fn the_home_device_cannot_be_lowered_below_write() {
        let dir = home("home-level");
        let (_, code) = ask_to_pair(&dir, "Tablet", "100.64.0.7").unwrap();
        approve_code(&dir, &code, Level::Write).unwrap();
        let id = the_devices(&dir).unwrap()["paired"][0]["id"].as_str().unwrap().to_string();
        set_the_home_device(&dir, &id).unwrap();
        let result = set_level(&dir, &id, Level::Read);
        let book = read_the_book(&dir).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(result.is_err(), "lowering left a read-only device named as home");
        assert_eq!(book.paired[0].level, Level::Write);
        assert_eq!(book.home_device.as_deref(), Some(id.as_str()));
        let said = result.unwrap_err();
        assert!(said.contains("resolute devices home") && said.contains("write"), "the refusal does not say how to choose or clear the home device: {said}");
    }

    #[test]
    fn a_legacy_read_home_record_remains_an_approved_home_device() {
        let dir = home("read-home-record");
        let (_, code) = ask_to_pair(&dir, "Tablet", "100.64.0.7").unwrap();
        approve_code(&dir, &code, Level::Write).unwrap();
        let id = the_devices(&dir).unwrap()["paired"][0]["id"].as_str().unwrap().to_string();
        set_the_home_device(&dir, &id).unwrap();
        let mut book = read_the_book(&dir).unwrap();
        book.paired[0].level = Level::Read;
        write_the_book(&dir, &book).unwrap();
        let home = the_home_device(&dir);
        let open = vec!["another-device".to_string()];
        let asked = super::super::registry::who_is_asked(None, home.as_deref(), true, &open, &open);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(asked.device.as_deref(), Some("another-device"), "an approved home record without an open page did not fall back to the other eligible device");
        assert_eq!(home, Some(id));
    }


    fn home(tag: &str) -> PathBuf {
        let dir = crate::storage::scratch::root().join(format!("devices-{tag}-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        crate::daemon::credentials::set_a_one_round_password(&dir);
        dir
    }

    #[test]
    fn pairing_and_unpairing_write_the_whole_book_or_leave_it_unchanged() {
        use std::os::unix::fs::PermissionsExt;
        let dir = home("write-failure");
        let (_, code) = ask_to_pair(&dir, "Tablet", "100.64.0.7").unwrap();
        let before = std::fs::read(book_path(&dir)).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        let failed = approve_code(&dir, &code, Level::Write);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(failed.is_err());
        assert_eq!(std::fs::read(book_path(&dir)).unwrap(), before);
        approve_code(&dir, &code, Level::Write).unwrap();
        let id = read_the_book(&dir).unwrap().paired[0].id.clone();
        set_the_home_device(&dir, &id).unwrap();
        let paired = std::fs::read(book_path(&dir)).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        let failed = take_off(&dir, &id);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(failed.is_err());
        assert_eq!(std::fs::read(book_path(&dir)).unwrap(), paired);
        take_off(&dir, &id).unwrap();
        let book = read_the_book(&dir).unwrap();
        assert!(book.paired.is_empty() && book.home_device.is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_devices_last_action_says_whether_it_was_done_or_refused() {
        let dir = home("last-outcome");
        let (_, code) = ask_to_pair(&dir, "Tablet", "100.64.0.7").unwrap();
        approve_code(&dir, &code, Level::Read).unwrap();
        let id = the_devices(&dir).unwrap()["paired"][0]["id"].as_str().unwrap_or_default().to_string();
        let entry = |outcome| super::super::device_record::Entry { device: &id, label: "Tablet", level: "read", action: "input", session_id: None, outcome, at_home: false };
        super::super::device_record::append_an_entry(&dir, &entry("refused")).unwrap();
        let listed = the_devices(&dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!id.is_empty(), "the control failed: the paired device is not listed");
        assert_eq!(listed["paired"][0]["last_action"]["action"], "input", "the control failed: the device's last action is not listed");
        assert_eq!(listed["paired"][0]["last_action"]["outcome"], "refused", "a refused attempt is listed without saying it was refused, so the page calls it done: {listed}");
    }

    #[test]
    fn a_pairing_approved_and_not_yet_collected_does_not_hold_its_address_back() {
        let dir = home("collected-later");
        let code = ask_to_pair(&dir, "Tablet", "10.0.1.40").unwrap().1;
        let refused = ask_to_pair(&dir, "Laptop", "10.0.1.40");
        assert!(refused.as_ref().is_err_and(|said| said.contains("already waiting")), "the control failed: a second pairing from one address was taken while one waited: {refused:?}");
        approve_code(&dir, &code, Level::Read).unwrap();
        let asked = ask_to_pair(&dir, "Laptop", "10.0.1.40");
        assert!(asked.is_ok(), "a pairing approved and not yet collected by its device still counts as waiting from its address: {asked:?}");
        for n in 0..MOST_WAITING {
            let (_, code) = ask_to_pair(&dir, "Sensor", &format!("10.0.2.{n}")).map_err(|why| format!("{n}: {why}")).unwrap_or_else(|why| panic!("{why}"));
            if n + 2 < MOST_WAITING {
                approve_code(&dir, &code, Level::Read).unwrap();
            }
        }
        for n in 0..MOST_WAITING - 3 {
            ask_to_pair(&dir, "Sensor", &format!("10.0.3.{n}")).map_err(|why| format!("{n}: {why}")).unwrap_or_else(|why| panic!("{why}"));
        }
        let full = ask_seen_from(&dir, "Sensor", "10.0.4.1");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            full.as_ref().is_err_and(|said| said.contains(&format!("{MOST_WAITING} devices are already waiting"))),
            "with {MOST_WAITING} pairings waiting that nobody approved, another was taken: {full:?}"
        );
    }

    fn on_a_home_network(from: &str) -> bool {
        let subnet: (std::net::IpAddr, std::net::IpAddr) = ("10.0.1.0".parse().unwrap(), "255.255.255.0".parse().unwrap());
        from.parse::<std::net::IpAddr>().is_ok_and(|peer| super::super::home_network::is_home(peer, &[subnet]))
    }

    const THE_BOX: &str = "10.0.1.1";

    fn on_this_machine(from: &str) -> bool {
        (1..=9).any(|n| from == format!("10.0.1.{n}"))
    }

    fn ask_seen_from(dir: &Path, label: &str, from: &str) -> Result<(String, String), String> {
        ask_to_pair_where(dir, label, from, std::time::SystemTime::now(), &on_a_home_network, &on_this_machine)
    }

    #[test]
    fn one_ipv6_64_has_one_pairing_waiting() {
        let dir = home("one-64-one-pairing");
        let first = ask_seen_from(&dir, "Sensor", "2001:db8:5:6::1");
        let same_64 = ask_seen_from(&dir, "Sensor", "2001:db8:5:6::2");
        let other_64 = ask_seen_from(&dir, "Sensor", "2001:db8:5:7::1");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(first.is_ok() && other_64.is_ok(), "the control failed: a first pairing or one from another /64 was refused: {first:?} {other_64:?}");
        assert!(same_64.as_ref().is_err_and(|said| said.contains("already waiting")), "a second address of one IPv6 /64 took another pairing place: {same_64:?}");
    }

    #[test]
    fn a_pairing_from_home_takes_the_place_of_the_oldest_waiting_from_away() {
        let dir = home("home-before-away");
        let mut away = Vec::new();
        for n in 0..MOST_WAITING {
            away.push(ask_seen_from(&dir, "Sensor", &format!("100.64.0.{n}")).unwrap());
        }
        let mut book = read_the_book(&dir).unwrap();
        let oldest_at = 2;
        for (n, row) in book.waiting.iter_mut().enumerate() {
            row.made_at -= if n == oldest_at { 60 } else { 30 - n as i64 };
        }
        write_the_book(&dir, &book).unwrap();
        let from_away = ask_seen_from(&dir, "Sensor", "100.64.1.1");
        let from_home = ask_seen_from(&dir, "Phone", "10.0.1.50");
        let polled_oldest = approval_for(&dir, &away[oldest_at].0);
        let approved_oldest = approve_code(&dir, &away[oldest_at].1, Level::Read);
        let polled_others: Vec<_> = away.iter().enumerate().filter(|(n, _)| *n != oldest_at).map(|(_, (pairing, _))| approval_for(&dir, pairing)).collect();
        let from_the_machine = ask_seen_from(&dir, "Laptop", THE_BOX);
        let next_oldest_at = 0;
        let polled_next_oldest = approval_for(&dir, &away[next_oldest_at].0);
        let still_waiting = read_the_book(&dir).unwrap().waiting.iter().filter(|row| row.handed.is_none()).count();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(from_away.as_ref().is_err_and(|said| said.contains(&format!("{MOST_WAITING} devices are already waiting"))), "the control failed: a pairing from away was taken into a full queue: {from_away:?}");
        assert!(from_home.is_ok(), "a pairing from the home network was refused while devices from away held every place: {from_home:?}");
        assert!(polled_oldest.as_ref().is_err_and(|said| said.contains("withdrawn") && said.contains("Ask for a new code")), "the device whose place was taken was not told its pairing was withdrawn and how to ask again: {polled_oldest:?}");
        assert!(approved_oldest.is_err(), "the code of a withdrawn pairing could still be approved");
        assert!(polled_others.iter().all(|polled| matches!(polled, Ok(None))), "a pairing other than the oldest from away was withdrawn: {polled_others:?}");
        assert!(from_the_machine.is_ok(), "a pairing from the machine itself was refused while devices from away held places: {from_the_machine:?}");
        assert!(polled_next_oldest.as_ref().is_err_and(|said| said.contains("withdrawn")), "the second pairing from home did not take the place of the next oldest from away: {polled_next_oldest:?}");
        assert_eq!(still_waiting, MOST_WAITING, "the queue holds more or fewer than its {MOST_WAITING} places");
    }

    #[test]
    fn a_pairing_from_the_machine_takes_the_place_of_the_oldest_waiting_from_the_home_network() {
        let dir = home("machine-before-home");
        let mut at_home = Vec::new();
        for n in 0..MOST_WAITING {
            at_home.push(ask_seen_from(&dir, "Sensor", &format!("10.0.1.{}", n + 10)).unwrap());
        }
        let mut book = read_the_book(&dir).unwrap();
        let oldest_at = 3;
        for (n, row) in book.waiting.iter_mut().enumerate() {
            row.made_at -= if n == oldest_at { 60 } else { 30 - n as i64 };
        }
        write_the_book(&dir, &book).unwrap();
        let ninth_from_home = ask_seen_from(&dir, "Phone", "10.0.1.50");
        let from_the_machine = ask_seen_from(&dir, "Laptop", THE_BOX);
        let polled_oldest = approval_for(&dir, &at_home[oldest_at].0);
        let polled_others: Vec<_> = at_home.iter().enumerate().filter(|(n, _)| *n != oldest_at).map(|(_, (pairing, _))| approval_for(&dir, pairing)).collect();
        let still_waiting = read_the_book(&dir).unwrap().waiting.iter().filter(|row| row.handed.is_none()).count();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(ninth_from_home.as_ref().is_err_and(|said| said.contains(&format!("{MOST_WAITING} devices are already waiting"))), "the control failed: a ninth pairing from the home network was taken into a queue full of pairings from home: {ninth_from_home:?}");
        assert!(from_the_machine.is_ok(), "a pairing from the machine itself was refused while devices on the home network held every place: {from_the_machine:?}");
        assert!(polled_oldest.as_ref().is_err_and(|said| said.contains("withdrawn") && said.contains("Ask for a new code")), "the oldest pairing from the home network was not withdrawn and told so: {polled_oldest:?}");
        assert!(polled_others.iter().all(|polled| matches!(polled, Ok(None))), "a pairing other than the oldest from the home network was withdrawn: {polled_others:?}");
        assert_eq!(still_waiting, MOST_WAITING, "the queue holds more or fewer than its {MOST_WAITING} places");
    }

    #[test]
    fn a_pairing_from_the_machine_takes_an_away_place_before_a_home_one_and_never_another_from_the_machine() {
        let dir = home("machine-order");
        let mut seen = Vec::new();
        for n in 0..MOST_WAITING - 1 {
            seen.push(ask_seen_from(&dir, "Sensor", &format!("10.0.1.{}", n + 10)).unwrap());
        }
        seen.push(ask_seen_from(&dir, "Sensor", "100.64.0.9").unwrap());
        let mut book = read_the_book(&dir).unwrap();
        for (n, row) in book.waiting.iter_mut().enumerate() {
            row.made_at -= 30 - n as i64;
        }
        write_the_book(&dir, &book).unwrap();
        let first = ask_seen_from(&dir, "Laptop", THE_BOX);
        let away_polled = approval_for(&dir, &seen[MOST_WAITING - 1].0);
        let home_oldest_polled = approval_for(&dir, &seen[0].0);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(first.is_ok(), "a pairing from the machine itself was refused: {first:?}");
        assert!(away_polled.as_ref().is_err_and(|said| said.contains("withdrawn")), "the machine took a home place while a pairing from away, though newer, was waiting: {away_polled:?}");
        assert!(matches!(home_oldest_polled, Ok(None)), "the oldest pairing from the home network was withdrawn while one from away could give way: {home_oldest_polled:?}");

        let dir = home("machine-full-of-machine");
        for n in 0..MOST_WAITING {
            ask_seen_from(&dir, "Sensor", &format!("10.0.1.{}", n + 2)).unwrap();
        }
        let another = ask_seen_from(&dir, "Laptop", THE_BOX);
        let still_waiting = read_the_book(&dir).unwrap().waiting.iter().filter(|row| row.handed.is_none()).count();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(another.as_ref().is_err_and(|said| said.contains("resolute devices decline --all")), "a pairing from the machine took the place of another from the machine: {another:?}");
        assert_eq!(still_waiting, MOST_WAITING);
    }

    #[test]
    fn a_loopback_peer_naming_the_network_address_never_displaces_a_home_waiter_and_the_box_itself_does() {
        let dir = home("loopback-forwarder");
        let mut at_home = Vec::new();
        for n in 0..MOST_WAITING {
            at_home.push(ask_seen_from(&dir, "Sensor", &format!("10.0.1.{}", n + 10)).unwrap());
        }
        let mut book = read_the_book(&dir).unwrap();
        for (n, row) in book.waiting.iter_mut().enumerate() {
            row.made_at -= 30 - n as i64;
        }
        write_the_book(&dir, &book).unwrap();
        let forwarded = ask_seen_from(&dir, "Laptop", "127.0.0.1");
        let after_the_forwarder: Vec<_> = at_home.iter().map(|(pairing, _)| approval_for(&dir, pairing)).collect();
        let from_the_box = ask_seen_from(&dir, "Laptop", THE_BOX);
        let oldest = approval_for(&dir, &at_home[0].0);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(forwarded.as_ref().is_err_and(|said| said.contains(&format!("{MOST_WAITING} devices are already waiting"))), "a loopback peer, which reaches pairing only through a forwarder on the machine, took the place of a device on the home network: {forwarded:?}");
        assert!(after_the_forwarder.iter().all(|polled| matches!(polled, Ok(None))), "a home pairing was withdrawn for a loopback peer: {after_the_forwarder:?}");
        assert!(from_the_box.is_ok(), "the control failed: a pairing from one of the machine's own addresses was refused while home devices held every place: {from_the_box:?}");
        assert!(oldest.as_ref().is_err_and(|said| said.contains("withdrawn")), "the control failed: the machine's own address did not take the oldest home place: {oldest:?}");
    }

    #[test]
    fn the_daemon_ranks_its_own_interface_addresses_as_the_machine_and_loopback_as_away() {
        let own: Vec<String> = super::super::home_network::the_boxs_own_subnets().iter().map(|(address, _)| address.to_string()).collect();
        let ranked: Vec<Nearness> = own.iter().map(|from| how_near(from, &a_home_address, &one_of_this_machines_addresses)).collect();
        eprintln!("own addresses ranked: {own:?} {ranked:?}");
        assert_eq!(how_near("127.0.0.1", &a_home_address, &one_of_this_machines_addresses), Nearness::Away);
        assert_eq!(how_near("::1", &a_home_address, &one_of_this_machines_addresses), Nearness::Away);
        assert_eq!(how_near("203.0.113.9", &a_home_address, &one_of_this_machines_addresses), Nearness::Away);
        assert!(ranked.iter().all(|near| *near == Nearness::TheMachine), "an address of this machine's own was not ranked as the machine: {own:?} {ranked:?}");
    }

    #[test]
    fn a_full_queue_of_pairings_from_home_refuses_another_from_home() {
        let dir = home("home-full-of-home");
        for n in 0..MOST_WAITING - 1 {
            ask_seen_from(&dir, "Sensor", &format!("10.0.1.{}", n + 10)).unwrap();
        }
        ask_seen_from(&dir, "Laptop", THE_BOX).unwrap();
        let from_home = ask_seen_from(&dir, "Phone", "10.0.1.50");
        let still_waiting = read_the_book(&dir).unwrap().waiting.iter().filter(|row| row.handed.is_none()).count();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(from_home.as_ref().is_err_and(|said| said.contains(&format!("{MOST_WAITING} devices are already waiting")) && said.contains("resolute devices decline --all")), "a full queue of pairings from home and the machine took another from the home network, or did not say how to clear it: {from_home:?}");
        assert_eq!(still_waiting, MOST_WAITING, "a pairing from home was withdrawn to make room for another from home");
    }

    #[test]
    fn the_owner_clears_a_full_pairing_queue_from_the_machine() {
        let dir = home("decline-queue");
        let mut codes = Vec::new();
        for n in 0..MOST_WAITING {
            codes.push(ask_seen_from(&dir, "Sensor", &format!("10.0.1.{}", n + 100)).unwrap().1);
        }
        let full = ask_seen_from(&dir, "Phone", "10.0.1.50");
        let one = decline_waiting(&dir, Some(&codes[0]));
        let unknown = decline_waiting(&dir, Some("ZZZZ-ZZZZ"));
        let rest = decline_waiting(&dir, None);
        let owner = ask_to_pair(&dir, "Phone", "10.0.1.50");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(full.as_ref().is_err_and(|said| said.contains("resolute devices decline --all")), "a full pairing queue does not tell the owner how to clear it: {full:?}");
        assert_eq!(one, Ok(1), "declining one waiting code did not take it out of the queue");
        assert!(unknown.is_err(), "declining a code nobody is waiting with was said to work");
        assert_eq!(rest, Ok(MOST_WAITING - 1), "declining every waiting pairing did not empty the queue");
        assert!(owner.is_ok(), "after the owner cleared the queue their own device still could not ask to pair: {owner:?}");
    }

    #[test]
    fn four_addresses_cannot_hold_the_pairing_queue_full() {
        let dir = home("four-addresses");
        let mut refused = Vec::new();
        for n in 0..4 {
            for _ in 0..MOST_WAITING {
                if let Err(said) = ask_to_pair(&dir, "Sensor", &format!("10.0.5.{n}")) { refused.push(said); }
            }
        }
        let owner = ask_to_pair(&dir, "Phone", "10.0.1.50");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(owner.is_ok(), "four addresses asking over and over held the queue full, so the owner's own device cannot pair: {owner:?}");
        assert_eq!(refused.len(), 4 * (MOST_WAITING - 1), "an address was given more than one waiting pairing: {refused:?}");
        assert!(refused.iter().all(|said| said.contains(ONE_PAIRING_FROM_AN_ADDRESS)), "a refused pairing does not name the manual section that says what to do: {refused:?}");
    }

    #[test]
    fn signing_in_keeps_unknown_device_book_fields() {
        let dir = home("unknown-fields");
        let (pairing, code) = ask_to_pair(&dir, "Tablet", "100.64.0.7").unwrap();
        approve_code(&dir, &code, Level::Write).unwrap();
        let secret = approval_for(&dir, &pairing).unwrap().unwrap().secret().unwrap().to_string();
        let (waiting, _) = ask_to_pair(&dir, "Phone", "100.64.0.8").unwrap();
        let mut raw: Value = serde_json::from_slice(&std::fs::read(book_path(&dir)).unwrap()).unwrap();
        raw["future_policy"] = json!({"mode": "limited"});
        raw["paired"][0]["future_scope"] = json!({"rights": ["read"]});
        let row = raw["waiting"].as_array_mut().unwrap().iter_mut().find(|row| row["id"] == waiting).unwrap();
        row["future_network"] = json!("local");
        std::fs::write(book_path(&dir), raw.to_string()).unwrap();
        signs_in(&dir, &secret).unwrap();
        let after: Value = serde_json::from_slice(&std::fs::read(book_path(&dir)).unwrap()).unwrap();
        assert_eq!(after["paired"][0]["future_scope"], raw["paired"][0]["future_scope"], "sign-in discarded the unknown device restriction");
        assert_eq!(after["future_policy"], raw["future_policy"]);
        let row = after["waiting"].as_array().unwrap().iter().find(|row| row["id"] == waiting).unwrap();
        assert_eq!(row["future_network"], "local");
        assert!(after["paired"][0]["last_seen"].as_i64().unwrap() >= raw["paired"][0]["last_seen"].as_i64().unwrap());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_device_paired_once_signs_in_by_itself_until_it_is_taken_off_the_list() {
        let dir = home("paired");
        let (pairing, code) = ask_to_pair(&dir, "Tablet", "100.64.0.7").unwrap();
        assert_eq!(approval_for(&dir, &pairing).unwrap(), None, "a pairing nobody approved handed out a secret");
        assert_eq!(approve_code(&dir, &code.to_lowercase(), Level::Write).unwrap(), "Tablet");
        let secret = approval_for(&dir, &pairing).unwrap().expect("the approved device was not handed its secret").secret().unwrap().to_string();
        assert!(approval_for(&dir, &pairing).is_err(), "the secret was handed out twice");
        let id = signs_in(&dir, &secret).expect("the paired device could not sign in");
        assert!(signs_in(&dir, "a secret nobody was given").is_err(), "the control: any secret signs in");
        let on_disk = std::fs::read_to_string(book_path(&dir)).unwrap();
        assert!(!on_disk.contains(&secret), "the device secret is kept on disk as it was given:\n{on_disk}");
        take_off(&dir, &id).unwrap();
        let after = signs_in(&dir, &secret);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(after.is_err(), "a device taken off the list still signs in");
    }

    #[test]
    fn a_waiting_row_that_holds_a_secret_instead_of_a_device_id_hands_nothing_out() {
        let dir = home("secret-row");
        let (pairing, code) = ask_to_pair(&dir, "Tablet", "100.64.0.7").unwrap();
        approve_code(&dir, &code, Level::Write).unwrap();
        let held = "ab".repeat(32);
        let mut book = read_the_book(&dir).unwrap();
        book.paired[0].secret_sha256 = crate::events::log::sha256_hex(held.as_bytes());
        book.waiting[0].handed = Some(held.clone());
        write_the_book(&dir, &book).unwrap();
        let polled = approval_for(&dir, &pairing);

        let (second, second_code) = ask_to_pair(&dir, "Phone", "100.64.0.8").unwrap();
        approve_code(&dir, &second_code, Level::Write).unwrap();
        let control = approval_for(&dir, &second);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(polled, Err(NOT_PAIRED.to_string()), "a waiting row holding a raw secret was honored");
        assert!(matches!(control, Ok(Some(_))), "the control: a waiting row naming its device id is handed nothing: {control:?}");
    }

    #[test]
    fn a_row_with_no_level_is_not_paired_and_is_not_written_away() {
        let dir = home("no-level");
        std::fs::write(
            book_path(&dir),
            serde_json::json!({"paired": [{"id": "abc", "label": "Old", "secret_sha256": "x", "paired_at": 1, "last_seen": 0}], "waiting": []}).to_string(),
        )
        .unwrap();
        assert_eq!(still_paired(&dir, "abc"), Ok(false), "a row with no level signed in");
        let (_, code) = ask_to_pair(&dir, "New", "100.64.0.9").unwrap();
        approve_code(&dir, &code, Level::Read).unwrap();
        let kept = std::fs::read_to_string(book_path(&dir)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(kept.contains("\"abc\""), "a row with no level was deleted when the list was written:\n{kept}");
    }

    #[test]
    fn a_device_unused_for_thirty_days_is_no_longer_paired() {
        let dir = home("unused");
        let (pairing, code) = ask_to_pair(&dir, "Tablet", "100.64.0.7").unwrap();
        approve_code(&dir, &code, Level::Write).unwrap();
        let secret = approval_for(&dir, &pairing).unwrap().expect("a secret").secret().unwrap().to_string();
        let id = signs_in(&dir, &secret).expect("the control: a device used today signs in");
        let mut book = read_the_book(&dir).unwrap();
        book.paired[0].last_seen = now() - INACTIVE_AFTER_SECS - 60;
        book.paired[0].paired_at = now() - INACTIVE_AFTER_SECS - 120;
        write_the_book(&dir, &book).unwrap();
        let unused = signs_in(&dir, &secret);
        let still = still_paired(&dir, &id);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(unused, Err(UNUSED_TOO_LONG.to_string()), "a device unused for 30 days signed in");
        assert_eq!(still, Ok(false), "a device unused for 30 days was still paired");
    }

    #[test]
    fn a_launch_page_is_kept_at_write_at_most_and_an_unused_device_is_dropped_when_one_is_added() {
        let dir = home("launch-paired");
        let first = pair_a_launch_page(&dir, "Old browser", Level::Write, &"a".repeat(64), None).unwrap();
        let mut book = read_the_book(&dir).unwrap();
        book.paired[0].last_seen = now() - INACTIVE_AFTER_SECS - 60;
        book.paired[0].paired_at = now() - INACTIVE_AFTER_SECS - 120;
        book.home_device = Some(first.clone());
        write_the_book(&dir, &book).unwrap();
        let second = pair_a_launch_page(&dir, "Browser on the machine", Level::Admin, &"b".repeat(64), None).unwrap();
        let book = read_the_book(&dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let ids: Vec<&str> = book.paired.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(ids, vec![second.as_str()], "a device unused for 30 days was kept when a launch page was paired");
        assert_eq!(book.home_device, None, "the home device still names a device that was dropped");
        assert_eq!(book.paired[0].level, Level::Admin, "a launch-authorized browser was not kept as an approved full-access device");
    }

    #[test]
    fn a_list_that_cannot_be_read_counts_as_locked_down() {
        let dir = home("unreadable-lockdown");
        std::fs::write(book_path(&dir), "not json").unwrap();
        let locked = locked_down(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(locked, "an unreadable list of devices let every device through as if nothing were locked");
    }

    #[test]
    fn a_lockdown_holds_until_it_is_lifted() {
        let dir = home("lockdown");
        assert!(!locked_down(&dir));
        lock_down(&dir).unwrap();
        let held = locked_down(&dir);
        lift_the_lockdown(&dir).unwrap();
        let lifted = !locked_down(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(held && lifted);
    }

    #[test]
    fn a_lockdown_read_by_its_stamp_sees_every_change_and_rereads_nothing_unchanged() {
        let dir = home("lockdown-stamp");
        let reads = || BOOK_READS.with(std::cell::Cell::get);
        let open = locked_down_unless_unchanged(&dir);
        let before = reads();
        let open_again = locked_down_unless_unchanged(&dir);
        let unchanged_reads = reads() - before;
        lock_down(&dir).unwrap();
        let held = locked_down_unless_unchanged(&dir);
        let held_again = locked_down_unless_unchanged(&dir);
        lift_the_lockdown(&dir).unwrap();
        let lifted = !locked_down_unless_unchanged(&dir);
        std::fs::write(book_path(&dir), "not json").unwrap();
        let unreadable = locked_down_unless_unchanged(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!open && !open_again, "the control failed: a home with no lockdown read as locked down");
        assert!(held && held_again, "a lockdown written after the last read was not seen");
        assert!(lifted, "a lifted lockdown was still read as held");
        assert!(unreadable, "an unreadable list of devices read as no lockdown");
        assert_eq!(unchanged_reads, 0, "an unchanged list of devices was read and parsed again");
    }

    #[test]
    fn a_label_a_requester_sends_carries_no_control_characters() {
        let dir = home("label");
        ask_to_pair(&dir, "Tablet\x1b]0;owned\x07\x1b[2J\u{202e}gnirts", "100.64.0.7").unwrap();
        let book = read_the_book(&dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let label = &book.waiting[0].label;
        assert!(!label.chars().any(|ch| ch.is_control() || ch == '\u{202e}'), "{label:?}");
        assert!(label.starts_with("Tablet"), "the control: the printable part was lost: {label:?}");
    }

    #[test]
    fn one_address_cannot_take_every_waiting_place() {
        let dir = home("flood");
        let from_one: Vec<_> = (0..4).map(|_| ask_to_pair(&dir, "Flood", "100.64.0.66").is_ok()).collect();
        let another = ask_to_pair(&dir, "Tablet", "100.64.0.7");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(from_one, [true, false, false, false], "one address took more than its one waiting place");
        assert!(another.is_ok(), "the control: a second device could not ask while one address was refused");
    }

    #[test]
    fn a_code_nobody_is_waiting_with_approves_nothing() {
        let dir = home("unknown-code");
        let (_, code) = ask_to_pair(&dir, "Phone", "100.64.0.8").unwrap();
        let wrong = if code.starts_with('A') { "CCCC-CCCC" } else { "AAAA-AAAA" };
        let refused = approve_code(&dir, wrong, Level::Write);
        let book = read_the_book(&dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(refused.is_err());
        assert!(book.paired.is_empty(), "a wrong code paired a device");
    }

    #[test]
    fn a_pairing_left_waiting_past_its_ten_minutes_lapses() {
        let dir = home("lapsed");
        let (pairing, code) = ask_to_pair(&dir, "Laptop", "100.64.0.9").unwrap();
        let mut book = read_the_book(&dir).unwrap();
        book.waiting[0].made_at -= PAIRING_LIFETIME_SECS + 1;
        write_the_book(&dir, &book).unwrap();
        let approved = approve_code(&dir, &code, Level::Write);
        let polled = approval_for(&dir, &pairing);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(approved.is_err() && polled.is_err(), "a lapsed code was still taken");
    }
}

#[cfg(test)]
mod durable_values {
    use super::*;
    #[test]
    fn a_pairing_is_not_written_when_the_clock_cannot_time_its_lifetime() {
        let root=crate::storage::scratch::root().join(format!("pairing-before-epoch-{}",crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let bad=ask_to_pair_at(&root,"Phone","100.64.0.8",std::time::UNIX_EPOCH-std::time::Duration::from_secs(1));
        let written=read_the_book(&root).unwrap().waiting.len();
        let good=ask_to_pair(&root,"Phone","100.64.0.8");
        std::fs::remove_dir_all(root).unwrap();
        assert!(bad.is_err() && written==0,"a clock before the epoch was replaced with zero and a pairing whose timer could stay at zero was written");
        assert!(good.is_ok(),"a normal clock could not request a pairing");
    }

    #[test]
    fn a_clock_step_back_does_not_give_a_device_an_unbounded_pairing_lifetime() {
        let root = crate::storage::scratch::root().join(format!("paired-clock-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        crate::daemon::credentials::set_a_one_round_password(&root);
        let (_, code) = ask_to_pair(&root, "Phone", "100.64.0.8").unwrap();
        approve_code(&root, &code, Level::Write).unwrap();
        let mut book = read_the_book(&root).unwrap();
        book.paired[0].last_seen = now() + INACTIVE_AFTER_SECS * 2;
        write_the_book(&root, &book).unwrap();
        let reopened = read_the_book(&root).unwrap();
        assert!(unused_too_long(&reopened.paired[0], now()), "a paired device dated ahead of the clock could stay paired beyond thirty days");
        std::fs::remove_dir_all(root).unwrap();
    }


    #[test]
    fn a_pairing_from_before_a_clock_rollback_cannot_be_approved() {
        let root = crate::storage::scratch::root().join(format!("pairing-clock-{}-{}", std::process::id(), crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        crate::daemon::credentials::set_a_one_round_password(&root);
        let (_, code) = ask_to_pair(&root, "Phone", "100.64.0.8").unwrap();
        let mut book = read_the_book(&root).unwrap();
        book.waiting[0].made_at = now() + PAIRING_LIFETIME_SECS * 2;
        write_the_book(&root, &book).unwrap();
        let approved = approve_code(&root, &code, Level::Write);
        std::fs::remove_dir_all(root).unwrap();
        assert!(approved.is_err(), "a clock rollback extended the pairing code beyond ten minutes");
    }

    #[test]
    fn no_device_is_paired_at_full_access_before_the_user_password_exists() {
        let dir = crate::storage::scratch::root().join(format!("devices-no-password-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (_, code) = ask_to_pair(&dir, "Phone", "100.64.0.8").unwrap();
        let approved = approve_code(&dir, &code, Level::Admin);
        let launched = pair_a_launch_page(&dir, "Browser on the phone", Level::Admin, &"c".repeat(64), None);
        let paired_without = read_the_book(&dir).unwrap().paired.len();
        let still_waiting = read_the_book(&dir).unwrap().waiting.iter().any(|row| row.code == as_typed(&code) && row.handed.is_none());
        crate::daemon::credentials::set_a_one_round_password(&dir);
        let approved_after = approve_code(&dir, &code, Level::Admin);
        let launched_after = pair_a_launch_page(&dir, "Browser on the phone", Level::Admin, &"c".repeat(64), None);
        let paired_after = read_the_book(&dir).unwrap().paired.len();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(approved, Err(NO_PASSWORD_TO_GUARD_IT.to_string()), "a code was approved at full access while no user password existed");
        assert_eq!(launched, Err(NO_PASSWORD_TO_GUARD_IT.to_string()), "a launch page was paired at full access while no user password existed");
        assert_eq!(paired_without, 0, "a refused pairing still wrote a device record");
        assert!(still_waiting, "a refused approval spent the waiting code, so the operator cannot approve it once the password is set");
        assert!(approved_after.is_ok() && launched_after.is_ok() && paired_after == 2, "the control failed: pairing after the password was set did not work: {approved_after:?} {launched_after:?} {paired_after}");
    }

}

#[cfg(test)]
mod regular_file_gate {
    use super::*;
    use crate::storage::atomic::regular_file_tests::{check, relocated};

    #[test]
    fn paired_devices_refuse_a_fifo() {
        check(b"{}", |path| {
            let home = path.parent().unwrap();
            relocated(path, &book_path(home), || read_the_book(home).map(|book| assert!(book.paired.is_empty())))
        });
    }

}
