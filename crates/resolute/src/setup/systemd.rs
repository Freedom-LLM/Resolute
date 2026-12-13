use std::io;
use std::path::{Path, PathBuf};

use super::prompt::Prompt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step2 {
    Enabled { units: Vec<PathBuf> },
    Declined,
    NoSystemd,
    AlreadyAnswered,
}

pub fn user_unit_dir() -> Result<PathBuf, String> {
    let xdg = std::env::var_os("XDG_CONFIG_HOME").filter(|dir| Path::new(dir).is_absolute());
    if xdg.is_some() { return unit_dir_from(xdg, None); }
    unit_dir_from(None, home_dir())
}

pub fn unit_dir_from(xdg_config_home: Option<std::ffi::OsString>, home: Option<PathBuf>) -> Result<PathBuf, String> {
    let config = xdg_config_home.map(PathBuf::from).filter(|dir| dir.is_absolute())
        .or_else(|| home.filter(|home| home.is_absolute()).map(|home| home.join(".config")))
        .ok_or_else(|| "The account's home directory could not be resolved from HOME, the password database or /usr/bin/getent or /bin/getent. The operator sets HOME or XDG_CONFIG_HOME to the account's absolute directory, or repairs the account lookup and getent installation, before installing user services. No relative service directory was selected.".to_string())?;
    Ok(config.join("systemd").join("user"))
}

fn home_dir() -> Option<PathBuf> {
    crate::storage::account::current_home().ok()
}

fn as_an_exec_word(path: &Path) -> String {
    let raw = path.display().to_string();
    let held = raw.replace('%', "%%").replace('$', "$$");
    match raw.chars().any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '\\' | ';')) {
        true => format!("\"{}\"", held.replace('\\', "\\\\").replace('"', "\\\"")),
        false => held,
    }
}

pub fn first_exec_word(command: &str) -> Option<PathBuf> {
    let command = command.trim_start();
    let word = match command.strip_prefix('"') {
        Some(quoted) => {
            let mut word = String::new();
            let mut chars = quoted.chars();
            loop {
                match chars.next()? {
                    '"' => break,
                    '\\' => word.push(chars.next()?),
                    other => word.push(other),
                }
            }
            word
        }
        None => command.split_whitespace().next()?.to_string(),
    };
    Some(PathBuf::from(word.replace("$$", "$").replace("%%", "%")))
}

fn as_an_environment_word(name: &str, value: &Path) -> String {
    let held = format!("{name}={}", value.display())
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    format!("\"{held}\"")
}

pub fn unit_name_for(layout: &crate::storage::Layout) -> String {
    let root = layout.root();
    let the_default = home_dir().map(|home| home.join(".resolute"));
    let is_the_default = the_default.as_deref().is_some_and(|default| {
        default == root
            || matches!(
                (std::fs::canonicalize(default), std::fs::canonicalize(root)),
                (Ok(one), Ok(other)) if one == other
            )
    });
    match is_the_default {
        true => "resolute".to_string(),
        false => {
            let digest = crate::events::log::sha256_hex(root.display().to_string().as_bytes());
            format!("resolute-{}", digest.chars().take(8).collect::<String>())
        }
    }
}

pub const SYSTEM_UNIT_DIRS: [&str; 2] = ["/etc/systemd/user", "/usr/lib/systemd/user"];

pub fn unit_search(user_unit_dir: &Path) -> Vec<PathBuf> {
    std::iter::once(user_unit_dir.to_path_buf())
        .chain(SYSTEM_UNIT_DIRS.iter().map(PathBuf::from))
        .collect()
}

pub fn find_unit(search: &[PathBuf], files: &[&str]) -> Option<PathBuf> {
    files
        .iter()
        .flat_map(|file| search.iter().map(move |dir| dir.join(file)))
        .find(|unit| unit.is_file())
}

pub fn starts_at_login_already(host: &dyn SystemdHost, unit_dir: &Path, unit: &str) -> bool {
    let files = [format!("{unit}.socket"), format!("{unit}.service")];
    find_unit(&host.unit_search(unit_dir), &files.iter().map(String::as_str).collect::<Vec<_>>()).is_some()
        && host.starts_at_login(unit)
}


pub trait SystemdHost {
    fn detected(&self) -> bool;
    fn binary_path(&self) -> PathBuf;
    fn enable(&self, unit_dir: &Path, units: &[String], start_now: bool) -> Result<(), String>;
    fn disable(&self, unit: &str) -> Result<(), String> {
        Err(format!("this host cannot switch {unit}.socket off"))
    }
    fn starts_at_login(&self, unit: &str) -> bool;
    fn enabled_for_login(&self, unit: &str) -> Option<String> {
        self.starts_at_login(unit).then(|| format!("{unit}.socket and {unit}.service"))
    }
    fn service_starts_at_login(&self, unit: &str) -> bool {
        self.starts_at_login(unit)
    }
    fn service_enablement(&self, _unit: &str) -> Option<String> {
        None
    }
    fn login_environment(&self) -> Option<String> {
        None
    }
    fn unit_search(&self, unit_dir: &Path) -> Vec<PathBuf> {
        unit_search(unit_dir)
    }
    fn socket_is_listening(&self, _unit: &str) -> bool {
        false
    }
    fn service_is_active(&self, _unit: &str) -> bool {
        false
    }
    fn main_pid(&self, _unit: &str) -> Option<u32> {
        None
    }
    fn invocation_id(&self, _unit: &str) -> Invocation {
        Invocation::Unreadable
    }
    fn linger(&self) -> Linger {
        Linger::Unknown("this host does not say".to_string())
    }
    fn enable_linger(&self) -> Result<(), String> {
        Err("this host cannot turn lingering on".to_string())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Linger {
    On,
    Off,
    Unknown(String),
}

pub const LINGER_ON: &str = "Lingering: on (starts at boot, runs after logout).";

pub fn linger_off(command: &str) -> String {
    format!("Lingering: off (stops at logout, does not start at boot). Turn on: `{command}` (refused: an administrator runs `sudo {command}`).")
}

pub fn linger_unknown(why: &str, command: &str) -> String {
    format!("Lingering: unknown ({why}). Without it the daemon stops at logout and does not start at boot. Check: `loginctl show-user $USER --property=Linger`. Turn on: `{command}`.")
}

pub fn linger_command() -> String {
    format!("loginctl enable-linger {}", crate::cli::operator_name())
}

fn linger_from_loginctl() -> Result<Linger, String> {
    let uid = unsafe { libc::getuid() }.to_string();
    let out = std::process::Command::new("loginctl")
        .args(["show-user", &uid, "--property=Linger", "--value"])
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|why| format!("loginctl could not be run: {why}"))?;
    match String::from_utf8_lossy(&out.stdout).trim() {
        "yes" => Ok(Linger::On),
        "no" => Ok(Linger::Off),
        said if out.status.success() => Err(format!("loginctl answered `{said}`")),
        _ => Err(format!("loginctl refused: {}", String::from_utf8_lossy(&out.stderr).trim())),
    }
}

pub struct RealHost;

impl SystemdHost for RealHost {
    fn login_environment(&self) -> Option<String> {
        std::process::Command::new("systemctl")
            .args(["--user", "show-environment"])
            .stdin(std::process::Stdio::null())
            .output()
            .ok()
            .filter(|out| out.status.success())
            .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
    }

    fn detected(&self) -> bool {
        which("systemctl").is_some() && Path::new("/run/systemd/system").is_dir()
    }

    fn binary_path(&self) -> PathBuf {
        std::env::current_exe().unwrap_or_else(|_| PathBuf::from("resolute"))
    }

    fn enable(&self, _unit_dir: &Path, units: &[String], start_now: bool) -> Result<(), String> {
        run_systemctl(&["daemon-reload"])?;
        let now: &[&str] = if start_now { &["--now"] } else { &[] };
        let args: Vec<&str> = std::iter::once("enable").chain(now.iter().copied()).chain(units.iter().map(String::as_str)).collect();
        run_systemctl(&args)
    }

    fn disable(&self, unit: &str) -> Result<(), String> {
        run_systemctl(&["disable", &format!("{unit}.socket"), &format!("{unit}.service")])
    }

    fn socket_is_listening(&self, unit: &str) -> bool {
        socket_is_listening(unit)
    }

    fn service_is_active(&self, unit: &str) -> bool {
        run_systemctl(&["is-active", "--quiet", &format!("{unit}.service")]).is_ok()
    }

    fn main_pid(&self, unit: &str) -> Option<u32> {
        let output = std::process::Command::new("systemctl")
            .args(["--user", "show", "--property=MainPID", "--value", &format!("{unit}.service")])
            .stdin(std::process::Stdio::null())
            .output()
            .ok()?;
        String::from_utf8_lossy(&output.stdout).trim().parse::<u32>().ok().filter(|pid| *pid > 0)
    }

    fn invocation_id(&self, unit: &str) -> Invocation {
        let Ok(output) = std::process::Command::new("systemctl")
            .args(["--user", "show", "--property=InvocationID", "--value", &format!("{unit}.service")])
            .stdin(std::process::Stdio::null())
            .output()
        else {
            return Invocation::Unreadable;
        };
        let said = String::from_utf8_lossy(&output.stdout).trim().to_string();
        match (output.status.success(), said.is_empty()) {
            (false, _) => Invocation::Unreadable,
            (true, true) => Invocation::None,
            (true, false) => Invocation::Is(said),
        }
    }

    fn starts_at_login(&self, unit: &str) -> bool {
        self.enabled_for_login(unit).is_some()
    }

    fn linger(&self) -> Linger {
        linger_from_loginctl().unwrap_or_else(Linger::Unknown)
    }

    fn enable_linger(&self) -> Result<(), String> {
        let out = std::process::Command::new("loginctl")
            .arg("enable-linger")
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|why| format!("loginctl could not be run: {why}"))?;
        match out.status.success() {
            true => Ok(()),
            false => Err(String::from_utf8_lossy(&out.stderr).trim().to_string()),
        }
    }

    fn enabled_for_login(&self, unit: &str) -> Option<String> {
        let enabled: Vec<String> = ["socket", "service"]
            .iter()
            .map(|kind| format!("{unit}.{kind}"))
            .filter(|named| run_systemctl(&["is-enabled", "--quiet", named]).is_ok())
            .collect();
        (!enabled.is_empty()).then(|| enabled.join(" and "))
    }

    fn service_starts_at_login(&self, unit: &str) -> bool {
        self.service_enablement(unit).as_deref() == Some("enabled")
    }

    fn service_enablement(&self, unit: &str) -> Option<String> {
        let output = std::process::Command::new("systemctl")
            .args(["--user", "is-enabled", &format!("{unit}.service")])
            .stdin(std::process::Stdio::null())
            .output()
            .ok()?;
        let state = String::from_utf8_lossy(&output.stdout).lines().next().unwrap_or_default().trim().to_string();
        match state.is_empty() {
            false => Some(state),
            true => output.status.success().then(|| "enabled".to_string()),
        }
    }
}

pub fn managing_unit(layout: &crate::storage::Layout) -> Option<String> {
    managing_unit_on(&RealHost, &user_unit_dir().ok()?, layout)
}

pub fn managing_unit_on(host: &dyn SystemdHost, unit_dir: &Path, layout: &crate::storage::Layout) -> Option<String> {
    let unit = unit_name_for(layout);
    let files = [format!("{unit}.socket"), format!("{unit}.service")];
    (host.detected()
        && find_unit(&host.unit_search(unit_dir), &files.iter().map(String::as_str).collect::<Vec<_>>()).is_some()
        && (host.socket_is_listening(&unit) || host.starts_at_login(&unit)))
    .then_some(unit)
}

pub fn runs_the_daemon(layout: &crate::storage::Layout, live: Option<u32>) -> Option<String> {
    runs_the_daemon_on(&RealHost, &user_unit_dir().ok()?, layout, live)
}

pub fn runs_the_daemon_on(host: &dyn SystemdHost, unit_dir: &Path, layout: &crate::storage::Layout, live: Option<u32>) -> Option<String> {
    let unit = managing_unit_on(host, unit_dir, layout)?;
    match live {
        None => Some(unit),
        Some(pid) => (host.service_is_active(&unit) || host.main_pid(&unit) == Some(pid)).then_some(unit),
    }
}

pub fn waiting_unit(layout: &crate::storage::Layout) -> Option<String> {
    waiting_unit_on(&RealHost, &user_unit_dir().ok()?, layout)
}

pub fn waiting_unit_on(host: &dyn SystemdHost, unit_dir: &Path, layout: &crate::storage::Layout) -> Option<String> {
    managing_unit_on(host, unit_dir, layout).filter(|unit| host.socket_is_listening(unit))
}

pub fn a_start_systemd_should_make(under_systemd: bool, waiting: Option<String>, live: bool) -> Option<String> {
    waiting.filter(|_| !under_systemd && !live)
}

pub fn how_to_stop(waiting: Option<&str>) -> String {
    match waiting {
        Some(unit) => format!("Stop it, and the socket systemd listens on for it, with `systemctl --user stop {unit}.socket {unit}.service`"),
        None => "Stop it with `resolute daemon stop`".to_string(),
    }
}

pub fn socket_is_listening(unit: &str) -> bool {
    run_systemctl(&["is-active", "--quiet", &format!("{unit}.socket")]).is_ok()
}

pub fn systemctl_user(args: &[&str]) -> Result<(), String> {
    run_systemctl(args)
}

fn run_systemctl(args: &[&str]) -> Result<(), String> {
    let output = std::process::Command::new("systemctl")
        .arg("--user")
        .args(args)
        .output()
        .map_err(|err| format!("could not run systemctl: {err}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

fn which(program: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|dir| dir.join(program))
            .find(|candidate| candidate.is_file())
    })
}

pub(crate) fn a_path_a_unit_may_carry(shell: Option<std::ffi::OsString>) -> (Result<std::ffi::OsString, String>, Vec<String>) {
    let Some(shell) = shell.filter(|path| !path.is_empty()) else {
        return (Err("this shell has no PATH set".to_string()), Vec::new());
    };
    if shell.to_string_lossy().chars().any(char::is_control) {
        return (Err("this shell's PATH holds a control character, which a systemd unit cannot carry".to_string()), Vec::new());
    }
    let (kept, left_out): (Vec<PathBuf>, Vec<PathBuf>) = std::env::split_paths(&shell).partition(|entry| entry.is_absolute());
    let left_out = left_out.iter().map(|entry| match entry.as_os_str().is_empty() {
        true => "an empty entry".to_string(),
        false => format!("`{}`", entry.display()),
    }).collect();
    match std::env::join_paths(&kept) {
        Ok(path) if !kept.is_empty() => (Ok(path), left_out),
        Ok(_) => (Err("this shell's PATH holds no absolute directory".to_string()), left_out),
        Err(why) => (Err(format!("this shell's PATH could not be written back as one ({why})")), left_out),
    }
}

pub(crate) fn path_a_login_unit_carries(unit_dir: &Path, layout: &crate::storage::Layout) -> Option<String> {
    let unit = crate::storage::atomic::read_regular_text(unit_dir.join(format!("{}.service", unit_name_for(layout)))).ok()?;
    unit.lines().find_map(|line| {
        let held = line.trim().strip_prefix("Environment=\"PATH=")?.strip_suffix('"')?;
        Some(held.replace("%%", "%").replace("\\\"", "\"").replace("\\\\", "\\"))
    })
}

fn variables_the_configuration_needs(layout: &crate::storage::Layout, host: &dyn SystemdHost) -> Result<Vec<String>, String> {
    let text = match crate::storage::atomic::read_regular_text(layout.config()) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => return Err(format!("{} could not be read ({err})", layout.config().display())),
    };
    let text = match text.parse::<toml_edit::DocumentMut>() {
        Ok(document) => {
            let mut values = Vec::new();
            strings_in(document.as_item(), &mut values);
            values.join("\n")
        }
        Err(_) => text.lines().filter(|line| !line.trim_start().starts_with('#')).collect::<Vec<_>>().join("\n"),
    };
    let login = host.login_environment().unwrap_or_default();
    let mut names: Vec<String> = text
        .split("${")
        .skip(1)
        .filter_map(|rest| rest.split_once('}').map(|(name, _)| name.to_string()))
        .filter(|name| !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .filter(|name| {
            !login.lines().any(|line| line.split_once('=').is_some_and(|(held, value)| held == name && !value.is_empty()))
        })
        .collect();
    names.sort();
    names.dedup();
    Ok(names)
}

pub fn stopped_until(unit: &str, enabled_for_login: Option<&str>) -> String {
    let stopped = format!("systemd was asked to stop {unit}.service and {unit}.socket, and no daemon is running now.");
    match enabled_for_login {
        Some(enabled) => {
            let back = match enabled.split(" and ").any(|named| named == format!("{unit}.service")) {
                true => format!("`systemctl --user start {unit}.service` puts systemd back in charge and starts the daemon now"),
                false => format!("`systemctl --user start {unit}.socket` puts systemd back in charge now"),
            };
            format!("{stopped} This lasts until systemd's user manager next starts for this account, at your next login or, where lingering is on, at the next boot, when the enabled {enabled} starts it again; `systemctl --user disable {unit}.socket {unit}.service` keeps it off past that. Until then `resolute run` starts a daemon directly when it needs one, and {back}.")
        }
        None => format!("{stopped} Neither {unit}.socket nor {unit}.service is enabled for login, so it stays stopped until `resolute run` starts a daemon directly or `systemctl --user start {unit}.socket` puts systemd back in charge."),
    }
}

pub fn enabled_until_the_next_boot(unit: &str) -> String {
    format!("{unit}.service is enabled-runtime: forgotten at the next boot. Keep it: `systemctl --user enable {unit}.service`")
}

fn a_unit_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@'))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Invocation {
    Is(String),
    None,
    Unreadable,
}

static STARTED_BY_ITS_UNIT: std::sync::Mutex<Option<(PathBuf, bool)>> = std::sync::Mutex::new(None);

pub fn started_by_its_unit(layout: &crate::storage::Layout) -> bool {
    let mut known = STARTED_BY_ITS_UNIT.lock().unwrap_or_else(|why| why.into_inner());
    if let Some((root, started)) = known.as_ref()
        && root == layout.root()
    {
        return *started;
    }
    let started = started_by_its_unit_on(&RealHost, layout, std::env::var("INVOCATION_ID").ok().as_deref(), std::env::var("RESOLUTE_UNIT").ok().as_deref());
    *known = Some((layout.root().to_path_buf(), started));
    started
}

pub fn started_by_its_unit_on(host: &dyn SystemdHost, layout: &crate::storage::Layout, invocation: Option<&str>, named: Option<&str>) -> bool {
    let Some(invocation) = invocation.map(str::trim).filter(|id| !id.is_empty()) else { return false };
    let named = named.filter(|name| a_unit_name(name));
    let mut units: Vec<&str> = named.into_iter().collect();
    let managing = unit_name_for(layout);
    if !units.contains(&managing.as_str()) { units.push(&managing); }
    units.into_iter().any(|unit| match host.invocation_id(unit) {
        Invocation::Is(its_own) => its_own == invocation,
        Invocation::Unreadable => named == Some(unit),
        Invocation::None => false,
    })
}

pub fn a_unit_start_beside_a_live_daemon(under_systemd: bool, unit: Option<&str>, layout: &crate::storage::Layout) -> Option<String> {
    let unit = unit.filter(|_| under_systemd)?;
    let unit = match a_unit_name(unit) {
        true => unit.to_string(),
        false => unit_name_for(layout),
    };
    match crate::daemon::pidfile::daemon_at(&layout.pid()) {
        crate::daemon::pidfile::Daemon::Live(pid) => Some(format!(
            "{unit}.service did not start a daemon: one systemd did not start is already running on {} (pid {pid}), and it keeps serving. This start ends without a failure so systemd does not retry it. To hand that daemon to systemd, run `resolute daemon stop`, then `systemctl --user start {unit}.service`.",
            layout.root().display()
        )),
        _ => None,
    }
}

fn why_not_start_it_now(host: &dyn SystemdHost, layout: &crate::storage::Layout, unit: &str) -> Option<String> {
    match crate::daemon::pidfile::daemon_at(&layout.pid()) {
        crate::daemon::pidfile::Daemon::NotRunning => None,
        crate::daemon::pidfile::Daemon::Live(pid) if host.service_is_active(unit) || host.main_pid(unit) == Some(pid) => None,
        crate::daemon::pidfile::Daemon::Live(pid) => Some(format!("a daemon started outside systemd is running on this home now (pid {pid})")),
        crate::daemon::pidfile::Daemon::CannotTell(why) => Some(format!("whether a daemon is running on this home now cannot be told ({why})")),
    }
}

fn strings_in(item: &toml_edit::Item, into: &mut Vec<String>) {
    match item {
        toml_edit::Item::Value(value) => value_strings(value, into),
        toml_edit::Item::Table(table) => table.iter().for_each(|(_, item)| strings_in(item, into)),
        toml_edit::Item::ArrayOfTables(tables) => tables.iter().for_each(|table| table.iter().for_each(|(_, item)| strings_in(item, into))),
        toml_edit::Item::None => {}
    }
}

fn value_strings(value: &toml_edit::Value, into: &mut Vec<String>) {
    match value {
        toml_edit::Value::String(text) => into.push(text.value().clone()),
        toml_edit::Value::Array(items) => items.iter().for_each(|item| value_strings(item, into)),
        toml_edit::Value::InlineTable(table) => table.iter().for_each(|(_, item)| value_strings(item, into)),
        _ => {}
    }
}

const SERVICE: &str = include_str!("../../packaging/systemd/resolute.service");
const SOCKET: &str = include_str!("../../packaging/systemd/resolute.socket");

pub const NO_USER_MANAGER: &str = "No systemd user manager: no unit was written; nothing starts Resolute at login. Start: resolute daemon start";

fn say_lingering(p: &mut dyn Prompt, host: &dyn SystemdHost) {
    let command = linger_command();
    match host.linger() {
        Linger::On => p.say(LINGER_ON),
        Linger::Unknown(why) => p.say(&linger_unknown(&why, &command)),
        Linger::Off => {
            p.say(&linger_off(&command));
            if !p.confirm("Turn lingering on now?", false).unwrap_or(false) {
                return;
            }
            match host.enable_linger() {
                Ok(()) if host.linger() == Linger::On => p.say("Lingering: now on (starts at boot, runs after logout)."),
                Ok(()) => p.say(&format!("Lingering: still off after `loginctl enable-linger`. Fix: an administrator runs `sudo {command}`.")),
                Err(why) => p.say(&format!("Lingering: `loginctl enable-linger` refused ({why}). Fix: an administrator runs `sudo {command}`.")),
            }
        }
    }
}

pub fn run(
    p: &mut dyn Prompt,
    host: &dyn SystemdHost,
    unit_dir: &Path,
    layout: &crate::storage::Layout,
) -> io::Result<Step2> {
    if !host.detected() {
        return Ok(Step2::NoSystemd);
    }

    p.say("");
    p.say("Step 2: start at login");

    let unit = unit_name_for(layout);
    let already = starts_at_login_already(host, unit_dir, &unit);
    if !p.confirm("Start Resolute automatically on login?", already)? {
        if already {
            match host.disable(&unit) {
                Ok(()) if host.starts_at_login(&unit) => p.say(&format!("Resolute still starts on login: systemd reports {unit}.socket or {unit}.service enabled globally. Fix: `sudo systemctl --global disable {unit}.socket {unit}.service`")),
                Ok(()) => p.say(&format!("Resolute no longer starts on login ({unit}.socket, {unit}.service disabled). A running daemon keeps running. Stop: resolute daemon stop")),
                Err(why) => p.say(&format!("Resolute still starts on login: disable failed ({why}). Fix: `systemctl --user disable {unit}.socket {unit}.service`")),
            }
        } else {
            p.say("Not enabled. Start: resolute daemon start");
        }
        return Ok(Step2::Declined);
    }

    std::fs::create_dir_all(unit_dir).map_err(|err| crate::storage::obstacle::with_its_repair(unit_dir, err))?;

    let exec = host.binary_path();
    for path in [&exec, &layout.socket()] {
        if path.display().to_string().chars().any(char::is_control) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "{} holds a control character a systemd unit cannot carry; no unit written. Start: resolute daemon start",
                    path.display()
                ),
            ));
        }
    }
    let unit = unit_name_for(layout);
    let (carried_path, left_out) = a_path_a_unit_may_carry(std::env::var_os("PATH"));
    let path_line = match &carried_path {
        Ok(path) => format!("\nEnvironment={}", as_an_environment_word("PATH", Path::new(path))),
        Err(_) => String::new(),
    };
    let service = SERVICE
        .replace(
            "ExecStart=/usr/bin/resolute daemon start",
            &format!(
                "ExecStart={} daemon start\nEnvironment={}{path_line}",
                as_an_exec_word(&exec),
                as_an_environment_word("RESOLUTE_HOME", layout.root())
            ),
        )
        .replace("Requires=resolute.socket", &format!("Requires={unit}.socket"))
        .replace("After=resolute.socket", &format!("After={unit}.socket"));
    let socket = SOCKET.replace(
        "ListenStream=%h/.resolute/resolute.sock",
        &format!("ListenStream={}", layout.socket().display().to_string().replace('%', "%%")),
    );

    let mut units = Vec::new();
    for (name, body) in [(format!("{unit}.service"), service), (format!("{unit}.socket"), socket)] {
        let path = unit_dir.join(name);
        if std::fs::read_to_string(&path).is_ok_and(|held| held == body) {
            units.push(path);
            continue;
        }
        if path.exists() {
            let backup = path.with_extension(format!(
                "{}.bak",
                path.extension().and_then(|e| e.to_str()).unwrap_or("")
            ));
            p.say(&format!("Backing up old systemd unit to {}. Replacing with new unit.", backup.display()));
            std::fs::copy(&path, &backup).map_err(|err| crate::storage::obstacle::with_its_repair(&backup, err))?;
        }
        crate::storage::atomic::write_replace(
            &path,
            body.as_bytes(),
            crate::storage::perms::Policy::default(),
            crate::storage::perms::Class::Shareable,
        )?;
        units.push(path);
    }

    match &carried_path {
        Ok(path) => p.say(&format!(
            "Unit PATH: {} (overrides one set in ~/.config/environment.d; after a PATH change, run resolute setup again).{}",
            path.to_string_lossy(),
            match left_out.is_empty() {
                true => String::new(),
                false => format!(" Left out (relative, model-writable): {}.", left_out.join(", ")),
            }
        )),
        Err(why) => p.say(&format!(
            "Unit PATH: none ({why}); systemd's default applies. Set: `PATH=<directories>` in ~/.config/environment.d/resolute.conf, then log out and in (the user manager reads it when it starts) and run `resolute daemon restart`"
        )),
    }

    match variables_the_configuration_needs(layout, host) {
        Ok(names) => for name in names {
            p.say(&format!(
                "The configuration reads ${name}, which a daemon started at login does not get; without it the configuration does not load. Fix: `{name}=<value>` in ~/.config/environment.d/resolute.conf, then `systemctl --user import-environment {name}`; or move the value into the secrets file."
            ));
        },
        Err(why) => p.say(&format!(
            "Variables the configuration reads: unknown ({why}). A daemon started at login does not get this shell's variables. For each: ~/.config/environment.d/resolute.conf, then `systemctl --user import-environment <NAME>`; or move the value into the secrets file."
        )),
    }

    let held_back = why_not_start_it_now(host, layout, &unit);
    let enable_command = format!(
        "systemctl --user enable{} {unit}.socket {unit}.service",
        if held_back.is_none() { " --now" } else { "" }
    );
    match host.enable(unit_dir, &[format!("{unit}.socket"), format!("{unit}.service")], held_back.is_none()) {
        Ok(()) => {
            match host.enabled_for_login(&unit) {
                Some(enabled) if host.service_starts_at_login(&unit) => {
                    p.say(&format!("Enabled: {enabled} (starts at every login)."));
                    match &held_back {
                        None if host.service_is_active(&unit) => p.say(&format!("Daemon: running under systemd now ({unit}.service).")),
                        None => p.say(&format!("Daemon: systemd does not report {unit}.service running. Check: `systemctl --user status {unit}.service`")),
                        Some(why) => p.say(&format!("Daemon: not started by systemd now ({why}). systemd takes over when its user manager next starts for this account and no daemon is running on this home then. Hand over now: `resolute daemon stop`, then `systemctl --user start {unit}.service`.")),
                    }
                    say_lingering(p, host);
                }
                Some(_) if host.service_enablement(&unit).as_deref() == Some("enabled-runtime") => p.say(&format!("{}.", enabled_until_the_next_boot(&unit))),
                Some(enabled) => p.say(&format!("Enabled: {enabled} but not {unit}.service; the daemon starts on the first command after login. Fix: `{enable_command}`. Check: `systemctl --user status {unit}.service`")),
                None => p.say(&format!("Enable: systemd does not report {unit}.socket or {unit}.service enabled. Fix: `{enable_command}`. Check: `systemctl --user status {unit}.service`")),
            }
            Ok(Step2::Enabled { units })
        }
        Err(err) => {
            p.say(&format!("Unit files written, but enabling failed: {err}"));
            match host.login_environment() {
                Some(_) => p.say(&format!("Fix: `{enable_command}`")),
                None => p.say(&format!("This login has no user session. Fix: an administrator runs `loginctl enable-linger $USER`, then `{enable_command}`. Start now: resolute daemon start")),
            }
            Ok(Step2::Enabled { units })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_account_configuration_never_selects_a_relative_service_directory() {
        let why = unit_dir_from(None, None).unwrap_err();
        assert!(why.contains("The operator") && why.contains("XDG_CONFIG_HOME") && why.contains("getent"));
        assert!(unit_dir_from(Some("relative".into()), None).is_err());
        assert_eq!(unit_dir_from(Some("/config".into()), None).unwrap(), PathBuf::from("/config/systemd/user"));
    }

    #[test]
    fn a_start_typed_beside_a_waiting_socket_is_handed_to_systemd() {
        assert_eq!(a_start_systemd_should_make(false, Some("resolute".into()), false).as_deref(), Some("resolute"), "a start typed while systemd waits on the socket starts a second daemon beside it");
        assert_eq!(a_start_systemd_should_make(true, Some("resolute".into()), false), None, "systemd's own start was handed back to systemd");
        assert_eq!(a_start_systemd_should_make(false, Some("resolute".into()), true), None, "a start beside a live daemon was handed to systemd");
        assert_eq!(a_start_systemd_should_make(false, None, false), None);
    }

    #[test]
    fn the_binary_a_unit_starts_reads_back_as_the_path_setup_wrote() {
        for path in ["/usr/bin/resolute", "/home/Account Holder/.local/bin/resolute", "/opt/a$b/resolute", "/opt/50%/resolute", "/opt/q\"uote/resolute", "/opt/back\\slash/resolute"] {
            let written = format!("{} daemon start", as_an_exec_word(Path::new(path)));
            assert_eq!(first_exec_word(&written), Some(PathBuf::from(path)), "`ExecStart={written}` does not read back as {path}");
        }
    }
    use crate::setup::prompt::Scripted;
    use std::cell::{Cell, RefCell};

    struct Host {
        present: bool,
        enabled: Cell<bool>,
        switched_on: RefCell<Vec<String>>,
        started_now: Cell<bool>,
        fail: bool,
        system: Option<PathBuf>,
        listening: bool,
        global: bool,
        active: bool,
        main: Option<u32>,
        session: bool,
    }

    impl Host {
        fn present() -> Host {
            Host {
                present: true,
                enabled: Cell::new(false),
                switched_on: RefCell::new(Vec::new()),
                started_now: Cell::new(false),
                fail: false,
                system: None,
                listening: false,
                global: false,
                active: false,
                main: None,
                session: true,
            }
        }
        fn absent() -> Host {
            Host {
                present: false,
                enabled: Cell::new(false),
                switched_on: RefCell::new(Vec::new()),
                started_now: Cell::new(false),
                fail: false,
                system: None,
                listening: false,
                global: false,
                active: false,
                main: None,
                session: false,
            }
        }
        fn failing() -> Host {
            Host {
                present: true,
                enabled: Cell::new(false),
                switched_on: RefCell::new(Vec::new()),
                started_now: Cell::new(false),
                fail: true,
                system: None,
                listening: false,
                global: false,
                active: false,
                main: None,
                session: true,
            }
        }
    }

    struct AcceptsAndDoesNothing;

    impl SystemdHost for AcceptsAndDoesNothing {
        fn detected(&self) -> bool {
            true
        }
        fn binary_path(&self) -> PathBuf {
            PathBuf::from("/home/op/.local/bin/resolute")
        }
        fn starts_at_login(&self, _unit: &str) -> bool {
            false
        }
        fn enable(&self, _unit_dir: &Path, _units: &[String], _start_now: bool) -> Result<(), String> {
            Ok(())
        }
    }

    #[test]
    fn enabling_says_what_systemd_reports_not_what_was_asked() {
        let dir = crate::storage::scratch::root().join(format!("systemd-accepts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let home = dir.join("home");
        let units = dir.join("units");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&units).unwrap();
        let mut yes = Scripted::new(&["y"]);
        let step = run(&mut yes, &AcceptsAndDoesNothing, &units, &crate::storage::Layout::at(&home)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(matches!(step, Step2::Enabled { .. }), "{}", yes.output());
        let said = yes.output();
        assert!(!said.contains("will start on login") && !said.contains("at every login"), "enable returned success and nothing is switched on, and setup promised a start at login: {said}");
        assert!(said.contains("does not report"), "{said}");

        let mut honest = Scripted::new(&["y"]);
        let host = Host::present();
        let dir = crate::storage::scratch::root().join(format!("systemd-honest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let home = dir.join("home");
        let units = dir.join("units");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&units).unwrap();
        run(&mut honest, &host, &units, &crate::storage::Layout::at(&home)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(honest.output().contains("at every login"), "the control failed: a host that switched the units on was not told so: {}", honest.output());
    }

    impl SystemdHost for Host {
        fn detected(&self) -> bool {
            self.present
        }
        fn binary_path(&self) -> PathBuf {
            PathBuf::from("/home/op/.local/bin/resolute")
        }
        fn starts_at_login(&self, _unit: &str) -> bool {
            self.enabled.get()
        }
        fn service_starts_at_login(&self, unit: &str) -> bool {
            let switched_on = self.switched_on.borrow();
            self.enabled.get() && (switched_on.is_empty() || switched_on.contains(&format!("{unit}.service")))
        }
        fn enable(&self, _unit_dir: &Path, units: &[String], start_now: bool) -> Result<(), String> {
            if self.fail {
                return Err("Failed to connect to bus".into());
            }
            self.enabled.set(true);
            self.switched_on.borrow_mut().extend(units.iter().cloned());
            self.started_now.set(start_now);
            Ok(())
        }
        fn disable(&self, _unit: &str) -> Result<(), String> {
            if !self.global {
                self.enabled.set(false);
            }
            Ok(())
        }
        fn unit_search(&self, unit_dir: &Path) -> Vec<PathBuf> {
            std::iter::once(unit_dir.to_path_buf()).chain(self.system.clone()).collect()
        }
        fn socket_is_listening(&self, _unit: &str) -> bool {
            self.listening
        }
        fn service_is_active(&self, _unit: &str) -> bool {
            self.active || self.started_now.get()
        }
        fn main_pid(&self, _unit: &str) -> Option<u32> {
            self.main
        }
        fn login_environment(&self) -> Option<String> {
            self.session.then(String::new)
        }
    }

    #[test]
    fn a_daemon_systemd_did_not_start_is_stopped_directly_even_where_a_unit_starts_at_login() {
        let (units, home) = dirs("not-systemds");
        let layout = crate::storage::Layout::at(&home);
        let packaged = units.with_file_name("usr-lib-systemd-user");
        std::fs::create_dir_all(&packaged).unwrap();
        let unit = unit_name_for(&layout);
        for kind in ["service", "socket"] {
            std::fs::write(packaged.join(format!("{unit}.{kind}")), "[Unit]\n").unwrap();
        }
        let own = Host { system: Some(packaged.clone()), ..Host::present() };
        own.enabled.set(true);
        assert_eq!(managing_unit_on(&own, &units, &layout), Some(unit.clone()), "the control failed: the enabled packaged unit is not on the wider search doctor and the update restart keep");
        assert_eq!(runs_the_daemon_on(&own, &units, &layout, Some(4242)), None, "a daemon `resolute run` started (pid 4242, the service inactive and not its main pid) is handed to systemd to stop, which stops nothing, and to restart, which starts a second daemon beside it");
        let active = Host { system: Some(packaged.clone()), active: true, ..Host::present() };
        active.enabled.set(true);
        assert_eq!(runs_the_daemon_on(&active, &units, &layout, Some(4242)), Some(unit.clone()), "a daemon whose service systemd says is active is not stopped through systemd, and the socket starts it again");
        let main = Host { system: Some(packaged.clone()), main: Some(4242), ..Host::present() };
        main.enabled.set(true);
        assert_eq!(runs_the_daemon_on(&main, &units, &layout, Some(4242)), Some(unit.clone()), "the daemon systemd started (its main pid) is not stopped through systemd");
        let armed = Host { system: Some(packaged.clone()), listening: true, ..Host::present() };
        assert_eq!(runs_the_daemon_on(&armed, &units, &layout, None), Some(unit.clone()), "with no daemon running, a listening socket is not stopped through systemd, so the next command starts the daemon again");
    }

    #[test]
    fn a_yes_switches_on_the_service_beside_the_socket_and_starts_it_now() {
        let (units, home) = dirs("service-and-socket");
        let host = Host::present();
        let mut yes = Scripted::new(&["y"]);
        let layout = crate::storage::Layout::at(&home);
        let unit = unit_name_for(&layout);
        run(&mut yes, &host, &units, &layout).unwrap();
        std::fs::remove_dir_all(units.parent().unwrap()).ok();
        let said = yes.output();
        let switched_on = host.switched_on.borrow().clone();
        assert!(switched_on.contains(&format!("{unit}.socket")), "the control failed: the socket was not switched on: {switched_on:?}\n{said}");
        assert!(switched_on.contains(&format!("{unit}.service")), "only the socket was switched on, so after a boot nothing runs the daemon or listens on the dashboard port until a command connects: {switched_on:?}\n{said}");
        assert!(host.started_now.get(), "the units were switched on for the next login only, and the daemon was not started now: {said}");
        assert!(said.contains("at every login") && said.contains("running under systemd now") && !said.contains("first command"), "{said}");
    }

    #[test]
    fn a_yes_beside_a_daemon_started_outside_systemd_starts_no_second_one() {
        let (units, home) = dirs("beside-a-terminal-daemon");
        let layout = crate::storage::Layout::at(&home);
        let unit = unit_name_for(&layout);
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(layout.pid(), std::process::id().to_string()).unwrap();
        let outside = Host::present();
        let mut yes = Scripted::new(&["y"]);
        run(&mut yes, &outside, &units, &layout).unwrap();
        let said = yes.output();
        let ours = Host { active: true, ..Host::present() };
        let mut again = Scripted::new(&["y"]);
        run(&mut again, &ours, &units, &layout).unwrap();
        std::fs::remove_dir_all(units.parent().unwrap()).ok();
        assert!(outside.switched_on.borrow().contains(&format!("{unit}.service")), "the service was not switched on for login beside a daemon started outside systemd: {said}");
        assert!(!outside.started_now.get(), "systemd was asked to start the daemon now while one started outside systemd holds this home, and a second one refuses and restarts in a loop: {said}");
        assert!(said.contains(&format!("pid {}", std::process::id())) && said.contains(&format!("`systemctl --user start {unit}.service`")) && said.contains("resolute daemon stop"), "{said}");
        assert!(ours.started_now.get(), "the control failed: a daemon systemd itself runs held back the start: {}", again.output());
        assert!(!said.contains("from your next login"), "with lingering on the user manager is already running and does not start the service at a login, so the next login does not hand the daemon to systemd: {said}");
        assert!(said.contains("next starts for this account") && said.contains("no daemon is running on this home then"), "the held-back start does not say when systemd takes the daemon over: {said}");
    }

    struct SocketOnly(Cell<bool>);

    impl SystemdHost for SocketOnly {
        fn detected(&self) -> bool {
            true
        }
        fn binary_path(&self) -> PathBuf {
            PathBuf::from("/home/op/.local/bin/resolute")
        }
        fn starts_at_login(&self, _unit: &str) -> bool {
            self.0.get()
        }
        fn enabled_for_login(&self, unit: &str) -> Option<String> {
            self.0.get().then(|| format!("{unit}.socket"))
        }
        fn service_starts_at_login(&self, _unit: &str) -> bool {
            false
        }
        fn enable(&self, _unit_dir: &Path, _units: &[String], _start_now: bool) -> Result<(), String> {
            self.0.set(true);
            Ok(())
        }
        fn linger(&self) -> Linger {
            Linger::On
        }
    }

    #[test]
    fn a_host_that_switches_on_only_the_socket_is_not_said_to_start_the_daemon_at_boot() {
        let (units, home) = dirs("socket-only");
        let layout = crate::storage::Layout::at(&home);
        let unit = unit_name_for(&layout);
        let mut yes = Scripted::new(&["y"]);
        run(&mut yes, &SocketOnly(Cell::new(false)), &units, &layout).unwrap();
        std::fs::remove_dir_all(units.parent().unwrap()).ok();
        let said = yes.output();
        assert!(!said.contains(LINGER_ON) && !said.contains("at every login"), "only the socket is enabled and setup says the daemon starts at login and at boot: {said}");
        assert!(said.contains(&format!("but not {unit}.service")) && said.contains(&format!("systemctl --user enable --now {unit}.socket {unit}.service")), "{said}");
    }

    #[test]
    fn a_stop_with_the_service_enabled_names_the_start_that_brings_the_daemon_back_now() {
        let both = stopped_until("resolute", Some("resolute.socket and resolute.service"));
        let socket = stopped_until("resolute", Some("resolute.socket"));
        assert!(both.contains("`systemctl --user start resolute.service` puts systemd back in charge and starts the daemon now"), "{both}");
        assert!(socket.contains("`systemctl --user start resolute.socket` puts systemd back in charge now") && !socket.contains("start resolute.service"), "the control failed: {socket}");
    }

    #[test]
    fn a_disable_systemd_accepted_while_the_unit_still_starts_at_login_is_not_called_off() {
        let (units, home) = dirs("global-enable");
        let host = Host { global: true, ..Host::present() };
        let mut yes = Scripted::new(&["y"]);
        let _ = run(&mut yes, &host, &units, &crate::storage::Layout::at(&home));
        assert!(host.enabled.get(), "the control failed: yes did not switch the start on login on: {}", yes.output());
        let mut p = Scripted::new(&["n"]);
        let _ = run(&mut p, &host, &units, &crate::storage::Layout::at(&home));
        let said = p.output();
        assert!(!said.contains("no longer starts on login"), "systemd still starts Resolute at login after the per-user disable, and setup said it no longer does: {said}");
        assert!(said.contains("still starts on login"), "setup did not say Resolute still starts on login after a disable that left it enabled: {said}");
    }

    #[test]
    fn a_daemon_a_packaged_socket_starts_is_managed_by_systemd_and_waits_on_it() {
        let (units, home) = dirs("package-managed");
        let layout = crate::storage::Layout::at(&home);
        let packaged = units.with_file_name("usr-lib-systemd-user");
        std::fs::create_dir_all(&packaged).unwrap();
        let unit = unit_name_for(&layout);
        for kind in ["service", "socket"] {
            std::fs::write(packaged.join(format!("{unit}.{kind}")), "[Unit]\n").unwrap();
        }
        let host = Host { system: Some(packaged.clone()), listening: true, ..Host::present() };
        assert_eq!(managing_unit_on(&host, &units, &layout), Some(unit.clone()), "a daemon the packaged socket starts is not taken as systemd's, so `daemon stop` stops it outside systemd and the socket starts it again on the next command");
        assert_eq!(waiting_unit_on(&host, &units, &layout), Some(unit.clone()), "a packaged socket that is listening is not named as waiting, so doctor calls the daemon stopped");
        let unlistened = Host { system: Some(packaged.clone()), ..Host::present() };
        unlistened.enabled.set(true);
        assert_eq!(managing_unit_on(&unlistened, &units, &layout), Some(unit.clone()), "a packaged unit that starts at login is not taken as systemd's while its socket is down");
        assert_eq!(waiting_unit_on(&unlistened, &units, &layout), None, "the control failed: a socket that is not listening was called waiting");
        let elsewhere = Host { listening: true, ..Host::present() };
        assert_eq!(managing_unit_on(&elsewhere, &units, &layout), None, "the control failed: with no unit anywhere on the search, systemd was said to manage the daemon");
    }

    #[test]
    fn a_unit_a_package_installed_and_the_operator_enabled_is_seen_and_no_switches_it_off() {
        let (units, home) = dirs("package-unit");
        let packaged = units.with_file_name("usr-lib-systemd-user");
        std::fs::create_dir_all(&packaged).unwrap();
        let unit = unit_name_for(&crate::storage::Layout::at(&home));
        for kind in ["service", "socket"] {
            std::fs::write(packaged.join(format!("{unit}.{kind}")), "[Unit]\n").unwrap();
        }
        for answer in ["n", ""] {
            let host = Host { system: Some(packaged.clone()), ..Host::present() };
            host.enabled.set(true);
            let mut p = Scripted::new(&[answer]);
            let _ = run(&mut p, &host, &units, &crate::storage::Layout::at(&home));
            let said = p.output();
            assert!(!said.contains("Not enabled"), "setup said Resolute is not started on login while systemd starts the packaged unit the operator enabled (answer {answer:?}): {said}");
            match answer {
                "n" => {
                    assert!(!host.enabled.get(), "No was answered and the packaged unit still starts Resolute on login: {said}");
                    assert!(said.contains("no longer starts on login"), "{said}");
                }
                _ => assert!(host.enabled.get(), "pressing Enter switched off a start on login the operator had chosen: {said}"),
            }
        }
    }

    #[test]
    fn pressing_enter_on_a_rerun_keeps_the_start_on_login_it_already_had() {
        let (units, home) = dirs("enter-keeps");
        let host = Host::present();
        host.enabled.set(true);
        let unit = unit_name_for(&crate::storage::Layout::at(&home));
        std::fs::create_dir_all(&units).unwrap();
        for kind in ["service", "socket"] {
            std::fs::write(units.join(format!("{unit}.{kind}")), "[Unit]\n").unwrap();
        }
        let mut p = Scripted::new(&[""]);
        let _ = run(&mut p, &host, &units, &crate::storage::Layout::at(&home));
        assert!(host.enabled.get(), "pressing Enter on a re-run switched off the start on login: {}", p.output());
    }

    #[test]
    fn answering_no_after_an_earlier_yes_stops_the_start_on_login() {
        let (units, home) = dirs("no-after-yes");
        let host = Host::present();
        let mut yes = Scripted::new(&["y"]);
        assert!(matches!(run(&mut yes, &host, &units, &crate::storage::Layout::at(&home)).unwrap(), Step2::Enabled { .. }), "{}", yes.output());
        assert!(host.enabled.get(), "the control failed: yes did not switch the start on login on: {}", yes.output());
        let mut p = Scripted::new(&["n"]);
        assert_eq!(run(&mut p, &host, &units, &crate::storage::Layout::at(&home)).unwrap(), Step2::Declined);
        assert!(!host.enabled.get(), "No was answered and Resolute still starts on login: {}", p.output());
        assert!(p.output().contains("no longer starts on login"), "{}", p.output());
    }

    #[test]
    fn configuration_variables_refuse_a_pipe() {
        crate::storage::atomic::regular_file_tests::check_outcome(b"[model]\napi_key=\"${LOCAL_MODEL_KEY}\"\n", |fixture, fifo| {
            let layout = crate::storage::Layout::at(fixture.parent().unwrap().join("variables-home"));
            std::fs::create_dir_all(layout.root()).unwrap();
            let result = crate::storage::atomic::regular_file_tests::relocated(fixture, &layout.config(), || {
                variables_the_configuration_needs(&layout, &Host::present()).map(|names| { assert_eq!(names, vec!["LOCAL_MODEL_KEY"]); })
            });
            if fifo {
                let why = result.unwrap_err();
                assert!(why.contains("not a regular file") && why.contains(&fixture.display().to_string()), "{why}");
            } else { result.unwrap(); }
            std::fs::remove_dir_all(layout.root()).unwrap();
        });
    }

    #[test]
    fn only_a_variable_the_configuration_uses_is_asked_for() {
        let dir = crate::storage::scratch::root().join(format!("systemd-variables-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = crate::storage::Layout::at(&dir);
        std::fs::write(
            layout.config(),
            "# Resolute configuration - user layer.\n\
             # [model]\n\
             # api_key = \"${OPENROUTER_API_KEY}\"\n\
             [model]\n\
             id = \"test/model\"  # or ${NOT_THIS_ONE}\n\
             api_key = \"${MODEL_KEY_IN_USE}\"\n",
        )
        .unwrap();
        let named = variables_the_configuration_needs(&layout, &Host::present());
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(named, Ok(vec!["MODEL_KEY_IN_USE".to_string()]), "a variable named only in a comment is asked for, as every new configuration's template names one");
    }

    #[test]
    fn a_configuration_that_could_not_be_read_is_not_one_that_needs_no_variables() {
        let dir = crate::storage::scratch::root().join(format!("systemd-env-unread-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let layout = crate::storage::Layout::at(&dir);
        std::fs::create_dir_all(layout.config()).unwrap();
        let named = variables_the_configuration_needs(&layout, &Host::present());
        let _ = std::fs::remove_dir_all(&dir);
        assert!(named.as_ref().is_err_and(|why| why.contains("could not be read")), "a configuration that could not be read was taken to need no variables: {named:?}");
    }

    #[test]
    fn units_go_where_the_user_manager_looks() {
        assert_eq!(
            unit_dir_from(None, Some(PathBuf::from("/home/op"))).unwrap(),
            PathBuf::from("/home/op/.config/systemd/user")
        );
        assert_eq!(
            unit_dir_from(Some("/cfg".into()), Some(PathBuf::from("/home/op"))).unwrap(),
            PathBuf::from("/cfg/systemd/user")
        );
        assert_eq!(
            unit_dir_from(Some("relative".into()), Some(PathBuf::from("/home/op"))).unwrap(),
            PathBuf::from("/home/op/.config/systemd/user"),
            "a relative XDG_CONFIG_HOME is ignored, as the XDG base directory rules require"
        );
    }

    fn dirs(name: &str) -> (PathBuf, PathBuf) {
        let base = crate::storage::scratch::root().join(format!(
            "resolute-systemd-{}-{:?}-{name}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        (base.join("units"), base.join("home"))
    }

    #[test]
    fn a_daemon_stop_under_systemd_says_it_lasts_until_the_next_login_when_the_socket_is_enabled() {
        let enabled = stopped_until("resolute", Some("resolute.socket"));
        let not_enabled = stopped_until("resolute", None);
        assert!(enabled.contains("at your next login") && enabled.contains("systemctl --user disable resolute.socket"), "a stop that the enabled socket undoes at the next login did not say so or how to keep it off: {enabled}");
        assert!(!not_enabled.contains("next login"), "a stop with no socket enabled for login was said to end at the next login: {not_enabled}");
    }

    #[test]
    fn a_daemon_stop_names_the_unit_that_is_enabled_for_login() {
        let service = stopped_until("resolute", Some("resolute.service"));
        let socket = stopped_until("resolute", Some("resolute.socket"));
        assert!(service.contains("the enabled resolute.service starts it again") && !service.contains("the enabled resolute.socket"), "a stop where only the service is enabled for login named the socket: {service}");
        assert!(socket.contains("the enabled resolute.socket starts it again"), "the control failed: {socket}");
    }

    #[test]
    fn no_systemd_skips_silently() {
        let (units, home) = dirs("absent");
        let mut p = Scripted::new(&[]);
        assert_eq!(
            run(
                &mut p,
                &Host::absent(),
                &units,
                &crate::storage::Layout::at(&home)
            )
            .unwrap(),
            Step2::NoSystemd
        );
        assert!(
            p.output().is_empty(),
            "nothing should be said: {:?}",
            p.output()
        );
        assert!(!units.exists());
        assert!(
            p.exhausted(),
            "the wizard did not ask everything this test scripted"
        );
    }

    #[test]
    fn the_default_is_no() {
        let (units, home) = dirs("default-no");
        let mut p = Scripted::new(&[""]);
        let host = Host::present();
        assert_eq!(
            run(&mut p, &host, &units, &crate::storage::Layout::at(&home)).unwrap(),
            Step2::Declined
        );
        assert!(!host.enabled.get());
        assert!(!units.exists(), "declining must write no unit files");
        assert!(
            p.exhausted(),
            "the wizard did not ask everything this test scripted"
        );
    }

    #[test]
    fn declining_says_how_to_start_it_manually() {
        let (units, home) = dirs("declined");
        let mut p = Scripted::new(&["n"]);
        run(
            &mut p,
            &Host::present(),
            &units,
            &crate::storage::Layout::at(&home),
        )
        .unwrap();
        assert!(p.output().contains("resolute daemon start"));
        assert!(
            p.exhausted(),
            "the wizard did not ask everything this test scripted"
        );
    }

    #[test]
    fn accepting_writes_both_units_and_enables() {
        let (units, home) = dirs("enabled");
        let mut p = Scripted::new(&["y"]);
        let host = Host::present();
        let step = run(&mut p, &host, &units, &crate::storage::Layout::at(&home)).unwrap();

        match step {
            Step2::Enabled { units: written } => assert_eq!(written.len(), 2),
            other => panic!("expected Enabled, got {other:?}"),
        }
        assert!(host.enabled.get());
        assert!(units.join(format!("{}.service", unit_name_for(&crate::storage::Layout::at(&home)))).is_file());
        assert!(units.join(format!("{}.socket", unit_name_for(&crate::storage::Layout::at(&home)))).is_file());
        std::fs::remove_dir_all(units.parent().unwrap()).ok();
        assert!(
            p.exhausted(),
            "the wizard did not ask everything this test scripted"
        );
    }

    #[test]
    fn a_file_where_the_unit_folder_belongs_is_named_with_what_to_do() {
        let (units, home) = dirs("unit-folder-in-the-way");
        std::fs::create_dir_all(units.parent().unwrap()).unwrap();
        std::fs::write(&units, "x").unwrap();
        let mut p = Scripted::new(&["y"]);
        let host = Host::present();
        let refused = run(&mut p, &host, &units, &crate::storage::Layout::at(&home)).map(|_| ()).map_err(|err| err.to_string());
        std::fs::remove_dir_all(units.parent().unwrap()).ok();
        assert!(
            refused.as_ref().is_err_and(|why| why.contains("units") && why.contains("move it aside")),
            "setup that meets a file where the unit folder belongs says only the operating system's words: {refused:?}"
        );
    }

    #[test]
    fn a_folder_where_the_old_units_copy_belongs_is_named_with_what_to_do() {
        let (units, home) = dirs("unit-copy-in-the-way");
        let unit = unit_name_for(&crate::storage::Layout::at(&home));
        std::fs::create_dir_all(&units).unwrap();
        std::fs::write(units.join(format!("{unit}.service")), "[Unit]\nDescription=an older unit\n").unwrap();
        std::fs::create_dir_all(units.join(format!("{unit}.service.bak"))).unwrap();
        let mut p = Scripted::new(&["y"]);
        let host = Host::present();
        let refused = run(&mut p, &host, &units, &crate::storage::Layout::at(&home)).map(|_| ()).map_err(|err| err.to_string());
        std::fs::remove_dir_all(units.parent().unwrap()).ok();
        assert!(
            refused.as_ref().is_err_and(|why| why.contains(".service.bak") && why.contains("move it aside")),
            "setup that cannot keep a copy of the old unit says only the operating system's words: {refused:?}"
        );
    }

    struct UnusualHome;

    impl SystemdHost for UnusualHome {
        fn detected(&self) -> bool {
            true
        }
        fn binary_path(&self) -> PathBuf {
            PathBuf::from("/home/Account Holder/50%$off/.local/bin/resolute")
        }
        fn enable(&self, _unit_dir: &Path, _units: &[String], _start_now: bool) -> Result<(), String> {
            Ok(())
        }
        fn starts_at_login(&self, _unit: &str) -> bool {
            false
        }
    }

    fn command_line_as_systemd_reads_it(line: &str) -> Vec<String> {
        let mut words = Vec::new();
        let mut word = String::new();
        let mut quoted = false;
        let mut started = false;
        let mut chars = line.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '"' => {
                    quoted = !quoted;
                    started = true;
                }
                '\\' if quoted => {
                    if let Some(next) = chars.next() {
                        word.push(next);
                    }
                }
                '%' => {
                    if chars.peek() == Some(&'%') {
                        chars.next();
                        word.push('%');
                    } else {
                        word.push_str("<specifier>");
                    }
                    started = true;
                }
                '$' => {
                    if chars.peek() == Some(&'$') {
                        chars.next();
                        word.push('$');
                    } else {
                        word.push_str("<variable>");
                    }
                    started = true;
                }
                c if c.is_whitespace() && !quoted => {
                    if started {
                        words.push(std::mem::take(&mut word));
                        started = false;
                    }
                }
                c => {
                    word.push(c);
                    started = true;
                }
            }
        }
        if started {
            words.push(word);
        }
        words
    }

    #[test]
    fn a_home_with_a_space_or_a_percent_sign_is_written_as_systemd_reads_it() {
        let (units, _) = dirs("unusual-home");
        let home = units.parent().unwrap().join("Account Holder").join("50%$off").join(".resolute");
        let mut p = Scripted::new(&["y"]);
        run(&mut p, &UnusualHome, &units, &crate::storage::Layout::at(&home)).unwrap();
        let service = std::fs::read_to_string(units.join(format!("{}.service", unit_name_for(&crate::storage::Layout::at(&home))))).unwrap();
        let socket = std::fs::read_to_string(units.join(format!("{}.socket", unit_name_for(&crate::storage::Layout::at(&home))))).unwrap();
        std::fs::remove_dir_all(units.parent().unwrap()).ok();

        let exec = service
            .lines()
            .find_map(|line| line.strip_prefix("ExecStart="))
            .expect("an ExecStart line");
        assert_eq!(
            command_line_as_systemd_reads_it(exec),
            vec![
                "/home/Account Holder/50%$off/.local/bin/resolute".to_string(),
                "daemon".to_string(),
                "start".to_string()
            ],
            "systemd would run something other than this binary: {exec}"
        );
        let listen = socket
            .lines()
            .find_map(|line| line.strip_prefix("ListenStream="))
            .expect("a ListenStream line");
        assert_eq!(
            listen.replace("%%", "%"),
            home.join("resolute.sock").display().to_string(),
            "systemd would listen somewhere other than the socket the commands use: {listen}"
        );
        assert!(
            !listen.replace("%%", "").contains('%'),
            "a `%` in the socket path is left for systemd to expand: {listen}"
        );
    }

    #[test]
    fn a_second_home_on_one_account_gets_its_own_units_and_each_starts_its_own_home() {
        let (units, _) = dirs("two-homes");
        let base = units.parent().unwrap().to_path_buf();
        let (first, second) = (base.join("first-home"), base.join("second-home"));
        for home in [&first, &second] {
            let mut p = Scripted::new(&["y"]);
            run(&mut p, &Host::present(), &units, &crate::storage::Layout::at(home)).unwrap();
        }
        let written: Vec<(String, String)> = std::fs::read_dir(&units)
            .unwrap()
            .flatten()
            .map(|entry| {
                (
                    entry.file_name().to_string_lossy().to_string(),
                    std::fs::read_to_string(entry.path()).unwrap_or_default(),
                )
            })
            .collect();
        std::fs::remove_dir_all(&base).ok();
        if let Some(account) = home_dir() {
            assert_eq!(
                unit_name_for(&crate::storage::Layout::at(account.join(".resolute"))),
                "resolute",
                "the default home's units changed name, so an existing install would be left behind"
            );
        }
        let services: Vec<&(String, String)> = written.iter().filter(|(name, _)| name.ends_with(".service")).collect();
        assert_eq!(services.len(), 2, "the second home's setup replaced the first's units: {written:?}");
        assert!(!written.iter().any(|(name, _)| name.ends_with(".bak")), "a home's units were set aside for another's: {written:?}");
        for home in [&first, &second] {
            let carrying = format!("RESOLUTE_HOME={}", home.display());
            assert!(
                services.iter().any(|(_, body)| body.contains(&carrying)),
                "no service starts the daemon of {}: {services:?}",
                home.display()
            );
        }
    }

    #[test]
    fn exec_start_points_at_this_binary_not_usr_bin() {
        let (units, home) = dirs("execstart");
        let mut p = Scripted::new(&["y"]);
        run(
            &mut p,
            &Host::present(),
            &units,
            &crate::storage::Layout::at(&home),
        )
        .unwrap();

        let service = std::fs::read_to_string(units.join(format!("{}.service", unit_name_for(&crate::storage::Layout::at(&home))))).unwrap();
        assert!(service.contains("ExecStart=/home/op/.local/bin/resolute daemon start"));
        assert!(
            !service
                .lines()
                .any(|l| l.trim() == "ExecStart=/usr/bin/resolute daemon start")
        );
        std::fs::remove_dir_all(units.parent().unwrap()).ok();
        assert!(
            p.exhausted(),
            "the wizard did not ask everything this test scripted"
        );
    }

    #[test]
    fn the_unit_setup_writes_carries_the_path_of_the_shell_that_ran_it() {
        let (units, home) = dirs("carried-path");
        let mut p = Scripted::new(&["y"]);
        run(&mut p, &Host::present(), &units, &crate::storage::Layout::at(&home)).unwrap();
        let service = std::fs::read_to_string(units.join(format!("{}.service", unit_name_for(&crate::storage::Layout::at(&home))))).unwrap();
        std::fs::remove_dir_all(units.parent().unwrap()).ok();
        let path = a_path_a_unit_may_carry(std::env::var_os("PATH")).0.expect("the control failed: this test runs with no absolute PATH");
        let carried = format!("Environment={}", as_an_environment_word("PATH", Path::new(&path)));
        assert!(
            service.lines().any(|line| line == carried),
            "a daemon started at login gets systemd's PATH rather than the one setup ran with, so tools under the home are not found: {service}"
        );
        assert!(p.output().contains("Unit PATH: "), "setup did not say the unit carries this shell's PATH: {}", p.output());
    }

    #[test]
    fn a_unit_carries_only_the_absolute_directories_of_a_path() {
        let (carried, left_out) = a_path_a_unit_may_carry(Some("/usr/bin::.:bin:/home/op/.cargo/bin".into()));
        assert_eq!(carried, Ok("/usr/bin:/home/op/.cargo/bin".into()), "a login daemon would resolve a program against the project: {left_out:?}");
        assert_eq!(left_out, vec!["an empty entry".to_string(), "`.`".to_string(), "`bin`".to_string()]);
        assert!(a_path_a_unit_may_carry(Some(".:".into())).0.is_err(), "a PATH of nothing but relative entries was carried");
    }

    #[test]
    fn the_path_a_unit_carries_reads_back_as_written() {
        let (units, home) = dirs("path-read-back");
        let mut p = Scripted::new(&["y"]);
        run(&mut p, &Host::present(), &units, &crate::storage::Layout::at(&home)).unwrap();
        let read = path_a_login_unit_carries(&units, &crate::storage::Layout::at(&home));
        std::fs::remove_dir_all(units.parent().unwrap()).ok();
        let carried = a_path_a_unit_may_carry(std::env::var_os("PATH")).0.unwrap();
        assert_eq!(read.as_deref(), Some(&*carried.to_string_lossy()), "doctor reads back a PATH other than the one setup wrote");
        assert!(p.output().contains("overrides one set in ~/.config/environment.d"), "setup did not say the unit's PATH overrides environment.d: {}", p.output());
    }

    #[test]
    fn a_path_holding_backslashes_quotes_and_percents_reads_back_as_written() {
        let (units, home) = dirs("path-escapes-read-back");
        std::fs::create_dir_all(&units).unwrap();
        let layout = crate::storage::Layout::at(&home);
        let written = "/opt/a\\\"b/%%h:/opt/c\\:/opt/\"d\"%:/usr/bin";
        std::fs::write(units.join(format!("{}.service", unit_name_for(&layout))), format!("[Service]\nEnvironment={}\n", as_an_environment_word("PATH", Path::new(written)))).unwrap();
        let read = path_a_login_unit_carries(&units, &layout);
        std::fs::remove_dir_all(units.parent().unwrap()).ok();
        assert_eq!(read.as_deref(), Some(written), "a PATH read back from the unit is not the one written into it");
    }

    #[test]
    fn the_socket_path_follows_a_non_default_home_root() {
        let (units, home) = dirs("home-root");
        let mut p = Scripted::new(&["y"]);
        run(
            &mut p,
            &Host::present(),
            &units,
            &crate::storage::Layout::at(&home),
        )
        .unwrap();

        let socket = std::fs::read_to_string(units.join(format!("{}.socket", unit_name_for(&crate::storage::Layout::at(&home))))).unwrap();
        assert!(socket.contains(&format!(
            "ListenStream={}",
            home.join("resolute.sock").display()
        )));
        std::fs::remove_dir_all(units.parent().unwrap()).ok();
        assert!(
            p.exhausted(),
            "the wizard did not ask everything this test scripted"
        );
    }

    #[test]
    fn an_existing_unit_is_backed_up_before_being_replaced() {
        let (units, home) = dirs("backup");
        std::fs::create_dir_all(&units).unwrap();
        std::fs::write(units.join(format!("{}.service", unit_name_for(&crate::storage::Layout::at(&home)))), "# operator's own\n").unwrap();

        let mut p = Scripted::new(&["y"]);
        run(
            &mut p,
            &Host::present(),
            &units,
            &crate::storage::Layout::at(&home),
        )
        .unwrap();

        assert!(p.output().contains("Backing up old systemd unit"));
        let backup = std::fs::read_to_string(units.join(format!("{}.service.bak", unit_name_for(&crate::storage::Layout::at(&home))))).unwrap();
        assert_eq!(backup, "# operator's own\n");
        std::fs::remove_dir_all(units.parent().unwrap()).ok();
        assert!(
            p.exhausted(),
            "the wizard did not ask everything this test scripted"
        );
    }

    #[test]
    fn a_failed_enable_on_a_login_without_a_user_session_says_so_and_how_to_run_the_daemon() {
        let (units, home) = dirs("enable-no-session");
        let mut p = Scripted::new(&["y"]);
        run(
            &mut p,
            &Host { session: false, ..Host::failing() },
            &units,
            &crate::storage::Layout::at(&home),
        )
        .unwrap();
        std::fs::remove_dir_all(units.parent().unwrap()).ok();
        let said = p.output();
        assert!(said.contains("Unit files written, but enabling failed"), "the control failed: the enable did not fail: {said}");
        assert!(said.contains("no user session"), "a login without a user session was not told that is what is missing: {said}");
        assert!(said.contains("enable-linger") && said.contains("resolute daemon start"), "a login without a user session was not told how to get one or how to run the daemon now: {said}");
    }

    #[test]
    fn a_failed_enable_reports_honestly_that_the_units_were_written() {
        let (units, home) = dirs("enable-fails");
        let mut p = Scripted::new(&["y"]);
        run(
            &mut p,
            &Host::failing(),
            &units,
            &crate::storage::Layout::at(&home),
        )
        .unwrap();

        assert!(
            p.output()
                .contains("Unit files written, but enabling failed")
        );
        assert!(p.output().contains("systemctl --user enable"));
        assert!(units.join(format!("{}.service", unit_name_for(&crate::storage::Layout::at(&home)))).is_file());
        std::fs::remove_dir_all(units.parent().unwrap()).ok();
        assert!(
            p.exhausted(),
            "the wizard did not ask everything this test scripted"
        );
    }

    #[test]
    fn the_service_setup_writes_tells_the_daemon_which_unit_started_it() {
        let (units, home) = dirs("unit-marker");
        let layout = crate::storage::Layout::at(&home);
        let mut p = Scripted::new(&["y"]);
        run(&mut p, &Host::present(), &units, &layout).unwrap();
        let service = std::fs::read_to_string(units.join(format!("{}.service", unit_name_for(&layout)))).unwrap();
        std::fs::remove_dir_all(units.parent().unwrap()).ok();
        assert!(SERVICE.lines().any(|line| line == "Environment=RESOLUTE_UNIT=%N"), "the packaged service does not tell the daemon it was started by its unit, so a start beside a live daemon fails and restarts without end: {SERVICE}");
        assert!(service.lines().any(|line| line == "Environment=RESOLUTE_UNIT=%N"), "the service setup writes does not tell the daemon it was started by its unit: {service}");
        assert!(service.lines().any(|line| line.starts_with("Restart=on-failure")), "the control failed: the written service does not restart on failure: {service}");
    }

    #[test]
    fn a_start_by_the_unit_is_told_apart_from_one_typed_in_a_terminal() {
        let (units, home) = dirs("unit-start-beside");
        let layout = crate::storage::Layout::at(&home);
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(layout.pid(), std::process::id().to_string()).unwrap();
        let by_the_unit = a_unit_start_beside_a_live_daemon(true, Some("resolute-0a1b2c3d"), &layout);
        let typed = a_unit_start_beside_a_live_daemon(false, None, &layout);
        let inherited = a_unit_start_beside_a_live_daemon(true, None, &layout);
        let forged = a_unit_start_beside_a_live_daemon(true, Some("x; rm -rf ~"), &layout);
        std::fs::remove_file(layout.pid()).unwrap();
        let nobody = a_unit_start_beside_a_live_daemon(true, Some("resolute-0a1b2c3d"), &layout);
        std::fs::remove_dir_all(units.parent().unwrap()).ok();
        let said = by_the_unit.unwrap_or_default();
        assert!(said.contains(&format!("pid {}", std::process::id())) && said.contains("`systemctl --user start resolute-0a1b2c3d.service`"), "{said}");
        assert_eq!((typed, inherited), (None, None), "a start typed in a terminal, or one that only inherited a systemd invocation id, was taken for the unit's");
        assert!(forged.is_some_and(|said| !said.contains("rm -rf") && said.contains(&format!("{}.service", unit_name_for(&layout)))), "a unit name that is not one was put into the command the journal shows");
        assert_eq!(nobody, None, "the control failed: with no daemon running a start by the unit was told to stand aside");
    }

    #[test]
    fn the_templates_are_the_packaged_units() {
        assert!(SERVICE.contains("Type=exec"));
        assert!(SOCKET.contains("ListenStream="));
    }

    #[test]
    fn the_shipped_service_installs_no_seccomp_filter_that_stops_the_tool_tree() {
        let known = ["Description", "Requires", "After", "Type", "ExecStart", "Environment", "KillSignal", "TimeoutStopSec", "ExecReload", "Restart", "RestartSec", "NotifyAccess", "FileDescriptorStoreMax", "WorkingDirectory", "NoNewPrivileges", "WantedBy"];
        let settings: Vec<&str> = SERVICE.lines().filter_map(|line| line.trim().split_once('=').map(|(key, _)| key.trim())).collect();
        assert!(settings.contains(&"NoNewPrivileges") && settings.contains(&"ExecStart"), "the control failed: the service settings were not read: {settings:?}");
        let unknown: Vec<&&str> = settings.iter().filter(|key| !known.contains(key)).collect();
        assert!(unknown.is_empty(), "the shipped service sets {unknown:?}; a systemd sandboxing setting can install a system call filter (RestrictSUIDSGID refuses openat2), so the tool tree cannot be built and every session runs without process namespaces; measure the tool tree under the setting before adding it here");
    }

    #[test]
    fn only_the_units_own_invocation_is_taken_for_a_start_by_the_unit() {
        struct Invoked { unit: String, id: Option<&'static str> }
        impl SystemdHost for Invoked {
            fn detected(&self) -> bool { true }
            fn binary_path(&self) -> PathBuf { PathBuf::from("/home/op/.local/bin/resolute") }
            fn starts_at_login(&self, _unit: &str) -> bool { false }
            fn enable(&self, _unit_dir: &Path, _units: &[String], _start_now: bool) -> Result<(), String> { Ok(()) }
            fn invocation_id(&self, unit: &str) -> Invocation {
                match (unit == self.unit, self.id) {
                    (false, _) => Invocation::None,
                    (true, Some("unreadable")) => Invocation::Unreadable,
                    (true, Some(id)) => Invocation::Is(id.to_string()),
                    (true, None) => Invocation::None,
                }
            }
        }
        let layout = crate::storage::Layout::at(Path::new("/srv/a-home-of-its-own"));
        let (its_own, another) = ("0123456789abcdef0123456789abcdef", "fedcba9876543210fedcba9876543210");
        let host = Invoked { unit: unit_name_for(&layout), id: Some(its_own) };
        assert!(started_by_its_unit_on(&host, &layout, Some(its_own), None), "the control failed: the unit's own invocation was not taken for its start");
        assert!(started_by_its_unit_on(&host, &layout, Some(its_own), Some("not a unit name")), "an unusable RESOLUTE_UNIT hid the unit that manages this home");
        assert!(!started_by_its_unit_on(&host, &layout, Some(another), None), "a shell that systemd started for another service was taken for this unit's start");
        assert!(!started_by_its_unit_on(&host, &layout, None, None), "a start with no INVOCATION_ID was taken for the unit's");
        assert!(!started_by_its_unit_on(&host, &layout, Some("  "), None), "an empty INVOCATION_ID was taken for the unit's");
        assert!(!started_by_its_unit_on(&Invoked { unit: unit_name_for(&layout), id: None }, &layout, Some(its_own), None), "an INVOCATION_ID was taken for the unit's start while the unit has no invocation");
        let named = Invoked { unit: "resolute-of-another-name".to_string(), id: Some(its_own) };
        assert!(started_by_its_unit_on(&named, &layout, Some(its_own), Some("resolute-of-another-name")), "the unit RESOLUTE_UNIT names was not asked for its invocation");
        assert!(!started_by_its_unit_on(&named, &layout, Some(its_own), None), "the control failed: a unit nobody named answered for this home");
        let unreadable = Invoked { unit: "resolute-of-another-name".to_string(), id: Some("unreadable") };
        assert!(started_by_its_unit_on(&unreadable, &layout, Some(its_own), Some("resolute-of-another-name")), "a unit whose own invocation could not be read was handed its own start back, so Restart=on-failure starts it without end");
        assert!(!started_by_its_unit_on(&unreadable, &layout, None, Some("resolute-of-another-name")), "a start with no INVOCATION_ID was taken for the unit's because its invocation could not be read");
        let managing_unreadable = Invoked { unit: unit_name_for(&layout), id: Some("unreadable") };
        assert!(!started_by_its_unit_on(&managing_unreadable, &layout, Some(another), None), "a shell that systemd started for another service, with no RESOLUTE_UNIT, was taken for this unit's start because the unit could not be asked");
    }
}

#[cfg(test)]
mod census_regular_file_gate {
    use super::*;

    #[test]
    fn login_unit_paths_finish_on_a_fifo() {
        crate::storage::atomic::regular_file_tests::check_outcome(br#"Environment="PATH=/bin"
"#, |path, fifo| {
            let layout = crate::storage::Layout::at(path.parent().unwrap().join("data"));
            let unit_dir = path.parent().unwrap().join("units");
            let unit = unit_dir.join(format!("{}.service", unit_name_for(&layout)));
            crate::storage::atomic::regular_file_tests::relocated(path, &unit, || {
                assert_eq!(path_a_login_unit_carries(&unit_dir, &layout), if fifo { None } else { Some("/bin".into()) });
                Ok(())
            }).unwrap();
        });
    }
}

pub fn refresh_after_upgrade(binary: &Path, unit: Option<&str>) -> Result<(), String> {
    let mut command = std::process::Command::new("/bin/sh");
    command.args(["-c", include_str!("../../packaging/refresh-user-units.sh"), "refresh-user-units"])
        .arg(as_an_exec_word(binary)).stdin(std::process::Stdio::null());
    if let Some(unit) = unit { command.arg(unit).arg("").arg("managing-unit"); }
    let status = command.status().map_err(|why| why.to_string())?;
    if status.success() { Ok(()) } else {
        Err("The user service could not be refreshed or restarted. The account owner can inspect `systemctl --user status resolute.service` and repair the reported unit or permissions, then retry `resolute setup systemd-refresh`.".to_string())
    }
}

pub fn restart_after_upgrade(unit: &str) -> Result<(), String> {
    let output = std::process::Command::new("timeout")
        .args(["--foreground", "-k", "1s", "5s", "systemctl", "--user", "restart", &format!("{unit}.service"), "--no-block"])
        .stdin(std::process::Stdio::null()).output().map_err(|why| why.to_string())?;
    if output.status.success() { Ok(()) } else {
        Err(format!("The restart request for {unit}.service failed ({}): {}. Its owner can repair the user manager or unit and retry.", output.status, String::from_utf8_lossy(&output.stderr).trim()))
    }
}

pub fn refresh_on_daemon_start(layout: &crate::storage::Layout, by_unit: bool) -> Result<bool, String> {
    let directory = user_unit_dir()?;
    let named = std::env::var("RESOLUTE_UNIT").ok().filter(|name| a_unit_name(name));
    let unit = named.unwrap_or_else(|| unit_name_for(layout));
    let fragment = directory.join(format!("{unit}.service"));
    match std::fs::symlink_metadata(&fragment) {
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(why) => return Err(format!("Cannot inspect user unit {}: {why}. Its owner can repair its permissions before retrying.", fragment.display())),
        Ok(metadata) if metadata.file_type().is_symlink() => return Err(format!("Skipped linked user unit {}. Its owner can replace it with an owned regular unit before retrying resolute setup systemd-refresh.", fragment.display())),
        Ok(metadata) if !metadata.is_file() => return Err(format!("Skipped nonregular user unit {}. Its owner can repair the unit before retrying resolute setup systemd-refresh.", fragment.display())),
        Ok(_) => {},
    }
    let binary = std::env::current_exe().map_err(|why| why.to_string())?;
    let status = std::process::Command::new("/bin/sh")
        .args(["-c", include_str!("../../packaging/refresh-user-units.sh"), "refresh-user-units"])
        .arg(as_an_exec_word(&binary)).arg(&unit).arg(&fragment)
        .stdin(std::process::Stdio::null()).status().map_err(|why| why.to_string())?;
    if status.success() { return Ok(false); }
    if status.code() != Some(2) { return Err("The daemon could not refresh its user unit. The account owner can repair the reported file and run resolute setup systemd-refresh.".into()); }
    let control = |args: &[&str]| -> Result<(), String> {
        let status = std::process::Command::new("timeout").args(["-k", "1s", "5s", "systemctl", "--user"])
            .args(args).stdin(std::process::Stdio::null()).status().map_err(|why| why.to_string())?;
        if status.success() { Ok(()) } else { Err("The user manager could not reload the refreshed unit. The account owner can run resolute setup systemd-refresh after repairing that manager.".into()) }
    };
    control(&["daemon-reload"])?;
    if !by_unit { return Ok(false); }
    let addresses = crate::daemon::carried::carried_addresses();
    for address in &addresses {
        if let Some(listener) = crate::daemon::carried::take_carried(*address) {
            crate::daemon::carried::hold_for_the_restart(&listener);
            crate::daemon::carried::carried_by_systemd({
                use std::os::fd::IntoRawFd;
                listener.into_raw_fd()
            });
        }
    }
    if !addresses.is_empty() && !crate::daemon::carried::systemd_has_heard_everything() {
        return Err("The user unit was refreshed, but its listener handoff was not acknowledged. The daemon will continue serving; the account owner can restart it after inspecting the user manager.".into());
    }
    control(&["restart", &format!("{unit}.service"), "--no-block"])?;
    Ok(true)
}

pub fn upgrade_unit_home_exists(home: &Path, uid: u32) -> Result<bool, String> {
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::{ffi::OsStrExt, fs::{MetadataExt, OpenOptionsExt}};
    fn directory(parent: &std::fs::File, name: &std::ffi::OsStr) -> std::io::Result<std::fs::File> {
        let name = std::ffi::CString::new(name.as_bytes()).map_err(std::io::Error::other)?;
        // SAFETY: the directory descriptor and terminated name remain valid; the returned descriptor is newly owned.
        let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
        if fd < 0 {
            let why = std::io::Error::last_os_error();
            return Err(if matches!(why.raw_os_error(), Some(libc::ENOTDIR | libc::ELOOP)) {
                std::io::Error::other(format!("user-unit directory component {} is a link or is not a directory: {why}", name.to_string_lossy()))
            } else { why });
        }
        // SAFETY: openat returned a new descriptor, which this File owns exclusively.
        Ok(unsafe { std::fs::File::from_raw_fd(fd) })
    }
    let inspect = || -> std::io::Result<bool> {
        if !home.is_absolute() { return Err(std::io::Error::other("the account home is not absolute")); }
        if home.components().any(|part| matches!(part, std::path::Component::ParentDir)) {
            return Err(std::io::Error::other("the account home contains a parent component"));
        }
        let mut held = std::fs::OpenOptions::new().read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC).open(home)?;
        let owned = held.metadata()?.uid() == uid;
        for name in [".config", "systemd", "user"] { held = directory(&held, std::ffi::OsStr::new(name))?; }
        let entries = std::fs::read_dir(format!("/proc/self/fd/{}", held.as_raw_fd()))?;
        let mut found = false;
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let is_unit = name == "resolute.service" || name.strip_prefix("resolute-").and_then(|name| name.strip_suffix(".service"))
                .is_some_and(|hash| hash.len() == 8 && hash.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)));
            if !is_unit {
                if matches!(name, "default.target.wants" | "sockets.target.wants") {
                    let wants = directory(&held, entry.file_name().as_os_str())?;
                    for link in std::fs::read_dir(format!("/proc/self/fd/{}", wants.as_raw_fd()))? {
                        let link = link?;
                        if !matches!(link.file_name().to_str(), Some("resolute.service" | "resolute.socket")) { continue; }
                        let target = std::fs::read_link(link.path())?;
                        if matches!(target.to_str(), Some("/usr/lib/systemd/user/resolute.service" | "/usr/lib/systemd/user/resolute.socket" | "/lib/systemd/user/resolute.service" | "/lib/systemd/user/resolute.socket")) { found = true; }
                    }
                }
                continue;
            }
            let kind = entry.file_type()?;
            if kind.is_symlink() { return Err(std::io::Error::other(format!("the unit {name} is a link"))); }
            found |= kind.is_file();
        }
        if found && !owned { return Err(std::io::Error::other("the account does not own its home")); }
        Ok(found)
    };
    match inspect() {
        Ok(found) => Ok(found),
        Err(why) if why.kind() == std::io::ErrorKind::NotFound || matches!(why.raw_os_error(), Some(libc::ENOTDIR | libc::ELOOP)) => Ok(false),
        Err(why) => Err(format!("Skipped account home {}: {why}. The account owner or administrator can restore an owned home and regular user-unit files before retrying package configuration.", home.display())),
    }
}
