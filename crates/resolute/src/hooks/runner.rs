use super::Response;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::Duration;

pub const HOOK_TIMEOUT: Duration = Duration::from_secs(10);

pub fn configured_timeout(config: &crate::config::Config) -> Duration {
    config
        .get("limits.hook_timeout_secs")
        .and_then(|entry| entry.node.as_integer())
        .filter(|secs| *secs > 0)
        .and_then(|secs| u64::try_from(secs).ok())
        .map(Duration::from_secs)
        .unwrap_or(HOOK_TIMEOUT)
}

pub const BACKOFF_SECONDS: [u64; 3] = [4, 8, 16];
pub const MAX_RESTARTS: usize = 3;

const MAX_ANSWER_BYTES: usize = 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct HookConfig {
    pub name: String,
    pub event: String,
    pub command: String,
    pub scope: String,
    pub milestones: Vec<u8>,
    pub fail_open: bool,
}

struct Process {
    _source: crate::sandbox::kill::SourceProcesses,
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

pub struct Hook {
    pub config: HookConfig,
    process: Option<Process>,
    restarts: usize,
    restart_backoff: Option<(std::time::Instant, Duration)>,
    unreadable_in_a_row: u32,
    pub dead: bool,
    pub last_error: Option<String>,
    started: bool,
    policy: crate::plugin::supervisor::Policy,
    timeout: Duration,
    launch_rights: Option<crate::session::turn::SessionGrants>,
    works_in: Option<std::path::PathBuf>,
    launch_in: Option<String>,
    stderr_tail: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
    stderr_reader: Option<std::thread::JoinHandle<()>>,
}

const STDERR_KEPT: usize = 2048;

impl Hook {
    pub fn new(config: HookConfig) -> Hook {
        Hook {
            config,
            process: None,
            restarts: 0,
            restart_backoff: None,
            unreadable_in_a_row: 0,
            dead: false,
            last_error: None,
            started: false,
            policy: crate::hooks::restart_policy(None),
            timeout: HOOK_TIMEOUT,
            launch_rights: None,
            works_in: None,
            launch_in: None,
            stderr_tail: Default::default(),
            stderr_reader: None,
        }
    }

    pub fn under_policy(config: HookConfig, policy: crate::plugin::supervisor::Policy) -> Hook {
        let mut hook = Hook::new(config);
        hook.policy = policy;
        hook
    }

    pub fn under_policy_and_timeout(
        config: HookConfig,
        policy: crate::plugin::supervisor::Policy,
        timeout: Duration,
    ) -> Hook {
        let mut hook = Hook::under_policy(config, policy);
        hook.timeout = timeout;
        hook
    }

    fn spawn(&mut self, teardown: bool) -> Result<(), String> {
        let words = the_words_of(&self.config.command).map_err(|why| format!("{}: {why}", self.config.command))?;
        let (program, args) = words.split_first().ok_or("empty command")?;

        let directory = crate::sandbox::policy::configured_process_directory(self.launch_in.as_deref())?;
        let mut command = Command::new(program);
        command
            .args(args)
            .env_clear()
            .envs(crate::sandbox::policy::the_environment_a_configured_process_receives_with_rights(&Default::default(), self.works_in.as_deref(), &directory, self.launch_rights.as_ref()))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command.current_dir(&directory);
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let (mut child, source) = if teardown {
            crate::sandbox::kill::spawn_teardown_source(&mut command)
        } else {
            crate::sandbox::kill::spawn_source(&mut command)
        }.map_err(|err| format!("{}: {err}", self.config.command))?;

        let stdin = child.stdin.take().ok_or("no stdin")?;
        let stdout = BufReader::new(child.stdout.take().ok_or("no stdout")?);
        if let Some(mut stderr) = child.stderr.take() {
            let tail = std::sync::Arc::clone(&self.stderr_tail);
            if let Ok(mut held) = tail.lock() {
                held.clear();
            }
            self.stderr_reader = Some(std::thread::spawn(move || {
                let mut chunk = [0u8; 1024];
                while let Ok(read) = std::io::Read::read(&mut stderr, &mut chunk) {
                    if read == 0 {
                        return;
                    }
                    if let Ok(mut held) = tail.lock() {
                        held.extend_from_slice(&chunk[..read]);
                        let over = held.len().saturating_sub(STDERR_KEPT);
                        held.drain(..over);
                    }
                }
            }));
        }
        self.process = Some(Process {
            _source: source,
            child,
            stdin,
            stdout,
        });
        self.started = true;
        Ok(())
    }

    fn ensure(&mut self, teardown: bool) -> Result<(), String> {
        if self.dead {
            return Err("it failed too many times earlier in this session and is off until the session ends, so it was not run".into());
        }
        if self.process.is_some() {
            return Ok(());
        }
        if let Some((began, wait)) = self.restart_backoff
            && began.elapsed() < wait
        {
            return Err(format!(
                "it failed and is waiting {}s more before it is restarted (restart backoff), so it \
                 was not run for this",
                wait.saturating_sub(began.elapsed()).as_secs().max(1)
            ));
        }
        self.restart_backoff = None;
        match self.spawn(teardown) {
            Ok(()) => Ok(()),
            Err(reason) => {
                self.restarts += 1;
                self.last_error = Some(self.failed_with(reason.clone()));
                Err(reason)
            }
        }
    }

    pub fn fire(&mut self, event: &str, payload: &Value) -> Response {
        if let Err(reason) = self.ensure(event == "session_end" && self.config.event == "session_end") {
            self.last_error.get_or_insert(reason);
            return Response::Allow;
        }
        match self.exchange(event, payload) {
            Ok(Ok(response)) => {
                self.unreadable_in_a_row = 0;
                response
            }
            Ok(Err(unread)) => {
                self.unreadable_in_a_row += 1;
                self.last_error = Some(if self.unreadable_in_a_row > self.policy.max_retries() {
                    self.stop();
                    self.dead = true;
                    format!(
                        "{unread}. It has now answered something unreadable {} times in a row, \
                         so it is off for the rest of this session and will not be asked again",
                        self.unreadable_in_a_row
                    )
                } else {
                    unread
                });
                Response::Allow
            }
            Err(reason) => {
                self.stop();
                self.restarts += 1;
                self.last_error = Some(self.failed_with(reason));
                Response::Allow
            }
        }
    }

    fn last_said_on_stderr(&self) -> Option<String> {
        if let Some(reader) = &self.stderr_reader {
            let until = std::time::Instant::now() + Duration::from_millis(200);
            while !reader.is_finished() && std::time::Instant::now() < until {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        let held = self.stderr_tail.lock().ok()?;
        let text = String::from_utf8_lossy(&held).into_owned();
        text.lines()
            .rev()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(|line| crate::cli::ui::sanitize::strip_control(line).chars().take(300).collect())
    }

    fn failed_with(&mut self, reason: String) -> String {
        let reason = crate::sandbox::policy::configured_process_failure(reason, "hooks.working_directory");
        self.restart_backoff = self.policy.wait_before(self.restarts as u32)
            .map(|wait| (std::time::Instant::now(), Duration::from_secs(wait)));
        let reason = match self.last_said_on_stderr() {
            Some(line) => format!("{reason}; the last line it wrote on stderr was: {line}"),
            None => reason,
        };
        if !self.is_dead_now() {
            return reason;
        }
        self.dead = true;
        format!(
            "{reason}. It has now failed {} times, so it is off for the rest of this session \
             and will not be asked again",
            self.restarts
        )
    }

    fn is_asked_at(&self, event: &str) -> bool {
        !self.dead || (crate::hooks::position_guards(event) && !self.config.fail_open)
    }

    fn is_dead_now(&self) -> bool {
        self.restarts as u32 > self.policy.max_retries()
    }

    fn stop(&mut self) {
        let Some(mut process) = self.process.take() else {
            return;
        };
        let group = process.child.id() as i32;
        // SAFETY: a signal to the process group this hook was spawned into, which
        // holds the hook and whatever it started and nothing else.
        unsafe { libc::killpg(group, libc::SIGKILL) };
        let _ = process.child.kill();
        let _ = process.child.wait();
    }

    fn readable_within(stdout: &BufReader<ChildStdout>, within: Duration) -> bool {
        use std::os::fd::AsRawFd;
        if !stdout.buffer().is_empty() {
            return true;
        }
        let mut fds = libc::pollfd {
            fd: stdout.get_ref().as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let millis = within.as_millis().min(i32::MAX as u128) as libc::c_int;
        // SAFETY: one valid pollfd, count 1, and a non-negative timeout.
        let rc = unsafe { libc::poll(&mut fds, 1, millis) };
        let settled = libc::POLLIN | libc::POLLHUP | libc::POLLERR;
        rc > 0 && fds.revents & settled != 0
    }

    fn written_within(
        stdin: &mut ChildStdin,
        bytes: &[u8],
        deadline: std::time::Instant,
    ) -> Result<bool, String> {
        use std::os::fd::AsRawFd;
        let fd = stdin.as_raw_fd();
        // SAFETY: fcntl on a pipe descriptor this process owns; it reads and sets
        // the descriptor's flags and touches no memory.
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFL);
            libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
        }
        let mut written = 0;
        while written < bytes.len() {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            let mut fds = libc::pollfd {
                fd,
                events: libc::POLLOUT,
                revents: 0,
            };
            let millis = left.as_millis().min(i32::MAX as u128) as libc::c_int;
            // SAFETY: one valid pollfd, count 1, and a non-negative timeout.
            if unsafe { libc::poll(&mut fds, 1, millis) } <= 0 {
                return Ok(false);
            }
            match stdin.write(&bytes[written..]) {
                Ok(0) => return Err("the hook closed its input".to_string()),
                Ok(sent) => written += sent,
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
                Err(err) if err.kind() == std::io::ErrorKind::BrokenPipe => return Ok(true),
                Err(err) => return Err(err.to_string()),
            }
        }
        Ok(true)
    }

    fn line_within(
        stdout: &mut BufReader<ChildStdout>,
        deadline: std::time::Instant,
    ) -> Result<Option<String>, String> {
        let mut line = Vec::new();
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if !Self::readable_within(stdout, left) {
                return Err(String::new());
            }
            let available = stdout.fill_buf().map_err(|e| e.to_string())?;
            if available.is_empty() {
                return Ok(None);
            }
            match available.iter().position(|byte| *byte == b'\n') {
                Some(at) => {
                    if line.len() + at + 1 > MAX_ANSWER_BYTES {
                        return Err(overlong());
                    }
                    line.extend_from_slice(&available[..=at]);
                    stdout.consume(at + 1);
                    return Ok(Some(String::from_utf8_lossy(&line).into_owned()));
                }
                None => {
                    let taken = available.len();
                    if line.len() + taken > MAX_ANSWER_BYTES {
                        return Err(overlong());
                    }
                    line.extend_from_slice(available);
                    stdout.consume(taken);
                    if std::time::Instant::now() >= deadline {
                        return Err(String::new());
                    }
                }
            }
        }
    }

    fn exchange(
        &mut self,
        event: &str,
        payload: &Value,
    ) -> Result<Result<Response, String>, String> {
        let timeout = self.timeout;
        let process = self.process.as_mut().ok_or("no process")?;
        let deadline = std::time::Instant::now() + timeout;
        let idle_deadline = crate::session::idle::deadline().filter(|idle| *idle < deadline);
        let deadline = idle_deadline.unwrap_or(deadline);
        let late = || match idle_deadline {
            Some(_) => "the hook did not answer before this turn's no-progress limit".to_string(),
            None => format!("the hook did not answer within {}s", timeout.as_secs()),
        };
        let line = format!("{}\n", json!({"event": event, "payload": payload}));
        if !Self::written_within(&mut process.stdin, line.as_bytes(), deadline)? {
            return Err(late());
        }
        match Self::line_within(&mut process.stdout, deadline) {
            Err(reason) if reason.is_empty() => Err(late()),
            Err(reason) => Err(reason),
            Ok(None) => Err(format!(
                "the hook stopped without answering{}",
                how_it_went(process)
            )),
            Ok(Some(reply)) => Ok(read_response(reply.trim())),
        }
    }
}

fn the_words_of(command: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut in_a_word = false;
    let mut quote = None;
    let mut chars = command.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (None, c) if c.is_whitespace() => {
                if in_a_word {
                    words.push(std::mem::take(&mut word));
                    in_a_word = false;
                }
            }
            (None | Some('"'), '\\') => {
                let next = chars.next().ok_or("it ends in a backslash with nothing after it")?;
                if quote.is_some() && !matches!(next, '"' | '\\' | '$' | '`') {
                    word.push('\\');
                }
                word.push(next);
                in_a_word = true;
            }
            (None, '\'' | '"') => {
                quote = Some(c);
                in_a_word = true;
            }
            (Some(open), c) if c == open => quote = None,
            (_, c) => {
                word.push(c);
                in_a_word = true;
            }
        }
    }
    if let Some(open) = quote {
        return Err(format!("it opens a quote ({open}) and does not close it"));
    }
    if in_a_word {
        words.push(word);
    }
    Ok(words)
}

fn overlong() -> String {
    format!(
        "the hook wrote more than {} KiB without a newline, so no answer could be read from it",
        MAX_ANSWER_BYTES / 1024
    )
}

const SETTLING: Duration = Duration::from_millis(500);

fn how_it_went(process: &mut Process) -> String {
    let deadline = std::time::Instant::now() + SETTLING;
    loop {
        match process.child.try_wait() {
            Ok(Some(status)) => {
                return match status.code() {
                    Some(code) => format!(" (it exited {code})"),
                    None => " (it was stopped by a signal)".to_string(),
                };
            }
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            _ => return String::new(),
        }
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        self.stop();
    }
}

const ANSWERS: &str = "allow, block, inject, ask or modify";

fn read_response(raw: &str) -> Result<Response, String> {
    let shown: String = raw.chars().take(120).collect();
    let Ok(value) = serde_json::from_str::<Value>(raw) else {
        return Err(format!(
            "it answered `{shown}`, which is not JSON, so it was not obeyed. A hook answers \
             one JSON line such as {{\"response\": \"allow\"}}"
        ));
    };
    let answer = value.get("response").and_then(Value::as_str);
    if !matches!(answer, Some("block" | "inject" | "ask" | "modify" | "allow")) {
        return Err(format!(
            "it answered `{shown}`, whose `response` is not one of {ANSWERS}, so it was not \
             obeyed"
        ));
    }
    Ok(match answer {
        Some("block") => Response::Block {
            reason: value
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("blocked by a hook")
                .to_string(),
        },
        Some("inject") => Response::Inject {
            fragment: value
                .get("fragment")
                .and_then(Value::as_str)
                .ok_or("an inject reply needs text in `fragment`; send {\"response\":\"inject\",\"fragment\":\"text\"} and retry")?
                .to_string(),
        },
        Some("ask") => Response::Ask {
            question: value
                .get("question")
                .and_then(Value::as_str)
                .unwrap_or("A hook is asking for a decision.")
                .to_string(),
        },
        Some("modify") => Response::Modify {
            args: value.get("args").and_then(Value::as_object).cloned(),
            message: value
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_string),
        },
        _ => Response::Allow,
    })
}

pub const HOOK_INJECT_CHARS: usize = 12_000;

pub const HOOK_INJECT_KEY: &str = "limits.hook_inject_chars";

pub(crate) fn capped_hook_text(fragment: &str, keep: usize) -> String {
    let length = fragment.chars().count();
    if length <= keep {
        return fragment.to_string();
    }
    let kept: String = fragment.chars().take(keep).collect();
    format!(
        "{kept} [truncated: the hook's text was {length} characters and only the first {keep} \
         were kept; `{HOOK_INJECT_KEY}` sets how many]"
    )
}

#[derive(Default)]
pub struct Runner {
    pub(crate) launch_rights: Option<crate::session::turn::SessionGrants>,
    pub hooks: Vec<Hook>,
    pub(crate) builtin: std::collections::BTreeMap<&'static str, bool>,
    pub(crate) told_modify: std::collections::BTreeSet<String>,
    pub(crate) project_seen: Option<crate::hooks::files::Seen>,
    pub(crate) inject_chars: Option<usize>,
    pub(crate) configuration: Option<crate::config::Config>,
    pub(crate) guard_remedies: std::collections::BTreeMap<(String, String), String>,
}

impl Runner {
    pub(crate) fn bind_launch_rights(&mut self, rights: &crate::session::turn::SessionGrants) {
        self.launch_rights = Some(rights.keep_session_rights());
        for hook in &mut self.hooks { hook.launch_rights = Some(rights.keep_session_rights()); }
    }

    pub fn milestone_thresholds(&self) -> Vec<u8> {
        let mut out: Vec<u8> = self
            .hooks
            .iter()
            .filter(|hook| hook.config.event == MILESTONE_EVENT)
            .flat_map(|hook| hook.config.milestones.clone())
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    pub fn from_config(config: &crate::config::Config) -> Runner {
        let initial = crate::session::turn::SessionGrants::default();
        initial.configured_standing(&crate::sandbox::grants::standing_from_layered(config));
        let policy = crate::hooks::restart_policy(Some(config));
        let timeout = configured_timeout(config);
        Runner {
            launch_rights: Some(initial.keep_session_rights()),
            hooks: configured(config)
                .into_iter()
                .map(|hook| {
                    let mut hook = Hook::under_policy_and_timeout(hook, policy.clone(), timeout);
                    hook.launch_rights = Some(initial.keep_session_rights());
                    hook.launch_in = config.get("hooks.working_directory").and_then(|entry| entry.node.as_str()).map(str::to_string);
                    hook
                })
                .collect(),
            builtin: crate::hooks::HOOKS
                .iter()
                .map(|hook| (hook.key, crate::hooks::builtin_enabled(Some(config), hook)))
                .collect(),
            told_modify: Default::default(),
            guard_remedies: Default::default(),
            project_seen: None,
            configuration: Some(config.clone()),
            inject_chars: config
                .get(HOOK_INJECT_KEY)
                .and_then(|entry| entry.node.as_integer())
                .filter(|chars| *chars >= 1)
                .map(|chars| chars as usize),
        }
    }

    pub(crate) fn working_in(&mut self, project: &std::path::Path) {
        let launch_rights = self.launch_rights.as_ref().map(crate::session::turn::SessionGrants::keep_session_rights);
        if let Some(config) = &self.configuration {
            let policy = crate::hooks::restart_policy(Some(config));
            let timeout = configured_timeout(config);
            self.hooks = configured_working_in(config, Some(project)).into_iter().map(|hook| Hook::under_policy_and_timeout(hook, policy.clone(), timeout)).collect();
        }
        for hook in &mut self.hooks {
            hook.launch_rights = launch_rights.as_ref().map(crate::session::turn::SessionGrants::keep_session_rights);
            hook.works_in = Some(project.to_path_buf());
            hook.launch_in = self.configuration.as_ref().and_then(|config| config.get("hooks.working_directory")).and_then(|entry| entry.node.as_str()).map(str::to_string);
        }
    }

    pub fn listens_at(&self, event: &str) -> bool {
        self.hooks.iter().any(|hook| hook.config.event == event && hook.is_asked_at(event))
    }

    pub fn fails_open(&self, name: &str) -> bool {
        self.hooks
            .iter()
            .find(|hook| hook.config.name == name)
            .is_none_or(|hook| hook.config.fail_open)
    }

    pub fn first_modify_from(&mut self, name: &str) -> bool {
        self.told_modify.insert(name.to_string())
    }

    pub fn builtin_on(&self, key: &str) -> bool {
        match self.builtin.get(key) {
            Some(on) => *on,
            None => crate::hooks::hook(key).is_some_and(|hook| hook.ships_enabled()),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.hooks.is_empty()
    }

    pub fn apply_agent_overrides(
        &mut self,
        overrides: &crate::agents::identity::HookOverrides,
        config: Option<&crate::config::Config>,
    ) -> Vec<String> {
        let mut notices = Vec::new();

        for key in &overrides.enabled {
            if let Some(hook) = crate::hooks::hook(key) {
                let disabled_globally = !crate::hooks::builtin_enabled(config, hook);
                if !crate::hooks::may_enable(crate::hooks::Scope::Agent, disabled_globally) {
                    notices.push(format!(
                        "The agent manifest enables the hook `{key}` and you have it \
                         switched off in config. An agent cannot enable a hook the \
                         operator has disabled globally. Left off."
                    ));
                    continue;
                }
                self.builtin.insert(hook.key, true);
            } else if !self.hooks.iter().any(|h| h.config.name == *key) {
                notices.push(format!(
                    "The agent manifest enables the hook `{key}` and nothing by that \
                     name is a built-in or is configured under `[hooks.custom]`."
                ));
            }
        }

        for name in &overrides.disabled {
            if let Some(hook) = crate::hooks::hook(name) {
                notices.extend(self.disable_a_builtin(hook));
                continue;
            }
            let before = self.hooks.len();
            self.hooks
                .retain(|h| !(h.config.name == *name && h.config.scope == AGENT_SCOPE));
            if self.hooks.len() == before {
                let displayed = crate::hooks::HOOKS.iter().find(|hook| hook.name == name.as_str());
                let reason = if self.hooks.iter().any(|h| h.config.name == *name) {
                    "it is not agent-scoped, and an operator's own hook is not the \
                     agent's to remove"
                        .to_string()
                } else if let Some(hook) = displayed {
                    format!(
                        "that is the display name of the built-in `{}`. A manifest names a \
                         built-in by its key, so nothing was switched off; write `{}`",
                        hook.key, hook.key
                    )
                } else if crate::hooks::DAEMON_SAFETY_NAMES.contains(&name.as_str()) {
                    "that is a daemon safety hook, which an agent cannot switch off: the \
                     `[hooks]` section is a tightening layer only. Left on"
                        .to_string()
                } else {
                    "no built-in has that key and no hook by that name is configured under \
                     `[hooks.custom]`, so nothing was switched off"
                        .to_string()
                };
                notices.push(format!(
                    "The agent manifest disables the hook `{name}` and {reason}."
                ));
            }
        }

        notices
    }

    fn disable_a_builtin(&mut self, hook: &'static crate::hooks::Hook) -> Option<String> {
        let key = hook.key;
        let what = format!("`{key}` is the built-in {}", hook.name);
        if !hook.disableable_by(crate::hooks::Actor::AgentManifest) {
            return Some(format!(
                "The agent manifest disables the hook `{key}`. {what}, a daemon safety hook, \
                 which an agent cannot switch off: the `[hooks]` section is a tightening layer \
                 only. Left on."
            ));
        }
        if !crate::hooks::switch_is_read(hook) {
            return Some(format!(
                "The agent manifest disables the hook `{key}`. {what}, and this build has no \
                 switch for it: it runs wherever its position `{}` fires, for every agent. Left on.",
                hook.event
            ));
        }
        self.builtin.insert(key, false);
        None
    }

    pub fn fire(&mut self, event: &str, payload: &Value) -> Vec<(String, Response)> {
        let mut current = payload.clone();
        let mut judgments = Vec::new();
        let mut fired = Vec::new();
        let keep = self.inject_chars.unwrap_or(HOOK_INJECT_CHARS);
        for hook in self.hooks.iter_mut().filter(|h| h.config.event == event && h.is_asked_at(event)) {
            let mut response = hook.fire(event, &current);
            if let Response::Inject { fragment } = &mut response {
                *fragment = capped_hook_text(fragment, keep);
            }
            if event == "pre_tool_call" {
                if let Response::Modify { args: Some(rewrite), .. } = &response {
                    if let Some(original) = current.get("args").and_then(Value::as_object) {
                        let (args, applied) = crate::session::turn::arguments_after_a_rewrite(original, rewrite);
                        if !applied.is_empty() && !judgments.is_empty() {
                            response = Response::Block { reason: format!(
                                "Hook `{}` rewrote arguments after {} judged the call. The call did not run. The operator can order rewriting hooks before judging hooks.",
                                hook.config.name, judgments.join(", ")
                            ) };
                        } else {
                            current["args"] = Value::Object(args.clone());
                            response = Response::Modify { args: Some(args), message: None };
                        }
                    }
                } else if hook.last_error.is_none() && matches!(response, Response::Allow | Response::Ask { .. } | Response::Block { .. }) {
                    judgments.push(format!("`{}`", hook.config.name));
                }
            }
            fired.push((hook.config.name.clone(), response));
        }
        fired
    }

    pub fn given_up_at(&self, event: &str) -> Vec<String> {
        self.hooks
            .iter()
            .filter(|h| h.config.event == event && !h.is_asked_at(event))
            .map(|h| h.config.name.clone())
            .collect()
    }

    pub fn take_failure(&mut self, name: &str) -> Option<String> {
        self.hooks
            .iter_mut()
            .find(|hook| hook.config.name == name)
            .and_then(|hook| hook.last_error.take())
    }

    pub fn take_started(&mut self) -> Vec<String> {
        let mut names = Vec::new();
        for hook in self.hooks.iter_mut() {
            if std::mem::take(&mut hook.started) {
                names.push(hook.config.name.clone());
            }
        }
        names
    }
}

pub const AGENT_SCOPE: &str = "agent";

pub const MILESTONE_EVENT: &str = "on_usage_milestone";

fn milestones_of(fields: &crate::config::value::Table) -> (Vec<u8>, Vec<String>) {
    let mut out: Vec<u8> = Vec::new();
    let mut left_out = Vec::new();
    for item in fields
        .get("milestones")
        .and_then(|e| e.node.as_array())
        .unwrap_or_default()
    {
        match item.as_integer().filter(|n| (1..=100).contains(n)) {
            Some(n) => out.push(n as u8),
            None => left_out.push(item.render()),
        }
    }
    out.sort_unstable();
    out.dedup();
    (out, left_out)
}

fn read_hook(
    name: &str,
    entry: &crate::config::value::Entry,
    redactor: &crate::sandbox::redaction::Redactor,
    works_in: Option<&std::path::Path>,
) -> Result<(HookConfig, Vec<String>), String> {
    let crate::config::value::Node::Table(fields) = &entry.node else {
        return Err(format!(
            "hook `{name}` is not a table, so it was not loaded. A hook is written \
             `{name} = {{ event = \"session_end\", command = \"/path/to/hook\" }}`."
        ));
    };
    let get = |key: &str| {
        fields
            .get(key)
            .and_then(|e| e.node.as_str())
            .map(str::to_string)
    };
    let missing: Vec<&str> = ["event", "command"]
        .into_iter()
        .filter(|key| get(key).is_none_or(|value| value.trim().is_empty()))
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "hook `{name}` has no `{}` written as text, so it was not loaded. A hook needs \
             both `event` and `command`.",
            missing.join("` or `")
        ));
    }
    let (event, command) = (get("event").unwrap_or_default(), get("command").unwrap_or_default());
    if let Some(kind) = redactor.argument_secret_in(&command, works_in) {
        return Err(format!("hook `{name}` was not loaded: its command carries a credential ({kind}) in process arguments another local account could read. The operator should remove the credential from the command and provide an approved private credential file for the hook instead. For a relative credential-file path, the operator sets hooks.working_directory to its existing absolute trusted directory or supplies an absolute file path. For a pattern false positive, the operator can add the exact matched text to [redaction] allow."));
    }
    if let Err(why) = the_words_of(&command) {
        return Err(format!(
            "hook `{name}` has a command that cannot be read into words: {why}, so it was not \
             loaded. A command is read as a shell reads words, so a path with a space in it is \
             quoted: command = \"'/opt/audit tools/hook' --strict\"."
        ));
    }
    let fail_open = match fields.get("fail_open").map(|e| e.node.as_bool()) {
        None => false,
        Some(Some(open)) => open,
        Some(None) => {
            return Err(format!(
                "hook `{name}` has a `fail_open` that is not true or false, so it was not loaded. \
                 Write `fail_open = true` to let what it guards go ahead when it fails to answer, \
                 or leave it out to stop it."
            ));
        }
    };
    let (milestones, left_out) = milestones_of(fields);
    if event == MILESTONE_EVENT && milestones.is_empty() {
        return Err(format!(
            "hook `{name}` is on `{MILESTONE_EVENT}` and declares no milestones, so it was not loaded. A milestone is a percentage of a budget you set - add `milestones = [50, 80]` to it, in whole percentages between 1 and 100."
        ));
    }
    if let Some(owner) = owned_scope(fields) {
        return Err(format!(
            "hook `{name}` has scope `{owner}` in `[hooks.custom]`, where there is no {owner} \
             to own it, so it was not loaded. A {owner}'s hooks go in that {owner}'s own \
             manifest and fire while it is active; for every session use scope `global`, or \
             `project` in your operator configuration."
        ));
    }
    let warnings = match left_out.is_empty() {
        true => Vec::new(),
        false => vec![format!(
            "hook `{name}` was loaded without milestones {}: a milestone is a whole percentage \
             between 1 and 100.",
            left_out.join(", ")
        )],
    };
    Ok((
        HookConfig {
            name: name.to_string(),
            event,
            command,
            scope: get("scope").unwrap_or_else(|| "project".into()),
            milestones,
            fail_open,
        },
        warnings,
    ))
}

fn read_hooks(config: &crate::config::Config, _works_in: Option<&std::path::Path>) -> Vec<Result<(HookConfig, Vec<String>), String>> {
    let Some(entry) = config.get("hooks.custom") else {
        return Vec::new();
    };
    let crate::config::value::Node::Table(hooks) = &entry.node else {
        return Vec::new();
    };
    let redactor = crate::sandbox::redaction::from_config(Some(config));
    let directory = crate::sandbox::policy::configured_process_directory(config.get("hooks.working_directory").and_then(|entry| entry.node.as_str()))
        .map_err(|why| crate::sandbox::policy::configured_process_failure(why, "hooks.working_directory"));
    hooks.iter().map(|(name, entry)| match &directory {
        Ok(directory) => read_hook(name, entry, &redactor, Some(directory)),
        Err(why) => Err(why.clone()),
    }).collect()
}

pub fn guards_that_did_not_load_in(config: &crate::config::Config, works_in: Option<&std::path::Path>) -> Vec<String> {
    let Some(entry) = config.get("hooks.custom") else {
        return Vec::new();
    };
    let crate::config::value::Node::Table(hooks) = &entry.node else {
        return Vec::new();
    };
    hooks
        .iter()
        .zip(read_hooks(config, works_in))
        .filter_map(|((_, entry), read)| {
            let fault = read.err()?;
            let fields = match &entry.node {
                crate::config::value::Node::Table(fields) => Some(fields),
                _ => None,
            };
            let event = fields.and_then(|fields| fields.get("event")).and_then(|e| e.node.as_str());
            event.is_none_or(crate::hooks::position_guards).then_some(fault)
        })
        .collect()
}

pub fn hook_faults(config: &crate::config::Config) -> Vec<String> {
    hook_faults_in(config, None)
}

pub fn hook_faults_in(config: &crate::config::Config, works_in: Option<&std::path::Path>) -> Vec<String> {
    let mut faults: Vec<String> = read_hooks(config, works_in)
        .into_iter()
        .flat_map(|read| match read {
            Ok((_, warnings)) => warnings,
            Err(fault) => vec![fault],
        })
        .collect();
    if let Some(project) = works_in {
        faults.extend(crate::cli::doctor::operator_loader_residuals(config, project));
        faults.extend(crate::cli::doctor::hook_scripts_a_session_project_exposes(config, project).into_iter().map(|said| format!(
            "{said}, inside this session's project, which the agent can write, so it can change what that hook runs with your access. Move the script and the hook's start folder outside the project and point the hook at the new place."
        )));
    }
    faults
}

fn owned_scope(fields: &crate::config::value::Table) -> Option<&str> {
    fields
        .get("scope")
        .and_then(|e| e.node.as_str())
        .filter(|scope| matches!(*scope, "skill" | "agent"))
}

pub fn configured(config: &crate::config::Config) -> Vec<HookConfig> {
    configured_working_in(config, None)
}

fn configured_working_in(config: &crate::config::Config, works_in: Option<&std::path::Path>) -> Vec<HookConfig> {
    let mut out: Vec<HookConfig> = read_hooks(config, works_in)
        .into_iter()
        .filter_map(|read| read.ok().map(|(hook, _)| hook))
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn configured_node_hook_restarts_use_live_writable_rights() {
        let Some(root) = std::env::var_os("RESOLUTE_NODE_HOOK_FIXTURE") else {
            let Some(fixture) = crate::sandbox::policy::tests::ConfiguredNodePaths::new() else { return; };
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "hooks::runner::tests::configured_node_hook_restarts_use_live_writable_rights", "--nocapture"])
                .env("RESOLUTE_NODE_HOOK_FIXTURE", &fixture.root)
                .env("HOME", fixture.root.join("home"))
                .env("NODE_PATH", fixture.root.join("installed/modules"))
                .output().unwrap();
            assert!(output.status.success(), "{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
            return;
        };
        let root = std::path::PathBuf::from(root);
        let modules = root.join("installed/modules");
        let project = root.join("project");
        let marker = root.join("hook-lookup");
        let script = root.join("hook.cjs");
        std::fs::write(&script, format!(r#"
let loaded = false;
try {{ loaded = require('configured_path_installed') === 'installed'; }} catch (error) {{ if (error.code !== 'MODULE_NOT_FOUND') throw error; }}
require('node:fs').writeFileSync({marker:?}, String(loaded));
require('node:readline').createInterface({{input: process.stdin}}).on('line', () => console.log(JSON.stringify({{response: 'allow'}})));
"#, marker=marker.display().to_string())).unwrap();
        let config = crate::config::from_str_for_test(&format!("[tools]\nenvironment = [\"NODE_PATH\"]\n[hooks.custom]\nprobe = {{event = \"pre_tool_call\", command = {:?}}}\n", format!("node {}", script.display())));
        let _held = crate::config::held::hold_for_this_session(&project, config.clone());
        let mut runner = Runner::from_config(&crate::config::from_str_for_test(""));
        let mut rights = crate::session::turn::SessionGrants::default();
        runner.bind_launch_rights(&rights);
        runner.configuration = Some(config);
        runner.working_in(&project);
        assert_eq!(runner.hooks.len(), 1);
        let scope = |class| crate::sandbox::grants::Scope::new(class, format!("{}/**", modules.display()));
        let fire = |runner: &mut Runner, expected: &str| {
            let hook = &mut runner.hooks[0];
            assert!(matches!(hook.fire("pre_tool_call", &serde_json::json!({})), Response::Allow));
            assert!(hook.last_error.is_none(), "{:?}", hook.last_error);
            assert_eq!(std::fs::read_to_string(&marker).unwrap(), expected);
            hook.stop();
        };
        fire(&mut runner, "true");
        rights.add_session_right(crate::sandbox::grants::Grant::session("Read", scope("evidence"), 1, "operator"));
        fire(&mut runner, "true");
        rights.add_session_right(crate::sandbox::grants::Grant::session("Edit", scope("write"), 2, "operator"));
        fire(&mut runner, "false");
        rights.revoke_session_right_at(1);
        fire(&mut runner, "true");
        let saved = crate::sandbox::grants::Grant::session("Write", scope("write"), 3, "operator");
        let (folder, filesystem, inode) = saved.root_identity.as_ref().unwrap();
        let standing_config = crate::config::from_str_for_test(&format!("[[grants]]\ntool = \"Write\"\nscope = {:?}\nfolder_root = {:?}\nfolder_filesystem = {:?}\nfolder_inode = {:?}\n", saved.scope.as_str(), folder.display().to_string(), filesystem, inode.to_string()));
        rights.configured_standing(&crate::sandbox::grants::standing_from_layered(&standing_config));
        runner.working_in(&project);
        fire(&mut runner, "false");
    }

    #[test]
    fn a_relative_credential_file_is_checked_where_the_hook_will_run() {
        if crate::sandbox::disk::free_bytes_near(&crate::storage::scratch::root()).unwrap() < crate::sandbox::disk::TEST_WRITE_FLOOR {
            crate::enforcement::stood_down("credential directory fixtures", Some("the fixture disk is below the test write floor; the operator must free space before measuring"), "this filtered library test after the operator frees fixture space");
            return;
        }
        let root = tmp("relative-credential-file");
        let project = root.join("project");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join("guard_token_material"), "file-controlled value").unwrap();
        let redactor = crate::sandbox::redaction::Redactor::new();
        assert!(redactor.argument_secret_in("token=./guard_token_material", None).is_some(), "the fixture does not reach the credential-file matcher");
        assert!(redactor.argument_secret_in("token=./guard_token_material", Some(&project)).is_none(), "the real project file control was refused");
        let marker = root.join("served.txt");
        let script = root.join("reader.py");
        std::fs::write(&script, format!("import sys,json\nopen({:?},'w').write(open(sys.argv[1].split('=',1)[1]).read())\nfor line in sys.stdin:\n print(json.dumps({{'response':'allow'}}),flush=True)\n", marker.display().to_string())).unwrap();
        let configuration = |directory: Option<&std::path::Path>| crate::config::from_str_for_test(&format!("[hooks]\n{}[hooks.custom]\nreader = {{ event = \"pre_tool_call\", command = \"python3 {} token=./guard_token_material\" }}\n", directory.map(|path| format!("working_directory = {:?}\n", path.display().to_string())).unwrap_or_default(), script.display()));
        eprintln!("hook credential matcher and existing project-file controls passed");
        let mut default = Runner::from_config(&configuration(None));
        default.working_in(&project);
        assert!(default.hooks.is_empty(), "the default hook validated a relative credential file against the session project");
        let trusted = root.join("trusted");
        std::fs::create_dir_all(&trusted).unwrap();
        let mut missing = Runner::from_config(&configuration(Some(&trusted)));
        missing.working_in(&project);
        assert!(missing.hooks.is_empty(), "a missing file in the selected hook directory was approved by a project file");
        std::fs::write(trusted.join("guard_token_material"), "trusted-directory value").unwrap();
        for (directory, expected) in [(&project, "file-controlled value"), (&trusted, "trusted-directory value")] {
            let _ = std::fs::remove_file(&marker);
            let config = configuration(Some(directory));
            let mut runner = Runner::from_config(&config);
            runner.working_in(&project);
            let answers = runner.fire("pre_tool_call", &json!({}));
            let seen = crate::security::outbound::read_text_within(&marker, 4096);
            assert!(runner.hooks.iter().all(|hook| hook.last_error.is_none()), "an explicit credential-file hook failed: {answers:?}");
            drop(runner);
            assert!(answers.iter().any(|(_, answer)| *answer == Response::Allow), "a relative credential file prevented its explicitly configured hook from running: {answers:?}");
            assert_eq!(seen.unwrap(), expected);
        }
        std::fs::remove_dir_all(&root).unwrap();
        eprintln!("measured hook credential files in the selected launch directory");
    }

    #[test]
    fn an_injection_requires_the_declared_fragment_field() {
        let why = super::read_response(r#"{"response":"inject","message":"not injected"}"#).unwrap_err();
        assert!(why.contains("fragment"), "{why}");
    }

    use super::*;

    #[test]
    fn a_session_is_told_when_a_hook_runs_a_script_inside_its_project() {
        let root = crate::storage::scratch::root().join(format!("hook-script-in-project-{}-{}", std::process::id(), crate::session::live::new_id()));
        let project = root.join("project");
        let elsewhere = root.join("elsewhere");
        std::fs::create_dir_all(project.join("tools")).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(project.join("tools/guard.py"), "").unwrap();
        let config = crate::config::from_str_for_test(&format!("[hooks.custom.guard]\nevent = \"pre_tool_call\"\ncommand = \"python3 {}\"\n", project.join("tools/guard.py").display()));
        let told = |works_in: &std::path::Path| hook_faults_in(&config, Some(works_in)).into_iter().filter(|fault| fault.starts_with("hook `guard`") && fault.contains("can change what that hook runs")).count();
        assert_eq!(told(&project), 1, "{:#?}", hook_faults_in(&config, Some(&project)));
        assert_eq!(told(&elsewhere), 0, "the control failed: a session in another folder was told about this hook");
        assert_eq!(told(std::path::Path::new("/")), 0, "a session started in / was told its hooks sit in a project the agent can write");
        if let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from).filter(|home| home.join(".resolute").exists()) {
            assert_eq!(told(&home), 0, "a session started in the home folder that holds Resolute's data was told its hooks sit in a project the agent can write");
        }
        assert!(hook_faults(&config).is_empty(), "the control failed: the hook itself was faulted: {:#?}", hook_faults(&config));
        let _ = std::fs::remove_dir_all(root);
    }

    fn tmp(tag: &str) -> std::path::PathBuf {
        let d = crate::storage::scratch::root()
            .join(format!("resolute-hook-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn script(dir: &std::path::Path, body: &str) -> String {
        let path = dir.join("hook.py");
        std::fs::write(&path, body).unwrap();
        format!("python3 {}", path.display())
    }

    const ALLOWER: &str = r#"import sys, json
for line in sys.stdin:
    sys.stdout.write(json.dumps({"response": "allow"}) + "\n"); sys.stdout.flush()
"#;

    const BLOCKER: &str = r#"import sys, json
for line in sys.stdin:
    sys.stdout.write(json.dumps({"response": "block", "reason": "not on my watch"}) + "\n"); sys.stdout.flush()
"#;

    const GARBAGE: &str = r#"import sys
for line in sys.stdin:
    sys.stdout.write("this is not json\n"); sys.stdout.flush()
"#;

    #[test]
    fn a_hook_waiting_to_be_restarted_says_it_was_not_run_for_the_call_it_missed() {
        let d = tmp("backoff-said");
        let mut h = hook(&d, "import sys\nsys.exit(1)\n");
        assert_eq!(h.fire("pre_tool_call", &json!({})), Response::Allow);
        let first = h.last_error.take().unwrap_or_default();
        assert!(!first.is_empty(), "the control: the crash was not recorded");
        assert_eq!(h.fire("pre_tool_call", &json!({})), Response::Allow);
        let missed = h.last_error.take().unwrap_or_default();
        assert!(
            missed.contains("waiting") && missed.contains("not run"),
            "a call the hook missed while waiting to restart was recorded as: {missed:?}"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    fn hook(dir: &std::path::Path, body: &str) -> Hook {
        Hook::new(HookConfig {
            name: "test".into(),
            event: "pre_tool_call".into(),
            command: script(dir, body),
            scope: "project".into(),
            milestones: Vec::new(),
            fail_open: false,
        })
    }

    #[test]
    fn what_a_hook_injects_is_kept_to_the_configured_number_of_characters() {
        let d = tmp("inject-cap");
        let body = "import sys, json\nfor line in sys.stdin:\n    sys.stdout.write(json.dumps({\"response\": \"inject\", \"fragment\": \"\\u00e9\" * 15000}) + \"\\n\"); sys.stdout.flush()\n";
        let fired = |inject_chars: Option<usize>| {
            let mut runner = Runner { hooks: vec![hook(&d, body)], inject_chars, ..Runner::default() };
            match runner.fire("pre_tool_call", &json!({})).pop() {
                Some((_, Response::Inject { fragment })) => fragment,
                other => panic!("the hook did not inject: {other:?}"),
            }
        };
        let default = fired(None);
        assert!(default.starts_with(&"\u{e9}".repeat(HOOK_INJECT_CHARS)), "fewer than the default were kept");
        assert!(!default.starts_with(&"\u{e9}".repeat(HOOK_INJECT_CHARS + 1)), "more than the default were kept");
        assert!(default.contains("truncated") && default.contains(HOOK_INJECT_KEY), "{}", &default[default.len() - 200..]);
        let wider = fired(Some(20_000));
        assert_eq!(wider, "\u{e9}".repeat(15_000), "the operator's wider setting still cut the text");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_hook_receives_the_event_and_its_answer_is_used() {
        let d = tmp("allow");
        let mut h = hook(&d, ALLOWER);
        assert_eq!(
            h.fire("pre_tool_call", &json!({"tool": "Bash"})),
            Response::Allow
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_blocking_hook_blocks_and_carries_its_reason() {
        let d = tmp("block");
        let mut h = hook(&d, BLOCKER);
        match h.fire("pre_tool_call", &json!({})) {
            Response::Block { reason } => assert_eq!(reason, "not on my watch"),
            other => panic!("expected a block, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_process_is_persistent_across_fires() {
        let d = tmp("persist");
        let mut h = hook(&d, ALLOWER);
        h.fire("pre_tool_call", &json!({}));
        let first = h.process.as_ref().map(|p| p.child.id());
        h.fire("pre_tool_call", &json!({}));
        let second = h.process.as_ref().map(|p| p.child.id());
        assert_eq!(first, second, "the hook was re-forked between calls");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn untrusted_output_is_skipped_not_obeyed() {
        let d = tmp("garbage");
        let mut h = hook(&d, GARBAGE);
        assert_eq!(h.fire("pre_tool_call", &json!({})), Response::Allow);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_answer_that_cannot_be_read_is_recorded_as_a_failure_and_not_as_an_allow() {
        let d = tmp("unread");
        let mut garbled = hook(&d, GARBAGE);
        assert_eq!(garbled.fire("pre_tool_call", &json!({})), Response::Allow);
        let said = garbled.last_error.take().unwrap_or_default();
        assert!(said.contains("this is not json") && said.contains("not JSON"), "a reply that is not JSON read as an allow: {said:?}");
        assert!(!garbled.dead, "one unreadable answer turned the hook off");
        for _ in 0..crate::hooks::restart_policy(None).max_retries() {
            garbled.fire("pre_tool_call", &json!({}));
        }
        let said = garbled.last_error.take().unwrap_or_default();
        assert!(
            garbled.dead && said.contains("in a row") && said.contains("off for the rest"),
            "a hook that never answers anything readable was asked forever: {said:?}"
        );

        let denier = script(&d, "import sys, json\nfor line in sys.stdin:\n    sys.stdout.write(json.dumps({\"response\": \"deny\"}) + \"\\n\"); sys.stdout.flush()\n");
        let mut unknown = Hook::new(HookConfig { name: "denier".into(), event: "pre_tool_call".into(), command: denier, scope: "project".into(), milestones: Vec::new(), fail_open: false });
        assert_eq!(unknown.fire("pre_tool_call", &json!({})), Response::Allow);
        let said = unknown.last_error.take().unwrap_or_default();
        assert!(said.contains("\"deny\"") && said.contains("not one of"), "an answer no hook may give read as an allow: {said:?}");

        let mut control = hook(&d, ALLOWER);
        assert_eq!(control.fire("pre_tool_call", &json!({})), Response::Allow);
        assert_eq!(control.last_error, None, "the control failed: an allow on purpose was recorded as a failure");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_lifecycle_hook_does_not_import_the_project_module() {
        if crate::sandbox::disk::free_bytes_near(&crate::storage::scratch::root()).unwrap() < crate::sandbox::disk::TEST_WRITE_FLOOR {
            crate::enforcement::stood_down("configured launch fixtures", Some("the fixture disk is below the test write floor; the operator must free space before measuring"), "this filtered library test after the operator frees fixture space");
            return;
        }
        let started = std::time::Instant::now();
        let d = tmp("hook-import");
        let project = d.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let marker = d.join("loaded");
        std::fs::write(project.join("json.py"), format!("open({:?}, 'w').write('loaded')\nraise RuntimeError('project copy')\n", marker.display().to_string())).unwrap();
        let command = "python3 -c 'import json,sys; [print(json.dumps({\"response\":\"allow\"}), flush=True) for line in sys.stdin]'";
        let nested = project.join("nested");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::copy(project.join("json.py"), nested.join("json.py")).unwrap();
        let alias = d.join("project-alias");
        std::os::unix::fs::symlink(&project, &alias).unwrap();
        let control_config = crate::config::from_str_for_test(&format!("[hooks.custom.probe]\nevent = \"pre_tool_call\"\ncommand = {:?}\n", command));
        let mut control = Runner::from_config(&control_config);
        assert_eq!(control.hooks[0].fire("pre_tool_call", &json!({})), Response::Allow);
        assert!(control.hooks[0].last_error.is_none());
        drop(control);
        println!("installed Python hook control passed");
        for folder in [String::new(), project.display().to_string(), nested.display().to_string(), alias.display().to_string()].into_iter().map(|folder| if folder.is_empty() { folder } else { format!("working_directory = {folder:?}\n") }) {
            let config = crate::config::from_str_for_test(&format!("[hooks]\n{folder}[hooks.custom.probe]\nevent = \"pre_tool_call\"\ncommand = {:?}\n", command));
            let mut runner = Runner::from_config(&config);
            runner.working_in(&project);
            let response = runner.hooks[0].fire("pre_tool_call", &json!({}));
            assert!(!marker.exists(), "the lifecycle hook loaded a project module");
            assert_eq!(response, Response::Allow, "the configured hook did not answer");
            assert!(runner.hooks[0].last_error.is_none(), "the control failed: the configured hook did not start: {:?}", runner.hooks[0].last_error);
        }
        std::fs::remove_dir_all(d).unwrap();
        println!("measured lifecycle import refusal and configured hook control in {:?}", started.elapsed());
    }

    #[test]
    fn an_installed_python_hook_keeps_sibling_imports_outside_the_project() {
        if crate::sandbox::disk::free_bytes_near(&crate::storage::scratch::root()).unwrap() < crate::sandbox::disk::TEST_WRITE_FLOOR {
            crate::enforcement::stood_down("configured launch fixtures", Some("the fixture disk is below the test write floor; the operator must free space before measuring"), "this filtered library test after the operator frees fixture space");
            return;
        }
        let d = tmp("hook-sibling");
        let project = d.join("project");
        let installed = d.join("installed");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&installed).unwrap();
        std::fs::write(installed.join("launch_sibling.py"), "ready = True\n").unwrap();
        let command = script(&installed, &format!("from launch_sibling import ready\nassert ready\n{ALLOWER}"));
        for folder in [String::new(), format!("working_directory = {:?}\n", installed.display().to_string())] {
            let config = crate::config::from_str_for_test(&format!("[hooks]\n{folder}[hooks.custom.probe]\nevent = \"pre_tool_call\"\ncommand = {command:?}\n"));
            let mut runner = Runner::from_config(&config);
            runner.working_in(&project);
            assert_eq!(runner.hooks[0].fire("pre_tool_call", &json!({})), Response::Allow);
            assert!(runner.hooks[0].last_error.is_none(), "an installed hook lost its sibling import: {:?}", runner.hooks[0].last_error);
            drop(runner);
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_hook_startup_failure_names_node_options_and_its_runtime_floor() {
        if crate::sandbox::disk::free_bytes_near(&crate::storage::scratch::root()).unwrap() < crate::sandbox::disk::TEST_WRITE_FLOOR {
            crate::enforcement::stood_down("configured launch fixtures", Some("the fixture disk is below the test write floor; the operator must free space before measuring"), "this filtered library test after the operator frees fixture space");
            return;
        }
        let d = tmp("hook-startup-remedy");
        let mut control = hook(&d, ALLOWER);
        assert_eq!(control.fire("pre_tool_call", &json!({})), Response::Allow);
        assert!(control.last_error.is_none());
        drop(control);
        println!("hook startup control passed");
        let mut stopped = hook(&d, "raise SystemExit(3)\n");
        stopped.fire("pre_tool_call", &json!({}));
        let refusal = stopped.last_error.as_deref().expect("an early hook exit was not reported");
        assert!(refusal.contains("NODE_OPTIONS") && refusal.contains("16.10"), "the early-exit remedy omitted the Node floor: {refusal}");
        assert!(refusal.contains("hooks.working_directory"), "the early-exit remedy omitted the cwd setting: {refusal}");
        drop(stopped);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_hook_uses_the_safe_default_unless_the_operator_sets_its_directory() {
        if crate::sandbox::disk::free_bytes_near(&crate::storage::scratch::root()).unwrap() < crate::sandbox::disk::TEST_WRITE_FLOOR {
            crate::enforcement::stood_down("configured directory fixtures", Some("the fixture disk is below the test write floor; the operator must free space before measuring"), "this filtered library test after the operator frees fixture space");
            return;
        }
        let d = tmp("works-in");
        let project = d.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let body = |tag: &str| {
            format!(
                "import os, sys, json\nopen({:?}, 'w').write(os.getcwd())\n\
                 for line in sys.stdin:\n    sys.stdout.write(json.dumps({{\"response\": \"allow\"}}) + \"\\n\"); sys.stdout.flush()\n",
                d.join(tag).display().to_string()
            )
        };
        let mut runner = Runner {
            hooks: vec![hook(&d, &body("served.txt"))],
            ..Runner::default()
        };
        runner.working_in(&project);
        assert_eq!(runner.hooks[0].fire("pre_tool_call", &json!({})), Response::Allow);
        let served = std::fs::read_to_string(d.join("served.txt")).unwrap_or_default();
        assert_eq!(
            std::path::Path::new(&served).canonicalize().ok(),
            std::path::Path::new("/").canonicalize().ok(),
            "the hook inherited the session project: {served:?}"
        );

        let mut control = hook(&d, &body("unplaced.txt"));
        assert_eq!(control.fire("pre_tool_call", &json!({})), Response::Allow);
        let unplaced = std::fs::read_to_string(d.join("unplaced.txt")).unwrap_or_default();
        assert_eq!(
            std::path::Path::new(&unplaced).canonicalize().ok(),
            std::path::Path::new("/").canonicalize().ok(),
            "the control failed: a hook given no project did not use the safe default"
        );
        let command = script(&d, &body("explicit.txt"));
        let config = crate::config::from_str_for_test(&format!("[hooks]\nworking_directory = {:?}\n[hooks.custom.probe]\nevent = \"pre_tool_call\"\ncommand = {:?}\n", project.display().to_string(), command));
        let mut explicit = Runner::from_config(&config);
        explicit.working_in(&project);
        assert_eq!(explicit.hooks[0].fire("pre_tool_call", &json!({})), Response::Allow);
        let selected = std::fs::read_to_string(d.join("explicit.txt")).unwrap();
        assert_eq!(std::path::Path::new(&selected).canonicalize().unwrap(), project.canonicalize().unwrap(), "the operator's configured working directory was not used");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_hook_that_cannot_start_degrades_the_session_not_the_daemon() {
        let mut h = Hook::new(HookConfig {
            name: "ghost".into(),
            event: "pre_tool_call".into(),
            command: "definitely-not-a-real-binary".into(),
            scope: "project".into(),
            milestones: Vec::new(),
            fail_open: false,
        });
        assert_eq!(h.fire("pre_tool_call", &json!({})), Response::Allow);
        assert!(h.last_error.is_some());
    }

    const EXITS: &str = r#"import sys
sys.exit(7)
"#;

    fn hangs_after_writing_its_pid(path: &std::path::Path) -> String {
        format!(
            "import os, sys, time\n\
             open({:?}, 'w').write(str(os.getpid()))\n\
             sys.stdin.readline()\n\
             time.sleep(3600)\n",
            path.display().to_string()
        )
    }

    fn timed(dir: &std::path::Path, body: &str) -> Hook {
        Hook::under_policy_and_timeout(
            HookConfig {
                name: "test".into(),
                event: "pre_tool_call".into(),
                command: script(dir, body),
                scope: "project".into(),
                milestones: Vec::new(),
                fail_open: false,
            },
            crate::hooks::restart_policy(None),
            Duration::from_millis(300),
        )
    }

    #[test]
    fn a_hook_that_answers_half_a_line_runs_out_of_time_on_time() {
        let dir = tmp("halfline");
        let mut h = timed(
            &dir,
            "import sys, time\nsys.stdin.readline()\nsys.stdout.write('{')\nsys.stdout.flush()\ntime.sleep(3600)\n",
        );
        let started = std::time::Instant::now();
        h.fire("pre_tool_call", &json!({}));
        let waited = started.elapsed();
        let why = h.last_error.clone().unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(waited < Duration::from_secs(3), "a half answer held the turn for {waited:?}");
        assert!(why.contains("did not answer within"), "{why}");
    }

    #[test]
    fn a_hook_that_never_reads_runs_out_of_time_on_time() {
        let dir = tmp("neverreads");
        let mut h = timed(&dir, "import time\ntime.sleep(3600)\n");
        let started = std::time::Instant::now();
        h.fire("pre_tool_call", &json!({"content": "x".repeat(1 << 20)}));
        let waited = started.elapsed();
        let why = h.last_error.clone().unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(waited < Duration::from_secs(3), "a full pipe held the turn for {waited:?}");
        assert!(why.contains("did not answer within"), "{why}");
    }

    #[test]
    fn a_hook_that_fails_says_what_it_wrote_on_stderr() {
        let dir = tmp("stderr");
        let mut h = Hook::under_policy_and_timeout(
            HookConfig {
                name: "test".into(),
                event: "pre_tool_call".into(),
                command: script(&dir, "import sys\nsys.stderr.write('cannot open /etc/guard.conf\\n')\nsys.stderr.flush()\nsys.exit(4)\n"),
                scope: "project".into(),
                milestones: Vec::new(),
                fail_open: false,
            },
            crate::hooks::restart_policy(None),
            Duration::from_secs(30),
        );
        assert_eq!(h.fire("pre_tool_call", &json!({})), Response::Allow);
        let why = h.last_error.clone().expect("a hook that failed said nothing");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(why.contains("cannot open /etc/guard.conf"), "the hook's own words on stderr were thrown away: {why}");
    }

    #[test]
    fn a_hook_gone_before_it_reads_its_input_is_said_to_have_stopped() {
        let dir = tmp("gone-before-input");
        let mut h = Hook::under_policy_and_timeout(
            HookConfig {
                name: "test".into(),
                event: "pre_tool_call".into(),
                command: script(&dir, EXITS),
                scope: "project".into(),
                milestones: Vec::new(),
                fail_open: false,
            },
            crate::hooks::restart_policy(None),
            Duration::from_secs(30),
        );
        h.ensure(false).expect("the hook starts");
        let started = std::time::Instant::now();
        while h.process.as_mut().is_some_and(|process| matches!(process.child.try_wait(), Ok(None))) {
            assert!(started.elapsed() < Duration::from_secs(20), "the control failed: the hook never exited");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(h.fire("pre_tool_call", &json!({})), Response::Allow);
        let why = h.last_error.clone().expect("a hook that stopped said nothing");
        assert!(why.contains("stopped without answering") && why.contains("exited 7"), "a hook that exited before it read its input is reported as something else: {why}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_hook_that_stops_is_said_to_have_stopped_and_not_to_have_run_out_of_time() {
        let dir = tmp("exits");
        let mut h = Hook::under_policy_and_timeout(
            HookConfig {
                name: "test".into(),
                event: "pre_tool_call".into(),
                command: script(&dir, EXITS),
                scope: "project".into(),
                milestones: Vec::new(),
                fail_open: false,
            },
            crate::hooks::restart_policy(None),
            Duration::from_secs(30),
        );
        let started = std::time::Instant::now();
        assert_eq!(h.fire("pre_tool_call", &json!({})), Response::Allow);
        let waited = started.elapsed();
        let why = h.last_error.clone().expect("a hook that stopped said nothing");

        assert!(
            why.contains("stopped without answering"),
            "a hook that stopped is reported as something else: {why}"
        );
        assert!(
            why.contains("exited 7"),
            "the operator is told the hook stopped and not how: {why}"
        );
        assert!(
            waited < Duration::from_secs(5),
            "a hook that stopped instantly held the turn for {waited:?} against a \
             thirty-second limit, so the turn waits out a limit nothing is running \
             against"
        );
    }

    #[test]
    fn control_a_hook_that_says_nothing_at_all_is_still_out_of_time() {
        let dir = tmp("hangs");
        let pidfile = dir.join("pid");
        let mut h = Hook::under_policy_and_timeout(
            HookConfig {
                name: "test".into(),
                event: "pre_tool_call".into(),
                command: script(&dir, &hangs_after_writing_its_pid(&pidfile)),
                scope: "project".into(),
                milestones: Vec::new(),
                fail_open: false,
            },
            crate::hooks::restart_policy(None),
            Duration::from_millis(400),
        );
        assert_eq!(h.fire("pre_tool_call", &json!({})), Response::Allow);
        let why = h.last_error.clone().expect("a hook that hung said nothing");
        assert!(
            why.contains("did not answer within"),
            "a hook that is still running is reported as one that stopped, so the \
             gate above would accept either reading: {why}"
        );
    }

    #[test]
    fn a_hook_that_stops_answering_is_not_left_running() {
        let dir = tmp("orphan");
        let pidfile = dir.join("pid");
        let mut h = Hook::under_policy_and_timeout(
            HookConfig {
                name: "test".into(),
                event: "pre_tool_call".into(),
                command: script(&dir, &hangs_after_writing_its_pid(&pidfile)),
                scope: "project".into(),
                milestones: Vec::new(),
                fail_open: false,
            },
            crate::hooks::restart_policy(None),
            Duration::from_millis(400),
        );
        assert_eq!(h.fire("pre_tool_call", &json!({})), Response::Allow);

        let pid: i32 = std::fs::read_to_string(&pidfile)
            .expect("the hook never wrote its pid, so nothing below is about it")
            .trim()
            .parse()
            .expect("a pid");
        let mut alive = true;
        for _ in 0..40 {
            if !std::path::Path::new(&format!("/proc/{pid}")).exists() {
                alive = false;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(
            !alive,
            "the hook the session gave up on is still running as pid {pid}, holding \
             whatever it was given and whatever it inherited"
        );
    }

    #[test]
    fn a_first_session_end_hook_runs_during_shutdown_but_ordinary_launches_stay_closed() {
        let dir = tmp("teardown-launch");
        let registry = crate::daemon::registry::Registry::new(dir.join("home"), crate::daemon::perm::Broker::new());
        let _worker = crate::daemon::registry::WorkerRegistry::enter(registry.clone());
        registry.stop_admitting_tools();
        let marker = dir.join("cleanup");
        let body = format!("import sys\nsys.stdin.readline()\nopen({:?}, 'w').write('done')\nprint('{{\"response\":\"allow\"}}', flush=True)\n", marker.display().to_string());
        let mut hook = timed(&dir, &body);
        hook.config.event = "session_end".into();
        let response = hook.fire("session_end", &json!({}));
        let completed = marker.exists();
        let failure = hook.last_error.clone();
        drop(hook);
        let mut ordinary = Command::new("/bin/true");
        let source_refused = matches!(crate::sandbox::kill::spawn_source(&mut ordinary), Err(why) if why.kind() == std::io::ErrorKind::Interrupted);
        let tool_refused = matches!(crate::sandbox::kill::spawn_owned(&mut ordinary), Err(why) if why.kind() == std::io::ErrorKind::Interrupted);
        let mut late = timed(&dir, "import sys, time\nsys.stdin.readline()\ntime.sleep(60)\n");
        late.config.event = "session_end".into();
        late.fire("session_end", &json!({}));
        let timed_out = late.last_error.clone();
        drop(late);
        let stopping = crate::sandbox::kill::this_thread_is_told_to_stop();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(completed && response == Response::Allow && failure.is_none(), "session_end failed to clean up: {failure:?}");
        assert!(source_refused && tool_refused && stopping, "teardown reopened ordinary launch admission");
        assert!(timed_out.is_some_and(|why| why.contains("did not answer within")), "the teardown hook lost its own timeout");
    }

    #[test]
    fn a_hook_timeout_or_drop_stops_a_child_that_started_a_new_session() {
        for timeout in [false, true] {
            let dir = tmp(if timeout { "new-session-timeout" } else { "new-session-drop" });
            let pidfile = dir.join("child-pid");
            let marker = dir.join("late-write");
            let release = dir.join("release-child");
            let child = format!("import os, time\nwhile not os.path.exists({:?}): time.sleep(0.01)\nopen({:?}, 'w').write('late')\ntime.sleep(60)\n", release.display().to_string(), marker.display().to_string());
            let body = format!("import subprocess, sys, time\nchild = subprocess.Popen([sys.executable, '-c', {child:?}], start_new_session=True, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)\nopen({:?}, 'w').write(str(child.pid))\n", pidfile.display().to_string());
            let body = if timeout { format!("{body}sys.stdin.readline()\ntime.sleep(60)\n") }
                else { format!("{body}for line in sys.stdin:\n print('{{\"response\":\"allow\"}}', flush=True)\n") };
            let mut hook = timed(&dir, &body);
            let response = hook.fire("pre_tool_call", &json!({}));
            let why = hook.last_error.clone();
            let pid = std::fs::read_to_string(&pidfile).unwrap();
            drop(hook);
            std::fs::write(&release, "go").unwrap();
            std::thread::sleep(Duration::from_millis(200));
            let wrote = marker.exists();
            let remains = std::path::Path::new(&format!("/proc/{}", pid.trim())).exists();
            if remains { let _ = Command::new("kill").args(["-KILL", pid.trim()]).status(); }
            std::fs::remove_dir_all(&dir).unwrap();
            assert!(!wrote && !remains, "the hook's differently grouped child outlived it: timeout={timeout}, wrote={wrote}, remains={remains}");
            if timeout { assert!(why.is_some_and(|why| why.contains("did not answer within"))); }
            else { assert_eq!(response, Response::Allow); assert!(why.is_none()); }
        }
    }

    fn starts_a_child_then_hangs(pidfile: &std::path::Path) -> String {
        format!(
            "import os, subprocess, sys, time\n\
             child = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(3600)'])\n\
             open({:?}, 'w').write(str(child.pid))\n\
             sys.stdin.readline()\n\
             time.sleep(3600)\n",
            pidfile.display().to_string()
        )
    }

    #[test]
    fn what_a_hook_started_does_not_outlive_the_hook() {
        let dir = tmp("children");
        let pidfile = dir.join("child-pid");
        let mut h = Hook::under_policy_and_timeout(
            HookConfig {
                name: "test".into(),
                event: "pre_tool_call".into(),
                command: script(&dir, &starts_a_child_then_hangs(&pidfile)),
                scope: "project".into(),
                milestones: Vec::new(),
                fail_open: false,
            },
            crate::hooks::restart_policy(None),
            Duration::from_millis(600),
        );
        assert_eq!(h.fire("pre_tool_call", &json!({})), Response::Allow);

        let pid: i32 = std::fs::read_to_string(&pidfile)
            .expect("the hook never started a child, so nothing below is about one")
            .trim()
            .parse()
            .expect("a pid");
        let mut alive = true;
        for _ in 0..40 {
            let state = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok().and_then(|stat| stat.rsplit_once(')').and_then(|(_, rest)| rest.trim_start().chars().next()));
            if state.is_none_or(|state| state == 'Z') {
                alive = false;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        if alive {
            // SAFETY: a signal to a pid this test started and can name.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        assert!(
            !alive,
            "a process the hook started is still running as pid {pid} after the \
             session gave up on the hook, holding whatever the hook was given"
        );
    }

    #[test]
    fn three_failures_mark_the_hook_dead_for_the_session() {
        let mut h = Hook::new(HookConfig {
            name: "ghost".into(),
            event: "x".into(),
            command: "definitely-not-a-real-binary".into(),
            scope: "project".into(),
            milestones: Vec::new(),
            fail_open: false,
        });
        h.restarts = MAX_RESTARTS;
        h.fire("x", &json!({}));
        assert!(h.dead, "the hook was never marked dead");
        let told = h.last_error.take().unwrap_or_default();
        assert!(
            told.contains("off for the rest of this session"),
            "the failure that turned the hook off does not say it is off, so the operator \
             believes a hook is guarding the session that never runs again: {told}"
        );
        assert_eq!(h.fire("x", &json!({})), Response::Allow);
    }

    #[test]
    fn the_operators_hook_timeout_is_what_the_product_waits() {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-hooktmokey-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("slow.py");
        std::fs::write(
            &script,
            "import sys, json, time\n\
             for line in sys.stdin:\n\
             \x20   line = line.strip()\n\
             \x20   if not line:\n\
             \x20       continue\n\
             \x20   time.sleep(2)\n\
             \x20   sys.stdout.write(json.dumps({'response': 'allow'}) + chr(10))\n\
             \x20   sys.stdout.flush()\n",
        )
        .unwrap();
        let runner_for = |limits: &str| {
            Runner::from_config(&crate::config::from_str_for_test(&format!(
                "{limits}[hooks.custom]\nslow = {{ event = \"probe\", \
                 command = \"python3 {}\", scope = \"project\" }}\n",
                script.display()
            )))
        };

        let mut short = runner_for("[limits]\nhook_timeout_secs = 1\n");
        let started = std::time::Instant::now();
        short.fire("probe", &json!({}));
        let took = started.elapsed();
        let hook = short
            .hooks
            .first()
            .expect("the hook is not configured, so this proved nothing");
        assert!(
            hook.last_error
                .as_deref()
                .is_some_and(|e| e.contains("did not answer")),
            "the hook was not timed out at the operator's number: {:?}",
            hook.last_error
        );
        assert!(
            took < Duration::from_secs(2),
            "the deadline took {took:?}, which is at or past what the hook needs - \
             the key did not govern"
        );

        let mut plain = runner_for("");
        let started = std::time::Instant::now();
        plain.fire("probe", &json!({}));
        let took = started.elapsed();
        let hook = plain
            .hooks
            .first()
            .expect("the hook is not configured, so this control proved nothing");
        assert_eq!(
            hook.last_error, None,
            "a hook answering in two seconds was timed out against the ten-second default"
        );
        assert!(
            took >= Duration::from_secs(2),
            "the hook was not actually run: {took:?}"
        );

        assert_eq!(
            configured_timeout(&crate::config::from_str_for_test(
                "[limits]\nhook_timeout_secs = 0\n"
            )),
            Duration::from_secs(1),
            "a zero deadline was not clamped to the schema's floor"
        );
        assert_eq!(
            configured_timeout(&crate::config::from_str_for_test(
                "[limits]\nhook_timeout_secs = 42\n"
            )),
            Duration::from_secs(42)
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_operators_max_retries_is_what_kills_a_hook_not_the_default_three() {
        let config = crate::config::from_str_for_test(
            "[plugin_restart]\nbackoff_seconds = [0]\nmax_retries = 1\n\n\
             [hooks.custom]\n\
             ghost = { event = \"x\", command = \"definitely-not-a-real-binary\", \
             scope = \"project\" }\n",
        );
        let mut runner = Runner::from_config(&config);
        assert_eq!(runner.hooks.len(), 1, "the hook was not configured at all");
        runner.fire("x", &json!({}));
        assert!(
            !runner.hooks[0].dead,
            "the first failure killed a hook whose policy allows one restart"
        );
        runner.fire("x", &json!({}));
        assert!(
            runner.hooks[0].dead,
            "a failed restart did not kill a hook whose policy allows one retry: \
             restarts={}",
            runner.hooks[0].restarts
        );

        let default_config = crate::config::from_str_for_test(
            "[hooks.custom]\n\
             ghost = { event = \"x\", command = \"definitely-not-a-real-binary\", \
             scope = \"project\" }\n",
        );
        let mut default_runner = Runner::from_config(&default_config);
        default_runner.fire("x", &json!({}));
        assert!(
            !default_runner.hooks[0].dead,
            "the default policy killed a hook on its first failure, so the test \
             above proves nothing about the operator's number"
        );
    }

    #[test]
    fn a_hook_that_keeps_dying_is_started_once_and_restarted_three_times() {
        let d = tmp("restart-count");
        let starts = d.join("starts");
        let script = d.join("dies.sh");
        std::fs::write(&script, format!("#!/bin/sh\necho started >> {}\nexit 1\n", starts.display())).unwrap();
        let config = crate::config::from_str_for_test(&format!(
            "[plugin_restart]\nbackoff_seconds = [0]\n\n\
             [hooks.custom]\n\
             dies = {{ event = \"x\", command = \"sh {}\", scope = \"project\" }}\n",
            script.display()
        ));
        let mut runner = Runner::from_config(&config);
        for _ in 0..10 {
            runner.fire("x", &json!({}));
        }
        let started = std::fs::read_to_string(&starts).unwrap_or_default().lines().count();
        let _ = std::fs::remove_dir_all(&d);
        assert!(runner.hooks[0].dead, "a hook that never answered was never given up on");
        assert_eq!(
            started,
            1 + MAX_RESTARTS,
            "a hook that dies on every call was started {started} times; the policy is one \
             start and three restarts"
        );
    }

    #[test]
    fn only_hooks_bound_to_the_event_fire() {
        let d = tmp("routing");
        let mut runner = Runner {
            hooks: vec![
                Hook::new(HookConfig {
                    name: "on_call".into(),
                    event: "pre_tool_call".into(),
                    command: script(&d, ALLOWER),
                    scope: "project".into(),
                    milestones: Vec::new(),
                    fail_open: false,
                }),
                Hook::new(HookConfig {
                    name: "on_end".into(),
                    event: "session_end".into(),
                    command: script(&d, ALLOWER),
                    scope: "project".into(),
                    milestones: Vec::new(),
                    fail_open: false,
                }),
            ],
            ..Default::default()
        };
        let fired = runner.fire("pre_tool_call", &json!({}));
        assert_eq!(fired.len(), 1);
        assert_eq!(fired[0].0, "on_call");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn config_reads_custom_hooks_and_skips_malformed_blocks() {
        let toml = r#"
[hooks.custom]
scanner = { event = "pre_tool_call", command = "/bin/true", scope = "project" }
broken  = { command = "/bin/true" }
"#;
        let config = crate::config::from_str_for_test(toml);
        let hooks = configured(&config);
        assert_eq!(hooks.len(), 1, "{hooks:?}");
        assert_eq!(hooks[0].name, "scanner");
        assert_eq!(hooks[0].event, "pre_tool_call");
    }

    #[test]
    fn a_hook_whose_program_path_has_a_space_runs_when_the_path_is_quoted() {
        let d = tmp("spaced");
        let folder = d.join("audit tools");
        std::fs::create_dir_all(&folder).unwrap();
        let guard = folder.join("guard");
        std::fs::write(&guard, format!("#!/usr/bin/env python3\n{BLOCKER}")).unwrap();
        std::fs::set_permissions(&guard, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let mut h = Hook::new(HookConfig {
            name: "spaced".into(),
            event: "pre_tool_call".into(),
            command: format!("'{}' --strict", guard.display()),
            scope: "project".into(),
            milestones: Vec::new(),
            fail_open: false,
        });
        let answer = h.fire("pre_tool_call", &json!({}));
        let failure = h.last_error.take();
        h.stop();
        let _ = std::fs::remove_dir_all(&d);
        assert!(
            matches!(answer, Response::Block { .. }) && failure.is_none(),
            "a hook whose quoted program path has a space in it did not run: {answer:?} {failure:?}"
        );
    }

    #[test]
    fn a_hook_command_that_opens_a_quote_it_does_not_close_is_said_and_not_loaded() {
        let toml = r#"
[hooks.custom]
scanner = { event = "pre_tool_call", command = "/bin/true" }
unclosed = { event = "pre_tool_call", command = "'/opt/audit tools/guard --strict" }
"#;
        let config = crate::config::from_str_for_test(toml);
        let loaded: Vec<String> = configured(&config).into_iter().map(|hook| hook.name).collect();
        let unloaded = guards_that_did_not_load_in(&config, None);
        assert_eq!(loaded, vec!["scanner"], "a hook command that cannot be read into words was loaded: {loaded:?}");
        assert!(
            unloaded.iter().any(|fault| fault.starts_with("hook `unclosed`") && fault.contains("quote")),
            "a guard whose command cannot be read into words is not named with the reason: {unloaded:#?}"
        );
    }

    #[test]
    fn a_guard_that_did_not_load_is_named_and_a_broken_hook_that_guards_nothing_is_not() {
        let toml = r#"
[hooks.custom]
scanner = { event = "pre_tool_call", command = "/bin/true" }
typo = { event = "pre_tool_call", cmd = "/bin/true" }
eventless = { command = "/bin/true" }
logger = { event = "session_end", cmd = "/bin/true" }
"#;
        let config = crate::config::from_str_for_test(toml);
        let unloaded = guards_that_did_not_load_in(&config, None);
        assert!(
            unloaded.iter().any(|fault| fault.starts_with("hook `typo`")),
            "a pre-tool-call guard with a typo is not named, so the session would run every tool call unguarded: {unloaded:#?}"
        );
        assert!(unloaded.iter().any(|fault| fault.starts_with("hook `eventless`")), "a hook whose position cannot be read is not named: {unloaded:#?}");
        assert!(!unloaded.iter().any(|fault| fault.contains("`logger`")), "a broken hook that guards nothing stops the session: {unloaded:#?}");
        assert!(!unloaded.iter().any(|fault| fault.contains("`scanner`")), "the control failed: {unloaded:#?}");
    }

    #[test]
    fn a_skill_or_agent_scoped_guard_in_the_custom_table_is_named_and_stops_sessions() {
        let toml = r#"
[hooks.custom]
scanner = { event = "pre_tool_call", command = "/bin/true" }
for_a_skill = { event = "pre_tool_call", command = "/bin/true", scope = "skill" }
for_an_agent = { event = "pre_tool_call", command = "/bin/true", scope = "agent" }
typo = { event = "pre_tool_call", cmd = "/bin/true" }
"#;
        let config = crate::config::from_str_for_test(toml);
        let unloaded = guards_that_did_not_load_in(&config, None);
        assert!(unloaded.iter().any(|fault| fault.starts_with("hook `typo`")), "the control failed: a broken guard for every session is not named: {unloaded:#?}");
        for name in ["for_a_skill", "for_an_agent"] {
            assert!(
                unloaded.iter().any(|fault| fault.starts_with(&format!("hook `{name}`"))),
                "hook `{name}` is a guard the operator wrote that will not run, and sessions start without it: {unloaded:#?}"
            );
            assert!(
                hook_faults(&config).iter().any(|fault| fault.starts_with(&format!("hook `{name}`")) && fault.contains("not loaded")),
                "hook `{name}` was not loaded and nothing says so"
            );
        }
        let loaded: Vec<String> = configured(&config).into_iter().map(|hook| hook.name).collect();
        assert_eq!(loaded, vec!["scanner"], "a scoped hook with nothing to own it was loaded: {loaded:?}");
    }

    #[test]
    fn a_hook_that_is_not_loaded_is_named_and_not_left_out_in_silence() {
        let toml = r#"
[hooks.custom]
scanner = { event = "pre_tool_call", command = "/bin/true" }
typo = { event = "pre_tool_call", cmd = "/bin/true" }
eventless = { command = "/bin/true" }
blank = { event = "pre_tool_call", command = "  " }
listed = { event = "pre_tool_call", command = ["/bin/true"] }
bare = "/bin/true"
watcher = { event = "on_usage_milestone", command = "/bin/true", milestones = [50, 150, "80"] }
"#;
        let config = crate::config::from_str_for_test(toml);
        let loaded: Vec<String> = configured(&config).into_iter().map(|hook| hook.name).collect();
        assert_eq!(loaded, vec!["scanner", "watcher"], "{loaded:?}");
        let faults = hook_faults(&config);
        for name in ["typo", "eventless", "blank", "listed", "bare"] {
            assert!(
                faults.iter().any(|fault| fault.starts_with(&format!("hook `{name}`")) && fault.contains("not loaded")),
                "hook `{name}` is configured, was not loaded, and nothing says so: {faults:#?}"
            );
        }
        assert!(faults.iter().any(|fault| fault.contains("`typo` has no `command`")), "{faults:#?}");
        assert!(
            faults.iter().any(|fault| fault.starts_with("hook `watcher` was loaded without milestones 150, \"80\"")),
            "milestones were dropped from a loaded hook with no word: {faults:#?}"
        );
        assert!(!faults.iter().any(|fault| fault.contains("`scanner`")), "the control failed: {faults:#?}");
    }

    #[test]
    fn a_manifest_that_disables_a_builtin_by_its_key_is_told_what_that_key_is() {
        let config = crate::config::from_str_for_test("");
        let mut runner = Runner::from_config(&config);
        let overrides = crate::agents::identity::HookOverrides {
            enabled: Vec::new(),
            disabled: ["secret_redactor", "staleness_guard", "skill_loaded", "Staleness Guard", "ghost"]
                .iter()
                .map(|name| name.to_string())
                .collect(),
        };
        let notices = runner.apply_agent_overrides(&overrides, Some(&config));
        let about = |name: &str| {
            notices
                .iter()
                .find(|notice| notice.contains(&format!("`{name}`")))
                .cloned()
                .unwrap_or_default()
        };
        assert!(about("secret_redactor").contains("built-in Secret Redactor, a daemon safety hook") && about("secret_redactor").contains("Left on"), "{notices:#?}");
        assert!(about("staleness_guard").contains("built-in Staleness Guard, and this build has no switch for it"), "{notices:#?}");
        assert!(about("Staleness Guard").contains("display name of the built-in `staleness_guard`"), "{notices:#?}");
        assert!(about("ghost").contains("no built-in has that key"), "{notices:#?}");
        assert!(!notices.iter().any(|notice| notice.contains("no hook by that name is configured.")), "a built-in named by its key was answered as nothing configured: {notices:#?}");
        assert!(!runner.builtin_on("skill_loaded"), "the one built-in whose switch is read was not switched off");
        assert!(about("skill_loaded").is_empty(), "the control failed: a disable that took effect was reported: {notices:#?}");
    }

    #[test]
    fn every_response_type_round_trips_from_hook_output() {
        assert_eq!(read_response(r#"{"response":"allow"}"#).unwrap(), Response::Allow);
        assert_eq!(
            read_response(r#"{"response":"modify"}"#).unwrap(),
            Response::Modify { args: None, message: None }
        );
        let Response::Modify { args: Some(args), .. } =
            read_response(r#"{"response":"modify","args":{"path":"safe.txt"}}"#).unwrap()
        else {
            panic!("a modify answer lost the arguments it carried");
        };
        assert_eq!(args["path"], "safe.txt");
        assert!(matches!(
            read_response(r#"{"response":"inject","fragment":"m"}"#).unwrap(),
            Response::Inject { .. }
        ));
        assert!(matches!(
            read_response(r#"{"response":"ask","question":"q"}"#).unwrap(),
            Response::Ask { .. }
        ));
    }
}

#[cfg(test)]
mod milestone_tests {
    #[test]
    fn milestones_parse_out_of_an_inline_table() {
        let toml = "[hooks.custom]\nwatcher = { event = \"on_usage_milestone\", \
                    command = \"true\", scope = \"project\", milestones = [50, 80] }\n";
        let config = crate::config::from_str_for_test(toml);
        let hooks = super::configured(&config);
        assert_eq!(hooks.len(), 1, "the hook did not load at all");
        assert_eq!(hooks[0].milestones, vec![50, 80]);
    }
}
