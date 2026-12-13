use crate::storage::Layout;
use crate::storage::perms::Policy;

pub const NOTICES_FILE: &str = "operator-notices.jsonl";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub agent: String,
    pub text: String,
    pub raised: u64,
}

impl Notice {
    fn to_json(&self) -> String {
        serde_json::json!({
            "agent": self.agent,
            "text": self.text,
            "raised": self.raised,
        })
        .to_string()
    }

    fn from_json(line: &str) -> Option<Notice> {
        let value: serde_json::Value = serde_json::from_str(line).ok()?;
        Some(Notice {
            agent: value.get("agent")?.as_str()?.to_string(),
            text: value.get("text")?.as_str()?.to_string(),
            raised: value.get("raised").and_then(serde_json::Value::as_u64)?,
        })
    }

    pub fn message(&self) -> String {
        format!("Resolute: agent `{}` - {}", self.agent, self.text)
    }
}

fn path(layout: &Layout, agent: &str) -> Option<std::path::PathBuf> {
    Some(super::identity::install_dir(layout, agent)?.join(NOTICES_FILE))
}

pub fn raise_for_project(
    layout: &Layout,
    project: &std::path::Path,
    agent: &str,
    text: &str,
    policy: Policy,
) -> Result<(), String> {
    let config = crate::config::load_for_cwd(project).map_err(|err| format!("The governance notice was not stored because its project configuration did not load, so what to redact in it is not known: {err}. Run `resolute config check` in that project."))?;
    let redactor = crate::sandbox::redaction::from_config(Some(&config));
    let clean = redactor.redact(text).0;
    crate::daemon::log::note(layout, &redactor.redact(&format!("governance: `{agent}`: {clean}")).0);
    file_a_notice(layout, agent, &clean, policy)
}

pub fn raise(layout: &Layout, agent: &str, text: &str, policy: Policy) {
    let _ = file_a_notice(layout, agent, text, policy);
}

pub fn file_a_notice(layout: &Layout, agent: &str, text: &str, policy: Policy) -> Result<(), String> {
    file_notice(layout, agent, text, None, None, policy)
}

pub fn file_once_per_pause(layout: &Layout, agent: &str, conversation: &str, text: &str, policy: Policy) -> Result<(), String> {
    file_notice(layout, agent, text, Some(conversation), None, policy)
}

pub(crate) fn file_once_for_held_wake(layout: &Layout, agent: &str, key: &str, text: &str, policy: Policy) -> Result<(), String> {
    file_notice(layout, agent, text, None, Some(key), policy)
}

fn file_notice(layout: &Layout, agent: &str, text: &str, conversation: Option<&str>, waiting: Option<&str>, policy: Policy) -> Result<(), String> {
    let refused = |said: String| {
        crate::daemon::log::note(layout, &said);
        Err(said)
    };
    let Some(file) = path(layout, agent) else {
        return refused(format!(
            "a governance flag for `{agent}` could not be filed, because that name \
             stands for no agent directory. It will not reach the CLI or `agent status`. \
             The flag was: {text}"
        ));
    };
    let held = crate::storage::lock::exclusive(&file);
    if !held.was_taken() {
        return refused(format!(
            "operator notice: {} could not be locked, so the flag was not filed. The flag was: {text}",
            file.display()
        ));
    }
    let notice = Notice { agent: agent.to_string(), text: text.to_string(), raised: super::wake::epoch_now() };
    let mut body = match crate::storage::atomic::read_regular_text(&file) {
        Ok(body) => body,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => {
            return refused(format!(
                "a governance flag for `{agent}` could not be filed: the flags already filed in {} could not be read ({err}), and writing this one would replace them. It will not reach the CLI or `agent status`. The flag was: {text}",
                file.display()
            ));
        }
    };
    if let Some(key) = waiting {
        if body.lines().any(|line| serde_json::from_str::<serde_json::Value>(line).ok().is_some_and(|value| value.get("waiting_notice").and_then(serde_json::Value::as_str) == Some(key))) { return Ok(()); }
        body.push_str(&serde_json::json!({"waiting_notice":key}).to_string());
        body.push('\n');
    }
    if let Some(conversation) = conversation {
        let generation = super::index::row_of(layout, agent)?.pause_generation;
        body = body.lines().filter(|line| {
            match serde_json::from_str::<serde_json::Value>(line) {
                Ok(value) if value.get("pause_conversation").is_some() => value.get("pause_generation").and_then(serde_json::Value::as_u64).unwrap_or(0) == generation,
                _ => true,
            }
        }).map(|line| format!("{line}\n")).collect();
        if body.lines().any(|line| serde_json::from_str::<serde_json::Value>(line).ok().is_some_and(|value| value.get("pause_conversation").and_then(serde_json::Value::as_str) == Some(conversation))) { return Ok(()); }
        body.push_str(&serde_json::json!({"pause_conversation": conversation, "pause_generation": generation}).to_string());
        body.push('\n');
    }
    body.push_str(&notice.to_json());
    body.push('\n');
    match crate::storage::atomic::write_replace(
        &file,
        body.as_bytes(),
        policy,
        crate::storage::perms::Class::Data,
    ) {
        Ok(()) => Ok(()),
        Err(err) => refused(format!(
            "a governance flag for `{agent}` could not be filed: {err}. It will not reach the CLI or `agent status`. The flag was: {text}"
        )),
    }
}

pub fn take_for(layout: &Layout, agent: &str, policy: Policy) -> Result<Vec<Notice>, String> {
    let Some(file) = path(layout, agent) else {
        return Ok(Vec::new());
    };
    let lock = crate::storage::lock::lock_file_of(&file).expect("notice file has a name");
    let held = crate::storage::lock::exclusive(&file);
    if !held.was_taken() {
        let why = match held.refused_kind() {
            std::io::ErrorKind::TimedOut => format!(
                "notices for `{agent}` are busy now; try again. The lock file is {}. Notices remain queued for the next reader.",
                lock.display()
            ),
            kind => format!(
                "notices for `{agent}` cannot be read: the lock file {} cannot be opened ({kind}); repair it. Notices remain queued for the next reader.",
                lock.display()
            ),
        };
        crate::daemon::log::note(layout, &why);
        return Err(why);
    }

    let body = match crate::storage::atomic::read_regular_text(&file) {
        Ok(body) => body,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => {
            let why = format!(
                "notices for `{agent}` cannot be read: the flags waiting for `{agent}` in {} cannot be read ({err}); repair it. The lock file is {}. Notices remain queued for the next reader.",
                file.display(),
                lock.display()
            );
            crate::daemon::log::note(layout, &why);
            return Err(why);
        }
    };
    let mut mine = Vec::new();
    let mut kept = String::new();
    for line in body.lines() {
        match Notice::from_json(line) {
            Some(notice) if notice.agent == agent => mine.push(notice),
            _ => {
                kept.push_str(line);
                kept.push('\n');
            }
        }
    }
    if !mine.is_empty()
        && let Err(err) = crate::storage::atomic::write_replace(
            &file,
            kept.as_bytes(),
            policy,
            crate::storage::perms::Class::Data,
        )
    {
        crate::daemon::log::note(
            layout,
            &format!(
                "the flags for `{agent}` were delivered and the file holding them could \
                 not be rewritten: {err}. The same {} flag(s) are delivered again next \
                 time, because the lines are still there.",
                mine.len()
            ),
        );
    }
    Ok(mine)
}

#[cfg(test)]
mod claim_gate {
    #[test]
    fn a_notice_reader_without_its_lock_does_not_deliver_or_clear() {
        let root=crate::storage::scratch::root().join(format!("notice-lock-42-{}-{:?}",std::process::id(),std::thread::current().id()));
        let layout=crate::storage::Layout::at(&root);let policy=crate::storage::perms::Policy::default();
        super::file_a_notice(&layout,"scout","one notice",policy).unwrap();
        let file=super::path(&layout,"scout").unwrap();let lock=file.with_file_name(crate::storage::lock::lock_name_of(super::NOTICES_FILE));
        std::fs::remove_file(&lock).unwrap();std::fs::create_dir(&lock).unwrap();
        assert!(super::take_for(&layout,"scout",policy).is_err(), "unclaimed notice reader delivered and cleared another reader's work");
        assert!(std::fs::read_to_string(&file).unwrap().contains("one notice"));
        let said = std::fs::read_to_string(crate::daemon::log::file_this_process_writes(&layout)).unwrap();
        assert!(said.contains("cannot be opened") && said.contains("repair it"), "{said}");
        assert!(!said.contains("try again"), "{said}");
        assert!(said.contains(&lock.display().to_string()));
        assert!(!said.contains("Repair the agent directory permissions"));
        std::fs::remove_dir(&lock).unwrap();
        assert_eq!(super::take_for(&layout,"scout",policy).unwrap().len(),1);
        assert!(super::take_for(&layout,"scout",policy).unwrap().is_empty());
        std::fs::remove_dir_all(root).unwrap();
        eprintln!("notice lock refusal measured: durable work retained, repaired reader takes once");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pause_notice_is_once_per_conversation_even_after_it_is_read() {
        let layout = scratch("pause-once");
        let policy = Policy::default();
        super::super::index::install(&layout, "scout", policy).unwrap();
        super::super::index::activate(&layout, "scout", policy).unwrap();
        super::super::index::apply(&layout, "scout", super::super::lifecycle::Trigger::Pause, policy).unwrap();
        file_once_per_pause(&layout, "scout", "discord:dm", "paused", policy).unwrap();
        assert_eq!(take_for(&layout, "scout", policy).unwrap().len(), 1);
        file_once_per_pause(&layout, "scout", "discord:dm", "paused again", policy).unwrap();
        assert!(take_for(&layout, "scout", policy).unwrap().is_empty());
        file_once_per_pause(&layout, "scout", "slack:dm", "another conversation", policy).unwrap();
        assert_eq!(take_for(&layout, "scout", policy).unwrap().len(), 1);
        super::super::index::apply(&layout, "scout", super::super::lifecycle::Trigger::Resume, policy).unwrap();
        super::super::index::apply(&layout, "scout", super::super::lifecycle::Trigger::Pause, policy).unwrap();
        file_once_per_pause(&layout, "scout", "discord:dm", "new pause", policy).unwrap();
        assert_eq!(take_for(&layout, "scout", policy).unwrap().len(), 1);
        let remaining = std::fs::read_to_string(path(&layout, "scout").unwrap()).unwrap();
        assert_eq!(remaining.lines().count(), 1, "markers from old pauses accumulated: {remaining}");
        std::fs::remove_dir_all(layout.root()).unwrap();
        eprintln!("pause notices measured through durable read, duplicate, other conversation and next pause");
    }

    #[test]
    fn flags_that_cannot_be_read_when_taken_are_said_in_the_daemon_log() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-notices-untaken-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let layout = Layout::at(&dir);
        let policy = Policy::default();
        file_a_notice(&layout, "scout", "a waiting flag", policy).unwrap();
        let flags = path(&layout, "scout").expect("an agent directory");
        std::fs::set_permissions(&flags, std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable_anyway = std::fs::read(&flags).is_ok();
        let taken = take_for(&layout, "scout", policy);
        std::fs::set_permissions(&flags, std::fs::Permissions::from_mode(0o600)).unwrap();
        let said = std::fs::read_to_string(crate::daemon::log::file_this_process_writes(&layout)).unwrap_or_default();
        let control = take_for(&layout, "scout", policy).unwrap().len();
        let _ = std::fs::remove_dir_all(&dir);
        if readable_anyway {
            crate::enforcement::stood_down(
                "a flag file this account may not read",
                Some("this account read a mode-000 file, so it bypasses file permissions"),
                "a run as an ordinary account",
            );
            return;
        }
        assert_eq!(control, 1, "the control failed: the flag was not there to take");
        let why = taken.expect_err("an unreadable notice must be distinguishable from no notices");
        assert!(why.contains("cannot be read (") && why.contains("repair it"), "{why}");
        assert!(!why.contains("try again"), "{why}");
        assert!(why.contains(&crate::storage::lock::lock_file_of(&flags).unwrap().display().to_string()));
        assert!(
            said.contains("the flags waiting for `scout`") && said.contains(&flags.display().to_string()),
            "flags that could not be read were taken as none and nothing was said: {said:?}"
        );
    }

    #[test]
    fn flags_that_cannot_be_read_are_not_replaced_by_the_next_one() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-notices-unread-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let layout = Layout::at(&dir);
        let policy = Policy::default();
        file_a_notice(&layout, "scout", "the first flag", policy).unwrap();
        let flags = path(&layout, "scout").expect("an agent directory");
        let before = std::fs::read(&flags).expect("the first flag was filed");

        std::fs::set_permissions(&flags, std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable = std::fs::read(&flags).is_ok();
        let refused = file_a_notice(&layout, "scout", "the second flag", policy).unwrap_err();
        std::fs::set_permissions(&flags, std::fs::Permissions::from_mode(0o600)).unwrap();
        let after = std::fs::read(&flags).unwrap();
        let said = std::fs::read_to_string(layout.root().join("daemon.log")).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);

        assert!(!readable, "the control failed: the flags file could still be read");
        assert_eq!(after, before, "the flag already filed was replaced by the next one");
        assert!(refused.contains("could not be read") && said.contains("could not be read"), "{said}");
    }

    #[test]
    fn a_notice_without_its_lock_reports_failure_and_keeps_existing_flags() {
        let started = std::time::Instant::now();
        let dir = crate::storage::scratch::root().join(format!("resolute-notice-lock-{}-{:?}", std::process::id(), std::thread::current().id()));
        let layout = Layout::at(&dir);
        let policy = Policy::default();
        file_a_notice(&layout, "scout", "first flag", policy).unwrap();
        let flags = path(&layout, "scout").unwrap();
        let before = std::fs::read(&flags).unwrap();
        let blocked = flags.with_file_name(crate::storage::lock::lock_name_of(&flags.file_name().unwrap().to_string_lossy()));
        std::fs::remove_file(&blocked).unwrap();
        std::fs::create_dir(&blocked).unwrap();
        assert!(!crate::storage::lock::exclusive(&flags).was_taken());
        let failed = file_a_notice(&layout, "scout", "second flag", policy).unwrap_err();
        assert!(failed.contains("locked"), "{failed}");
        assert_eq!(std::fs::read(&flags).unwrap(), before);
        let logged = std::fs::read_to_string(layout.daemon_log()).unwrap();
        assert!(logged.contains("could not be locked") && logged.contains("second flag"), "the flag lost to the lock is not named: {logged}");
        std::fs::remove_dir_all(dir).unwrap();
        eprintln!("Notice lock failure measured in {:?}", started.elapsed());
    }

    fn scratch(tag: &str) -> Layout {
        let at = crate::storage::scratch::root().join(format!(
            "resolute-notices-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&at);
        std::fs::create_dir_all(&at).unwrap();
        Layout::at(at)
    }

    #[test]
    fn a_notice_is_delivered_once_and_the_others_are_left_alone() {
        let layout = scratch("once");
        file_a_notice(&layout, "scout", "at the wake threshold", Policy::default()).unwrap();
        file_a_notice(
            &layout,
            "writer",
            "at the wake threshold",
            Policy::default(),
        ).unwrap();

        let mine = take_for(&layout, "scout", Policy::default()).unwrap();
        assert_eq!(mine.len(), 1);
        assert!(mine[0].message().contains("scout"), "{:?}", mine[0]);
        assert!(mine[0].message().contains("threshold"), "{:?}", mine[0]);

        assert!(take_for(&layout, "scout", Policy::default()).unwrap().is_empty());
        assert_eq!(take_for(&layout, "writer", Policy::default()).unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn an_unreadable_line_is_kept_rather_than_dropped() {
        let layout = scratch("damaged");
        file_a_notice(&layout, "scout", "at the wake threshold", Policy::default()).unwrap();
        let file = path(&layout, "scout").expect("an agent directory");
        let mut body = std::fs::read_to_string(&file).unwrap();
        body.push_str("{not json\n");
        std::fs::write(&file, body).unwrap();

        assert_eq!(take_for(&layout, "scout", Policy::default()).unwrap().len(), 1);
        let left = std::fs::read_to_string(&file).unwrap();
        assert!(
            left.contains("{not json"),
            "a line this build could not read was thrown away: {left:?}"
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn taking_for_an_agent_with_nothing_waiting_touches_nothing() {
        let layout = scratch("empty");
        file_a_notice(&layout, "scout", "at the wake threshold", Policy::default()).unwrap();
        let before = std::fs::read_to_string(path(&layout, "scout").expect("an agent directory")).unwrap();
        assert!(take_for(&layout, "writer", Policy::default()).unwrap().is_empty());
        assert_eq!(
            std::fs::read_to_string(path(&layout, "scout").expect("an agent directory")).unwrap(),
            before
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }
}

#[cfg(test)]
mod regular_file_gate {
    use super::*;
    use crate::storage::atomic::regular_file_tests::{check, relocated};

    fn notice_path(path: &std::path::Path, read: impl FnOnce(&Layout) -> Result<(), String>) -> Result<(), String> {
        let layout = Layout::at(path.parent().unwrap());
        let target = super::path(&layout, "example").unwrap();
        relocated(path, &target, || read(&layout))
    }

    #[test]
    fn queued_notice_reads_refuse_a_fifo() {
        check(b"{\"agent\":\"example\",\"text\":\"queued\",\"raised\":1}\n", |path| notice_path(path, |layout| {
            take_for(layout, "example", Policy::default()).map(|notices| {
                assert_eq!(notices.len(), 1);
                assert_eq!(notices[0].text, "queued");
            })
        }));
    }

    #[test]
    fn filing_notices_refuses_a_fifo() {
        check(b"", |path| notice_path(path, |layout| file_a_notice(layout, "example", "new notice", Policy::default())));
    }

}
