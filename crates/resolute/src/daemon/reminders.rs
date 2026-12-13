use std::sync::Arc;

use crate::storage::perms::Policy;
use crate::storage::schedule::{MAX_REMINDER_LEAD, NoticeState, Reminder, Schedule, shorter_lead};
use crate::storage::stores::{Roots, Store};

use super::browser::Access;
use super::log::DaemonLog;
use super::protocol::ServerMessage;

pub const CATCH_UP: i64 = MAX_REMINDER_LEAD;

pub const A_SEND_HOLDS_THE_SWEEP_FOR: std::time::Duration = std::time::Duration::from_secs(5);

pub const SENDS_UNDER_WAY_AT_MOST: usize = 4;

static SENDS_UNDER_WAY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub fn sends_under_way() -> usize {
    SENDS_UNDER_WAY.load(std::sync::atomic::Ordering::SeqCst)
}

struct LateSend {
    schedule: std::path::PathBuf,
    event_id: i64,
    starts_at: i64,
    title: String,
    platform: &'static str,
    shown_elsewhere: bool,
    claimed: bool,
    outcome: Result<(), (bool, String)>,
}

fn sends_finished_late() -> &'static std::sync::Mutex<Vec<LateSend>> {
    static LATE: std::sync::OnceLock<std::sync::Mutex<Vec<LateSend>>> = std::sync::OnceLock::new();
    LATE.get_or_init(Default::default)
}

enum Phase {
    Waiting,
    Done(Result<(), (bool, String)>),
    Abandoned,
}

enum Sending {
    Arrived,
    NotSent,
    Refused { nothing_arrived: bool },
    StillUnderWay,
}

pub const A_REFUSED_REMINDER_IS_TRIED: u32 = 3;

type RefusalCounts = std::sync::Mutex<std::collections::HashMap<(std::path::PathBuf, i64, i64), u32>>;

fn refusals() -> &'static RefusalCounts {
    static HELD: std::sync::OnceLock<RefusalCounts> = std::sync::OnceLock::new();
    HELD.get_or_init(Default::default)
}

#[allow(clippy::too_many_arguments)]
fn after_a_refusal(
    store: &Schedule,
    roots: &Roots,
    event_id: i64,
    starts_at: i64,
    title: &str,
    platform: &str,
    pages: Option<&Arc<Access>>,
    log: Option<&DaemonLog>,
) {
    let key = (roots.get(Store::Schedule).to_path_buf(), event_id, starts_at);
    let tries = {
        let mut held = refusals().lock().unwrap_or_else(|held| held.into_inner());
        let tries = held.entry(key).or_insert(0);
        *tries += 1;
        *tries
    };
    if tries >= A_REFUSED_REMINDER_IS_TRIED {
        if let Some(log) = log {
            log.write(&format!(
                "reminders: {platform} refused `{title}` {tries} times, so it is not sent there again; the page still shows it"
            ));
        }
        return;
    }
    match store.release_sent(event_id, starts_at) {
        Ok(()) => {
            if let Some(log) = log {
                log.write(&format!(
                    "reminders: {platform} refused `{title}`, so nothing arrived there; it is sent again on the next sweep, try {} of {A_REFUSED_REMINDER_IS_TRIED}",
                    tries + 1
                ));
            }
            if tries == 1 && let Some(pages) = pages {
                pages.tell_every_page(&ServerMessage::Notice {
                    message: format!("The reminder `{title}` was refused by {platform} and is tried again. The daemon log says why."),
                });
            }
        }
        Err(why) => {
            if let Some(log) = log {
                log.error(&format!(
                    "reminders: {platform} refused `{title}`, and its sent record could not be released for another try, so it is not sent there again: {why}"
                ));
            }
        }
    }
}

pub const FOR_THE_AGENT: &str = "reminders-for-the-agent.jsonl";

pub const A_REMINDER_IS_DUE: &str = "A reminder you set for yourself is due, and what it is for comes with this message. Act on it now: \
     do what you set it for, or say why you cannot.";

fn the_agents_queue(layout: &crate::storage::Layout, session: &str) -> std::path::PathBuf {
    layout.session(session).join(FOR_THE_AGENT)
}

pub fn waits_for_the_agent(layout: &crate::storage::Layout, session: &str) -> bool {
    std::fs::metadata(the_agents_queue(layout, session)).is_ok_and(|held| held.len() > 0)
}

pub fn drain_for_the_agent(layout: &crate::storage::Layout, session: &str, policy: Policy) -> Vec<serde_json::Value> {
    let path = the_agents_queue(layout, session);
    let held = crate::storage::lock::exclusive(&path);
    if !held.was_taken() {
        return Vec::new();
    }
    let text = match crate::storage::atomic::read_regular_text(&path) {
        Ok(text) if !text.trim().is_empty() => text,
        _ => return Vec::new(),
    };
    if let Err(why) = crate::storage::atomic::write_replace(&path, b"", policy, crate::storage::perms::Class::Data) {
        crate::daemon::log::fault(layout, &format!("reminders: what is due for session {session} could not be taken from its queue, so it is not told now: {why}"));
        return Vec::new();
    }
    text.lines().filter_map(|line| serde_json::from_str(line).ok()).collect()
}

fn take_back(layout: &crate::storage::Layout, session: &str, line: &str, policy: Policy) {
    let queue = the_agents_queue(layout, session);
    let held = crate::storage::lock::exclusive(&queue);
    if !held.was_taken() {
        return;
    }
    let Ok(text) = crate::storage::atomic::read_regular_text(&queue) else {
        return;
    };
    let mut kept: Vec<&str> = text.lines().collect();
    if let Some(at) = kept.iter().rposition(|held| *held == line) {
        kept.remove(at);
    }
    let rest = kept.iter().map(|held| format!("{held}\n")).collect::<String>();
    let _ = crate::storage::atomic::write_replace(&queue, rest.as_bytes(), policy, crate::storage::perms::Class::Data);
}

pub fn wake_the_agents(layout: &crate::storage::Layout, roots: &Roots, policy: Policy, now: i64, log: Option<&DaemonLog>) -> usize {
    let wake = |session: &str| {
        super::registry::Registry::in_this_process(layout.root())
            .map(|registry| registry.hear_a_canary(session, A_REMINDER_IS_DUE))
            .is_some_and(|heard| matches!(heard, super::registry::CanaryHeard::Woken | super::registry::CanaryHeard::Resumed | super::registry::CanaryHeard::Running))
    };
    wake_the_agents_by(layout, roots, policy, now, log, &wake)
}

fn wake_the_agents_by(layout: &crate::storage::Layout, roots: &Roots, policy: Policy, now: i64, log: Option<&DaemonLog>, wake: &dyn Fn(&str) -> bool) -> usize {
    let Ok(store) = Schedule::at(roots.get(Store::Schedule), policy) else {
        return 0;
    };
    let Ok(due) = store.reminders_due(now, now - CATCH_UP) else {
        return 0;
    };
    let mut told = 0;
    for reminder in due {
        if reminder.starts_at <= now {
            continue;
        }
        let Ok(Some(session)) = store.reminded_session(reminder.event_id) else {
            continue;
        };
        if store.notice_for(reminder.event_id, reminder.starts_at).ok().flatten().is_some_and(|notice| notice.sent_at.is_some()) {
            continue;
        }
        if crate::session::Meta::read(layout, &session).is_none_or(|meta| meta.state.is_terminal()) {
            continue;
        }
        if store.raise_notice(reminder.event_id, reminder.starts_at, reminder.fires_at).is_err() {
            continue;
        }
        let line = serde_json::json!({"event_id": reminder.event_id, "title": reminder.title, "starts_at": reminder.starts_at}).to_string();
        let queue = the_agents_queue(layout, &session);
        let held = crate::storage::lock::exclusive(&queue);
        let queued = match held.was_taken() {
            true => crate::storage::atomic::append_line(&queue, &line, policy),
            false => Err(std::io::Error::from(held.refused_kind())),
        };
        drop(held);
        if let Err(why) = queued {
            if let Some(log) = log {
                log.error(&format!("reminders: `{}` is session {session}'s own reminder and could not be put in its queue, so it goes to the operator: {why}", reminder.title));
            }
            continue;
        }
        if !wake(&session) {
            take_back(layout, &session, &line, policy);
            if let Some(log) = log {
                log.write(&format!("reminders: `{}` is session {session}'s own reminder and that session cannot be woken, so it goes to the operator", reminder.title));
            }
            continue;
        }
        if store.mark_sent(reminder.event_id, reminder.starts_at, now).is_err() {
            take_back(layout, &session, &line, policy);
            continue;
        }
        let _ = store.mark_delivered(reminder.event_id, reminder.starts_at, now);
        if let Some(log) = log {
            log.write(&format!("reminders: `{}` is the agent's own reminder, so session {session} was told and no page was", reminder.title));
        }
        told += 1;
    }
    told
}

pub fn sweep(
    roots: &Roots,
    policy: Policy,
    pages: Option<&Arc<Access>>,
    config: Option<&crate::config::Config>,
    now: i64,
    log: Option<&DaemonLog>,
) -> usize {
    let store = match Schedule::at(roots.get(Store::Schedule), policy) {
        Ok(store) => store,
        Err(why) => {
            if let Some(log) = log {
                log_once(roots, log, Some(unreadable_schedule(&why.to_string())));
            }
            tell_pages_once(roots, pages, Some(format!("The schedule cannot be read, so no reminder is shown until it can be: {why}")));
            return 0;
        }
    };
    let due = match store.reminders_due(now, now - CATCH_UP) {
        Ok(due) => {
            if let Some(log) = log {
                log_once(roots, log, None);
            }
            due
        }
        Err(why) => {
            if let Some(log) = log {
                log_once(roots, log, Some(format!("reminders: what is owed cannot be read: {why}")));
            }
            tell_pages_once(roots, pages, Some(format!("The schedule cannot be read for the reminders that are due, so none is shown until it can be: {why}")));
            return 0;
        }
    };

    let mut told = sweep_sends_finished_late(&store, roots, now, pages, log);
    let mut unraised = None;
    for reminder in due {
        let raising = format!("reminder raise {} {} {}", roots.get(Store::Schedule).display(), reminder.event_id, reminder.starts_at);
        if let Err(why) =
            store.raise_notice(reminder.event_id, reminder.starts_at, reminder.fires_at)
        {
            if let Some(log) = log {
                super::log::once_a_change().goes_wrong(log, &raising, format!(
                    "reminders: `{}` is due and cannot be recorded as raised, so it is \
                     not shown: {why}",
                    reminder.title
                ));
            }
            unraised.get_or_insert(format!(
                "The reminder for `{}` is due and the schedule cannot record it, so it is not shown: {why}",
                reminder.title
            ));
            continue;
        }
        if let Some(log) = log {
            super::log::once_a_change().comes_right(log, &raising, &format!("reminders: `{}` can be recorded as raised again.", reminder.title));
        }
        if reminder.starts_at <= now {
            let shown = store
                .notice_for(reminder.event_id, reminder.starts_at)
                .ok()
                .flatten()
                .and_then(|notice| notice.delivered_at)
                .is_some();
            close_unseen(&store, &reminder, now, log);
            if !shown {
                tell_it_was_missed(roots, &reminder, config, log);
            }
            continue;
        }
        let sent_record = format!("reminder sent record {} {} {}", roots.get(Store::Schedule).display(), reminder.event_id, reminder.starts_at);
        if !awaits_sending(&store, &reminder, log, &sent_record) {
            continue;
        }
        let crowded = format!("reminder sends {}", roots.get(Store::Schedule).display());
        if let Some((platform, _)) = carrier(config)
            && sends_under_way() >= SENDS_UNDER_WAY_AT_MOST
        {
            if let Some(log) = log {
                super::log::once_a_change().goes_wrong(log, &crowded, format!(
                    "reminders: {SENDS_UNDER_WAY_AT_MOST} reminders are still being sent over {} \
                     and it has not answered, so `{}` waits for one of them to finish; it is \
                     not lost, and it is sent once one does",
                    platform.as_str(),
                    reminder.title
                ));
            }
            continue;
        }
        if let Some(log) = log {
            super::log::once_a_change().comes_right(log, &crowded, "reminders: the platform answers again, so waiting reminders are sent again.");
        }
        let sending = format!("reminder send {} {} {}", roots.get(Store::Schedule).display(), reminder.event_id, reminder.starts_at);
        if let Err(why) = store.mark_sent(reminder.event_id, reminder.starts_at, now) {
            if let Some(log) = log {
                super::log::once_a_change().goes_wrong(log, &sending, format!(
                    "reminders: `{}` cannot be recorded as sent, so it is not sent this \
                     time; it is sent once the record can be written, and never more than \
                     once: {why}",
                    reminder.title
                ));
            }
            continue;
        }
        if let Some(log) = log {
            super::log::once_a_change().comes_right(log, &sending, &format!("reminders: `{}` can be recorded as sent again.", reminder.title));
        }
        let reached = match pages {
            Some(pages) => pages.tell_every_page(&message(&store, &reminder)),
            None => 0,
        };
        let sent_off = match send_off_the_machine(roots, &store, &reminder, config, now, log, reached > 0) {
            Sending::Arrived => true,
            Sending::NotSent | Sending::Refused { nothing_arrived: false } => false,
            Sending::Refused { nothing_arrived: true } => {
                let platform = carrier(config).map(|(platform, _)| platform.as_str()).unwrap_or("the platform");
                after_a_refusal(&store, roots, reminder.event_id, reminder.starts_at, &reminder.title, platform, pages, log);
                false
            }
            Sending::StillUnderWay if reached == 0 => continue,
            Sending::StillUnderWay => false,
        };
        if reached == 0 && !sent_off {
            if let Some(log) = log {
                log.write(&format!(
                    "reminders: `{}` is due and no page is open to show it, so it \
                     stands until one is or its event begins",
                    reminder.title
                ));
            }
            continue;
        }
        let shown_record = format!("reminder shown record {} {} {}", roots.get(Store::Schedule).display(), reminder.event_id, reminder.starts_at);
        match (store.mark_delivered(reminder.event_id, reminder.starts_at, now), log) {
            (Err(why), Some(log)) => super::log::once_a_change().goes_wrong(log, &shown_record, format!(
                "reminders: `{}` was shown and cannot be recorded as shown, so if it goes \
                 unanswered it is also reported as missed: {why}",
                reminder.title
            )),
            (Ok(_), Some(log)) => super::log::once_a_change().comes_right(log, &shown_record, &format!("reminders: `{}` can be recorded as shown again.", reminder.title)),
            _ => {}
        }
        told += 1;
    }
    tell_pages_once(roots, pages, unraised);
    told
}

pub(crate) fn schedule_about(roots: &Roots) -> String {
    format!("schedule {}", roots.get(Store::Schedule).display())
}

pub(crate) fn unreadable_schedule(why: &str) -> String {
    format!("reminders: the schedule cannot be read, so nothing is reminded about: {why}")
}

fn log_once(roots: &Roots, log: &DaemonLog, fault: Option<String>) {
    let about = schedule_about(roots);
    match fault {
        Some(fault) => super::log::once_a_change().goes_wrong(log, &about, fault),
        None => super::log::once_a_change().comes_right(log, &about, "reminders: the schedule reads again, so reminders are sent again."),
    }
}

fn tell_pages_once(roots: &Roots, pages: Option<&Arc<Access>>, fault: Option<String>) {
    static TOLD: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, String>>> =
        std::sync::OnceLock::new();
    let mut told = TOLD.get_or_init(Default::default).lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let key = roots.get(Store::Schedule).to_path_buf();
    let said = match fault {
        Some(fault) if told.get(&key) == Some(&fault) => return,
        Some(fault) => {
            told.insert(key, fault.clone());
            fault
        }
        None if told.remove(&key).is_some() => {
            "The schedule reads again, so reminders are shown again.".to_string()
        }
        None => return,
    };
    if let Some(pages) = pages {
        pages.tell_every_page(&ServerMessage::Notice { message: said });
    }
}

pub(crate) fn tell_the_reminder_channel_once(home: &std::path::Path, said: Vec<&str>, log: Arc<DaemonLog>) {
    if said.is_empty() {
        return;
    }
    let config = crate::config::load_for_the_daemon(home).ok();
    let Some((platform, destination)) = carrier(config.as_ref()) else {
        return;
    };
    let body = format!("Resolute: {}", said.join(" "));
    let spawned = std::thread::Builder::new().name("held-out-notice".to_string()).spawn(move || {
        match super::platforms::deliver_to(platform, config.as_ref(), &destination, &body) {
            Ok(_) => log.write(&format!("reminders: told {} that the daemon holds a store out", platform.as_str())),
            Err(why) => log.error(&format!("reminders: {} could not be told that the daemon holds a store out: {why}", platform.as_str())),
        }
    });
    if let Err(why) = spawned {
        crate::daemon::log::fault(&crate::storage::Layout::at(home), &format!("reminders: no thread could tell the reminder channel that a store is held out: {why}"));
    }
}

fn carrier(config: Option<&crate::config::Config>) -> Option<(crate::agents::connector::Platform, String)> {
    let named = config
        .and_then(|held| held.get(crate::config::validate::REMINDER_DELIVERY))
        .and_then(|entry| entry.node.as_str())
        .unwrap_or_default()
        .trim()
        .to_string();
    let platform = crate::agents::connector::Platform::parse(&named)?;
    let destination = config
        .and_then(|held| held.get(crate::config::validate::REMINDER_DESTINATION))
        .and_then(|entry| entry.node.as_str())
        .unwrap_or_default()
        .trim()
        .to_string();
    Some((platform, destination))
}

fn sweep_sends_finished_late(store: &Schedule, roots: &Roots, now: i64, pages: Option<&Arc<Access>>, log: Option<&DaemonLog>) -> usize {
    let here = roots.get(Store::Schedule).to_path_buf();
    let finished: Vec<LateSend> = {
        let mut late = sends_finished_late().lock().unwrap_or_else(|held| held.into_inner());
        let (ours, others) = late.drain(..).partition(|send| send.schedule == here);
        *late = others;
        ours
    };
    let mut told = 0;
    for send in finished {
        match send.outcome {
            Err((nothing_arrived, why)) => {
                if let Some(log) = log {
                    log.error(&format!("reminders: `{}` cannot be sent over {}: {why}", send.title, send.platform));
                }
                if send.claimed && nothing_arrived {
                    after_a_refusal(store, roots, send.event_id, send.starts_at, &send.title, send.platform, pages, log);
                }
                if let Some(log) = log
                    && !send.shown_elsewhere
                {
                    log.write(&format!(
                        "reminders: `{}` is due and no page is open to show it, so it \
                         stands until one is or its event begins",
                        send.title
                    ));
                }
            }
            Ok(()) if send.shown_elsewhere => {}
            Ok(()) => match store.mark_delivered(send.event_id, send.starts_at, now) {
                Ok(_) => told += 1,
                Err(why) => {
                    if let Some(log) = log {
                        log.error(&format!(
                            "reminders: `{}` was sent over {} and cannot be recorded as shown, so if it goes \
                             unanswered it is also reported as missed: {why}",
                            send.title, send.platform
                        ));
                    }
                }
            },
        }
    }
    told
}

fn send_off_the_machine(
    roots: &Roots,
    store: &Schedule,
    reminder: &Reminder,
    config: Option<&crate::config::Config>,
    now: i64,
    log: Option<&DaemonLog>,
    shown_elsewhere: bool,
) -> Sending {
    let Some((platform, destination)) = carrier(config) else {
        return Sending::NotSent;
    };
    if destination.is_empty() {
        if let Some(log) = log {
            log.error(&format!(
                "reminders: `{}` goes to {} and `{}` names nowhere for it to arrive, \
                 so it is shown on the dashboard alone. Set the channel or chat it \
                 goes to.",
                reminder.title,
                platform.as_str(),
                crate::config::validate::REMINDER_DESTINATION
            ));
        }
        return Sending::NotSent;
    }
    let body = carried(store, reminder, now);
    carry(roots, reminder, platform, config, destination, body, shown_elsewhere, true, log)
}

#[allow(clippy::too_many_arguments)]
fn carry(
    roots: &Roots,
    reminder: &Reminder,
    platform: crate::agents::connector::Platform,
    config: Option<&crate::config::Config>,
    destination: String,
    body: String,
    shown_elsewhere: bool,
    claimed: bool,
    log: Option<&DaemonLog>,
) -> Sending {
    let phase = Arc::new((std::sync::Mutex::new(Phase::Waiting), std::sync::Condvar::new()));
    let sender = phase.clone();
    let carried_config = config.cloned();
    let late = LateSend {
        schedule: roots.get(Store::Schedule).to_path_buf(),
        event_id: reminder.event_id,
        starts_at: reminder.starts_at,
        title: reminder.title.clone(),
        platform: platform.as_str(),
        shown_elsewhere,
        claimed,
        outcome: Ok(()),
    };
    SENDS_UNDER_WAY.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let started = std::thread::Builder::new().name("reminder-send".into()).spawn(move || {
        let outcome = super::platforms::deliver_to(platform, carried_config.as_ref(), &destination, &body)
            .map(drop)
            .map_err(|why| (super::platforms::nothing_arrived(platform, &why), why.to_string()));
        let (held, finished) = &*sender;
        let mut phase = held.lock().unwrap_or_else(|held| held.into_inner());
        match *phase {
            Phase::Abandoned => sends_finished_late().lock().unwrap_or_else(|held| held.into_inner()).push(LateSend { outcome, ..late }),
            _ => *phase = Phase::Done(outcome),
        }
        finished.notify_all();
        SENDS_UNDER_WAY.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    });
    if let Err(why) = started {
        SENDS_UNDER_WAY.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        if let Some(log) = log {
            log.error(&format!("reminders: `{}` cannot be sent over {}: no thread could carry it: {why}", reminder.title, platform.as_str()));
        }
        return Sending::NotSent;
    }
    let (held, finished) = &*phase;
    let waited = finished
        .wait_timeout_while(held.lock().unwrap_or_else(|held| held.into_inner()), A_SEND_HOLDS_THE_SWEEP_FOR, |phase| matches!(phase, Phase::Waiting))
        .map(|(phase, _)| phase)
        .unwrap_or_else(|held| held.into_inner().0);
    let mut phase = waited;
    match std::mem::replace(&mut *phase, Phase::Abandoned) {
        Phase::Done(Ok(())) => Sending::Arrived,
        Phase::Done(Err((nothing_arrived, why))) => {
            if let Some(log) = log {
                log.error(&format!(
                    "reminders: `{}` cannot be sent over {}: {why}",
                    reminder.title,
                    platform.as_str()
                ));
            }
            Sending::Refused { nothing_arrived }
        }
        _ => {
            if let Some(log) = log {
                log.write(&format!(
                    "reminders: `{}` is still being sent over {}, which has not answered within {}s; \
                     the next reminders go on without it, and what becomes of it is said when it finishes",
                    reminder.title,
                    platform.as_str(),
                    A_SEND_HOLDS_THE_SWEEP_FOR.as_secs()
                ));
            }
            Sending::StillUnderWay
        }
    }
}

fn carried(store: &Schedule, reminder: &Reminder, now: i64) -> String {
    let event = store.get(reminder.event_id).ok();
    let where_it_is = event
        .map(|held| held.location)
        .filter(|held| !held.trim().is_empty())
        .map(|held| format!(", {held}"))
        .unwrap_or_default();
    let away = (reminder.starts_at - now).max(0) / 60;
    format!("{} starts in {away} minutes{where_it_is}.", reminder.title)
}

fn awaits_sending(store: &Schedule, reminder: &Reminder, log: Option<&DaemonLog>, about: &str) -> bool {
    let read = store.notice_for(reminder.event_id, reminder.starts_at);
    if read.is_ok() && let Some(log) = log {
        super::log::once_a_change().comes_right(log, about, &format!("reminders: whether `{}` was already sent can be read again.", reminder.title));
    }
    match read {
        Ok(Some(notice)) => notice.sent_at.is_none_or(|sent| sent < notice.fires_at),
        Ok(None) => true,
        Err(why) => {
            if let Some(log) = log {
                super::log::once_a_change().goes_wrong(log, about, format!(
                    "reminders: whether `{}` was already sent cannot be read, so it is not sent: {why}",
                    reminder.title
                ));
            }
            false
        }
    }
}

fn tell_it_was_missed(roots: &Roots, reminder: &Reminder, config: Option<&crate::config::Config>, log: Option<&DaemonLog>) {
    let said = format!(
        "{} began at {}, and its reminder, due at {}, could not be raised before then, so \
         it was closed as missed.",
        reminder.title,
        crate::events::clock::iso8601(reminder.starts_at),
        crate::events::clock::iso8601(reminder.fires_at)
    );
    if let Some(log) = log {
        log.write(&format!("reminders: {said}"));
    }
    let named = config
        .and_then(|held| held.get(crate::config::validate::REMINDER_DELIVERY))
        .and_then(|entry| entry.node.as_str())
        .unwrap_or_default()
        .trim()
        .to_string();
    let destination = config
        .and_then(|held| held.get(crate::config::validate::REMINDER_DESTINATION))
        .and_then(|entry| entry.node.as_str())
        .unwrap_or_default()
        .trim()
        .to_string();
    if let Some(platform) = crate::agents::connector::Platform::parse(&named)
        && !destination.is_empty()
    {
        carry(roots, reminder, platform, config, destination, said, true, false, log);
    }
}

fn close_unseen(store: &Schedule, reminder: &Reminder, now: i64, log: Option<&DaemonLog>) {
    if let Err(why) = store.close_notice(
        reminder.event_id,
        reminder.starts_at,
        NoticeState::Missed,
        now,
    ) && let Some(log) = log
    {
        log.error(&format!(
            "reminders: `{}` began without being answered and cannot be recorded as \
             missed, so it is offered again: {why}",
            reminder.title
        ));
    }
}

pub fn message(store: &Schedule, reminder: &Reminder) -> ServerMessage {
    let location = store
        .get(reminder.event_id)
        .map(|event| event.location)
        .unwrap_or_default();
    ServerMessage::Reminder {
        event_id: reminder.event_id,
        title: reminder.title.clone(),
        location,
        fires_at: reminder.fires_at,
        starts_at: reminder.starts_at,
        snooze_lead: shorter_lead(reminder.starts_at - reminder.fires_at),
        made_by_session: store.made_by_session(reminder.event_id).ok().flatten(),
        written_by_session: store.written_by_session(reminder.event_id).ok().flatten(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::schedule::{DAY, Draft};

    fn rig(tag: &str) -> (std::path::PathBuf, Roots) {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-reminders-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("home")).unwrap();
        let layout = crate::storage::Layout::at(dir.join("home"));
        let roots = Roots::under_home(&layout);
        roots.ensure().unwrap();
        (dir, roots)
    }

    #[test]
    fn a_schedule_this_binary_cannot_read_is_said_once_across_sweeps_and_again_when_it_reads() {
        let (dir, roots) = rig("said-once");
        let file = roots.get(Store::Schedule).join(crate::storage::stores::SCHEDULE_FILE);
        let db = rusqlite::Connection::open(&file).unwrap();
        db.execute_batch("CREATE TABLE schema_version (version INTEGER NOT NULL); INSERT INTO schema_version (version) VALUES (99);").unwrap();
        drop(db);
        let log = DaemonLog::open(&dir.join("daemon.log"), false).unwrap();
        for _ in 0..3 {
            sweep(&roots, Policy::default(), None, None, 0, Some(&log));
        }
        std::fs::remove_file(&file).unwrap();
        sweep(&roots, Policy::default(), None, None, 0, Some(&log));
        let written = std::fs::read_to_string(dir.join("daemon.log")).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        let said = written.lines().filter(|line| line.contains("Schedule store schema v99")).count();
        assert_eq!(said, 1, "a schedule this binary cannot read was reported on every sweep:\n{written}");
        assert!(written.contains("the schedule reads again"), "a schedule that reads again was not said once more:\n{written}");
    }

    #[test]
    fn a_schedule_that_opens_but_cannot_say_what_is_owed_is_said_once_and_never_reads_again() {
        let (dir, roots) = rig("owed-unread");
        let event = store_at(&roots).create(&draft("Dentist", 600, 600)).unwrap();
        let file = roots.get(Store::Schedule).join(crate::storage::stores::SCHEDULE_FILE);
        let db = rusqlite::Connection::open(&file).unwrap();
        db.execute("INSERT INTO reminder_notices (event_id, occurrence, state, fires_at) VALUES (?1, 600, 'garbled', 0)", [event]).unwrap();
        drop(db);
        let opens = Schedule::at(roots.get(Store::Schedule), Policy::default()).is_ok();
        let log = DaemonLog::open(&dir.join("daemon.log"), false).unwrap();
        for _ in 0..3 {
            sweep(&roots, Policy::default(), None, None, 0, Some(&log));
        }
        let written = std::fs::read_to_string(dir.join("daemon.log")).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(opens, "the control failed: the schedule did not open, so nothing below is about what is owed");
        let owed = written.lines().filter(|line| line.contains("what is owed cannot be read")).count();
        assert_eq!(owed, 1, "a schedule that opens and cannot say what is owed was reported on every sweep:\n{written}");
        assert!(!written.contains("reads again"), "the schedule was said to read again while what is owed still cannot be read:\n{written}");
    }

    fn a_session_at(layout: &crate::storage::Layout, id: &str, state: crate::session::state::State) {
        std::fs::create_dir_all(layout.sessions().join(id)).unwrap();
        crate::session::Meta {
            session_id: id.to_string(),
            state,
            project_path: layout.root().display().to_string(),
            model_id: "test/model".to_string(),
            parent_session: None,
            last_seq: 0,
            log_version: crate::session::SESSION_LOG_VERSION,
            min_reader: crate::session::SESSION_LOG_VERSION,
        }
        .write(layout, Policy::default())
        .unwrap();
    }

    #[test]
    fn a_reminder_the_agent_set_for_itself_is_queued_for_its_session_once_and_one_for_the_operator_is_not() {
        let (dir, roots) = rig("for-the-agent");
        let layout = crate::storage::Layout::at(dir.join("home"));
        let session = "s_00000000000000000000000000000a01";
        a_session_at(&layout, session, crate::session::state::State::WaitingUserInput);
        let store = store_at(&roots);
        let mine = store.create(&draft("Check the build", 600, 600)).unwrap();
        store.remind_the_agent(mine, Some(session)).unwrap();
        let theirs = store.create(&draft("Dentist", 600, 600)).unwrap();
        assert_eq!(wake_the_agents_by(&layout, &roots, Policy::default(), 0, None, &|_| true), 1, "the agent's own reminder was not told to its session");
        assert!(waits_for_the_agent(&layout, session));
        let due = drain_for_the_agent(&layout, session, Policy::default());
        assert_eq!(due.iter().filter_map(|held| held["title"].as_str()).collect::<Vec<_>>(), vec!["Check the build"], "{due:?}");
        assert!(drain_for_the_agent(&layout, session, Policy::default()).is_empty(), "a reminder was told to the session twice");
        assert!(!waits_for_the_agent(&layout, session));
        assert_eq!(wake_the_agents_by(&layout, &roots, Policy::default(), 0, None, &|_| true), 0, "the same reminder was queued again on the next sweep");
        assert!(store.notice_for(mine, 600).unwrap().and_then(|notice| notice.delivered_at).is_some(), "the agent's reminder is not recorded as delivered, so the operator is told it was missed");
        assert!(store.notice_for(theirs, 600).unwrap().is_none(), "control: the operator's reminder was taken by the agent's path");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_agents_reminder_whose_session_cannot_be_woken_is_left_for_the_operator() {
        let (dir, roots) = rig("for-the-agent-unwoken");
        let layout = crate::storage::Layout::at(dir.join("home"));
        let session = "s_00000000000000000000000000000a03";
        a_session_at(&layout, session, crate::session::state::State::Detached);
        let store = store_at(&roots);
        let mine = store.create(&draft("Check the build", 600, 600)).unwrap();
        store.remind_the_agent(mine, Some(session)).unwrap();
        assert_eq!(wake_the_agents_by(&layout, &roots, Policy::default(), 0, None, &|_| false), 0);
        assert!(!waits_for_the_agent(&layout, session), "a reminder stayed queued for a session nothing woke");
        assert!(store.notice_for(mine, 600).unwrap().is_none_or(|notice| notice.sent_at.is_none() && notice.delivered_at.is_none()), "a reminder no session heard was marked sent, so the operator never sees it");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_agents_reminder_whose_session_has_ended_is_left_for_the_operator() {
        let (dir, roots) = rig("for-the-agent-ended");
        let layout = crate::storage::Layout::at(dir.join("home"));
        let session = "s_00000000000000000000000000000a02";
        a_session_at(&layout, session, crate::session::state::State::Completed);
        let store = store_at(&roots);
        let mine = store.create(&draft("Check the build", 600, 600)).unwrap();
        store.remind_the_agent(mine, Some(session)).unwrap();
        assert_eq!(wake_the_agents_by(&layout, &roots, Policy::default(), 0, None, &|_| true), 0);
        assert!(!waits_for_the_agent(&layout, session), "a reminder was queued for a session that has ended");
        assert!(store.notice_for(mine, 600).unwrap().is_none_or(|notice| notice.sent_at.is_none()), "the ended session's reminder was marked sent, so the operator never sees it");
        store.delete_event(mine).unwrap();
        assert_eq!(store.reminded_session(mine).unwrap(), None, "a deleted event kept its agent mark");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn a_due_reminder_whose_record_is_refused(tag: &str, refused: &str) -> (std::path::PathBuf, Roots) {
        let (dir, roots) = rig(tag);
        store_at(&roots).create(&draft("Dentist", 600, 600)).unwrap();
        let file = roots.get(Store::Schedule).join(crate::storage::stores::SCHEDULE_FILE);
        rusqlite::Connection::open(&file).unwrap().execute_batch(refused).unwrap();
        (dir, roots)
    }

    fn swept_three_times(dir: &std::path::Path, roots: &Roots, text: &str) -> (usize, String) {
        let log = DaemonLog::open(&dir.join("daemon.log"), false).unwrap();
        for _ in 0..3 {
            sweep(roots, Policy::default(), None, None, 0, Some(&log));
        }
        let written = std::fs::read_to_string(dir.join("daemon.log")).unwrap_or_default();
        (written.lines().filter(|line| line.contains(text)).count(), written)
    }

    #[test]
    fn a_due_reminder_that_cannot_be_recorded_as_raised_is_said_once() {
        let (dir, roots) = a_due_reminder_whose_record_is_refused(
            "raise-refused",
            "CREATE TRIGGER refused_raise BEFORE INSERT ON reminder_notices BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        );
        let (said, written) = swept_three_times(&dir, &roots, "cannot be recorded as raised");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(said, 1, "a due reminder that cannot be recorded as raised was said again on every sweep:\n{written}");
    }

    #[test]
    fn a_due_reminder_that_cannot_be_recorded_as_sent_is_said_once() {
        let (dir, roots) = a_due_reminder_whose_record_is_refused(
            "send-refused",
            "CREATE TRIGGER refused_send BEFORE UPDATE ON reminder_notices WHEN NEW.sent_at IS NOT NULL BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        );
        let (said, written) = swept_three_times(&dir, &roots, "cannot be recorded as sent");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(said, 1, "a due reminder that cannot be recorded as sent was said again on every sweep:\n{written}");
    }

    fn store_at(roots: &Roots) -> Schedule {
        Schedule::at(roots.get(Store::Schedule), Policy::default()).unwrap()
    }

    fn draft(title: &str, starts_at: i64, lead: i64) -> Draft {
        Draft {
            title: title.to_string(),
            location: "Room 2".to_string(),
            notes: String::new(),
            color: String::new(),
            starts_at,
            duration_secs: 1800,
            all_day: false,
            repeat: "never".to_string(),
            reminder_secs: Some(lead),
            zone: String::new(),
        }
    }

    fn one_page() -> (Arc<Access>, String) {
        let access = Arc::new(Access::new(
            "launch-token".to_string(),
            crate::daemon::browser::UNREACHED_GRACE,
        ));
        let token = access.exchange_launch_token("launch-token", String::new()).unwrap();
        (access, token)
    }

    fn line_for(access: &Arc<Access>, token: &str) -> Option<String> {
        access
            .find(token)?
            .outbox()
            .take_line(std::time::Duration::from_millis(50))
            .filter(|line| !line.trim().is_empty())
    }

    #[test]
    fn a_schedule_that_cannot_be_read_is_told_to_open_pages_once_and_again_when_it_reads() {
        let (dir, roots) = rig("unreadable-schedule");
        let file = roots.get(Store::Schedule).join(crate::storage::stores::SCHEDULE_FILE);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "this is not a schedule").unwrap();
        let (access, token) = one_page();
        sweep(&roots, Policy::default(), Some(&access), None, 1_800_000_000, None);
        let first = line_for(&access, &token);
        sweep(&roots, Policy::default(), Some(&access), None, 1_800_000_060, None);
        let second = line_for(&access, &token);
        std::fs::remove_file(&file).unwrap();
        sweep(&roots, Policy::default(), Some(&access), None, 1_800_000_120, None);
        let mended = line_for(&access, &token);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            first.as_deref().is_some_and(|line| line.contains("\"type\":\"notice\"") && line.contains("schedule cannot be read")),
            "an open page was not told the schedule cannot be read: {first:?}"
        );
        assert_eq!(second, None, "the same fault was told to the page again on the next sweep");
        assert!(
            mended.as_deref().is_some_and(|line| line.contains("\"type\":\"notice\"") && line.contains("reads again")),
            "the page was not told the schedule reads again: {mended:?}"
        );
    }

    #[test]
    fn a_reminder_that_comes_due_reaches_the_open_page_once() {
        let (dir, roots) = rig("page");
        let starts = 1_800_000_000;
        let id = store_at(&roots)
            .create(&draft("Standup", starts, 1800))
            .unwrap();
        let (access, token) = one_page();

        let told = sweep(
            &roots,
            Policy::default(),
            Some(&access),
            None,
            starts - 1800,
            None,
        );
        assert_eq!(told, 1, "the reminder reached no page");
        let line = line_for(&access, &token).expect("the page was told nothing");
        assert!(line.contains("\"type\":\"reminder\""), "{line}");
        assert!(line.contains("Standup"), "{line}");
        assert!(line.contains("Room 2"), "{line}");

        let again = sweep(
            &roots,
            Policy::default(),
            Some(&access),
            None,
            starts - 1790,
            None,
        );
        assert_eq!(
            again, 0,
            "the same reminder reached the page twice, so an unanswered one repeats \
             every time the daemon ticks"
        );
        assert!(
            line_for(&access, &token).is_none(),
            "a second copy of the reminder was queued for the page"
        );
        let held = store_at(&roots)
            .notice_for(id, starts)
            .unwrap()
            .expect("the notice");
        assert_eq!(held.state, crate::storage::schedule::NoticeState::Raised);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn snooze_at(roots: &Roots, id: i64, starts: i64, now: i64) -> Result<serde_json::Value, String> {
        let args: serde_json::Map<String, serde_json::Value> = [
            ("event_id".to_string(), serde_json::json!(id)),
            ("occurrence".to_string(), serde_json::json!(starts)),
            ("at".to_string(), serde_json::json!(now)),
        ]
        .into_iter()
        .collect();
        crate::daemon::stores::dispatch(
            roots,
            Policy::default(),
            &crate::daemon::stores::Call { store: Store::Schedule, action: "snooze", args: &args },
        )
    }

    #[test]
    fn a_snooze_moves_a_reminder_to_a_time_still_ahead_of_the_moment_it_was_asked() {
        let (dir, roots) = rig("snoozenow");
        let starts = 1_800_000_000;
        let id = store_at(&roots).create(&draft("Standup", starts, 3600)).unwrap();
        store_at(&roots).raise_notice(id, starts, starts - 3600).unwrap();
        store_at(&roots).mark_sent(id, starts, starts - 3600).unwrap();
        let now = starts - 600;
        let moved = snooze_at(&roots, id, starts, now);

        let late = store_at(&roots).create(&draft("Review", starts, DAY)).unwrap();
        store_at(&roots).raise_notice(late, starts, starts - DAY).unwrap();
        store_at(&roots).mark_sent(late, starts, starts - 1200).unwrap();
        let caught_up = snooze_at(&roots, late, starts, starts - 1100);
        let notice = store_at(&roots).notice_for(late, starts).unwrap().unwrap();

        let started = snooze_at(&roots, id, starts, starts + 60);
        let _ = std::fs::remove_dir_all(&dir);

        let fires_at = moved.unwrap()["fires_at"].as_i64().unwrap();
        assert!(
            fires_at > now && fires_at < starts,
            "a snooze asked for at {now} moved the reminder to {fires_at}, a time already gone"
        );
        let caught_up = caught_up.unwrap()["fires_at"].as_i64().unwrap();
        assert!(
            notice.sent_at.is_some_and(|sent| sent < notice.fires_at) && caught_up > starts - 1100,
            "a reminder sent late and then snoozed was moved to {caught_up}, before it was sent, so it never comes back"
        );
        assert!(
            started.is_err_and(|said| said.contains("already started")),
            "a snooze after the event started was not refused with the reason"
        );
    }

    #[test]
    fn a_snoozed_reminder_reaches_the_page_again_at_the_time_it_was_moved_to() {
        let (dir, roots) = rig("resend");
        let starts = 1_800_000_000;
        let id = store_at(&roots)
            .create(&draft("Standup", starts, 1800))
            .unwrap();
        let (access, token) = one_page();

        assert_eq!(
            sweep(
                &roots,
                Policy::default(),
                Some(&access),
                None,
                starts - 1800,
                None
            ),
            1
        );
        assert!(line_for(&access, &token).is_some());

        let moved = starts - 900;
        store_at(&roots).snooze_notice(id, starts, moved).unwrap();
        assert_eq!(
            sweep(
                &roots,
                Policy::default(),
                Some(&access),
                None,
                starts - 1200,
                None
            ),
            0,
            "a snoozed reminder came back before the time it was moved to"
        );
        assert!(line_for(&access, &token).is_none());

        assert_eq!(
            sweep(&roots, Policy::default(), Some(&access), None, moved, None),
            1,
            "a snoozed reminder never reached the page again, so Snooze does what \
             Ignore does to a page that stays open"
        );
        let line = line_for(&access, &token).expect("the page was told nothing");
        assert!(line.contains("Standup"), "{line}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_reminder_whose_time_passed_before_anything_swept_still_comes_due() {
        let (dir, roots) = rig("late");
        let starts = 1_800_000_000;
        let id = store_at(&roots)
            .create(&draft("Standup", starts, 1800))
            .unwrap();
        let (access, token) = one_page();

        let told = sweep(
            &roots,
            Policy::default(),
            Some(&access),
            None,
            starts - 600,
            None,
        );
        assert_eq!(
            told, 1,
            "a reminder whose time passed before this sweep ran was never raised, so \
             an event booked at shorter notice than its own lead is never reminded about"
        );
        assert!(
            line_for(&access, &token).is_some(),
            "the page was told nothing"
        );
        assert_eq!(
            store_at(&roots)
                .notice_for(id, starts)
                .unwrap()
                .unwrap()
                .state,
            crate::storage::schedule::NoticeState::Raised
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_reminder_whose_event_has_begun_is_recorded_as_missed() {
        let (dir, roots) = rig("missed");
        let starts = 1_800_000_000;
        let id = store_at(&roots)
            .create(&draft("Standup", starts, 1800))
            .unwrap();
        let (access, token) = one_page();

        let told = sweep(
            &roots,
            Policy::default(),
            Some(&access),
            None,
            starts + 60,
            None,
        );
        assert_eq!(
            told, 0,
            "an event that has already begun was still offered as something to answer"
        );
        assert!(
            line_for(&access, &token).is_none(),
            "the page was told about a reminder for an event that has begun"
        );
        let held = store_at(&roots)
            .notice_for(id, starts)
            .unwrap()
            .expect("the notice");
        assert_eq!(
            held.state,
            crate::storage::schedule::NoticeState::Missed,
            "a reminder nobody answered before its event began is not recorded as missed"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_reminder_that_came_due_with_nothing_to_carry_it_is_told_as_missed_when_its_event_begins() {
        let (dir, roots) = rig("uncarried");
        let starts = 1_800_000_000;
        let event_id = store_at(&roots).create(&draft("Standup", starts, 1800)).unwrap();
        let log_file = dir.join("daemon.log");
        let log = DaemonLog::open(&log_file, false).unwrap();
        let told = sweep(&roots, Policy::default(), None, None, starts - 1800, Some(&log));
        let held = store_at(&roots).notice_for(event_id, starts).unwrap().unwrap();
        sweep(&roots, Policy::default(), None, None, starts + 60, Some(&log));
        let logged = std::fs::read_to_string(&log_file).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(told, 0, "the control failed: a reminder with no page and no delivery was counted as told");
        assert!(held.delivered_at.is_none(), "a reminder nothing carried is recorded as shown: {held:?}");
        assert!(
            logged.contains("Standup began at") && logged.contains("closed as missed"),
            "a reminder that no page or platform carried was closed without saying it was missed: {logged}"
        );
    }

    #[test]
    fn a_reminder_a_page_listed_after_it_came_due_is_not_told_as_missed() {
        let (dir, roots) = rig("listed");
        let starts = 1_800_000_000;
        store_at(&roots).create(&draft("Standup", starts, 1800)).unwrap();
        let log_file = dir.join("daemon.log");
        let log = DaemonLog::open(&log_file, false).unwrap();
        sweep(&roots, Policy::default(), None, None, starts - 1800, Some(&log));
        let args = serde_json::json!({"at": starts - 1200});
        let listed = crate::daemon::stores::dispatch(
            &roots,
            Policy::default(),
            &crate::daemon::stores::Call { store: Store::Schedule, action: "notices", args: args.as_object().unwrap() },
        )
        .unwrap();
        sweep(&roots, Policy::default(), None, None, starts + 60, Some(&log));
        let logged = std::fs::read_to_string(&log_file).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(listed.to_string().contains("Standup"), "the control failed: the page was not given the standing reminder: {listed}");
        assert!(!logged.contains("Standup began at"), "a reminder a page listed was reported as never shown: {logged}");
    }

    #[test]
    fn a_reminder_never_raised_before_its_event_began_is_told_and_one_that_was_shown_is_not() {
        let (dir, roots) = rig("missedtold");
        let starts = 1_800_000_000;
        store_at(&roots).create(&draft("Standup", starts, 1800)).unwrap();
        store_at(&roots).create(&draft("Review", starts + 7200, 1800)).unwrap();
        let (port, seen) = a_platform_that_records_what_it_was_sent();
        let config = configured(
            &dir,
            &format!(
                "[schedule]\nreminder_delivery = \"telegram\"\nreminder_destination = \"12345\"\n\n\
                 [platforms.telegram]\ntoken = \"test-token\"\n\
                 api_base_url = \"http://127.0.0.1:{port}\"\n"
            ),
        );
        let log_file = dir.join("daemon.log");
        let log = DaemonLog::open(&log_file, false).unwrap();
        sweep(&roots, Policy::default(), None, Some(&config), starts + 7200 - 1800, Some(&log));
        sweep(&roots, Policy::default(), None, Some(&config), starts + 7200 + 60, Some(&log));
        let requests = seen.lock().unwrap().clone();
        let logged = std::fs::read_to_string(&log_file).unwrap_or_default();
        let told_missed: Vec<&String> = requests.iter().filter(|r| r.contains("could not be raised")).collect();
        assert_eq!(told_missed.len(), 1, "{requests:?}");
        assert!(told_missed[0].contains("Standup"), "{}", told_missed[0]);
        assert!(logged.contains("Standup began at") && logged.contains("closed as missed"), "{logged}");
        assert!(!logged.contains("Review began at"), "a reminder that was shown was reported as never raised: {logged}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn a_platform_that_records_what_it_was_sent() -> (u16, Arc<std::sync::Mutex<Vec<String>>>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("no free port");
        let port = listener.local_addr().unwrap().port();
        let held: Arc<std::sync::Mutex<Vec<String>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
        let writing = Arc::clone(&held);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut buffer = [0u8; 8192];
                let read = stream.read(&mut buffer).unwrap_or(0);
                let request = String::from_utf8_lossy(&buffer[..read]).to_string();
                writing.lock().unwrap().push(request);
                let body = "{\"ok\":true,\"result\":{\"message_id\":1}}";
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(reply.as_bytes());
            }
        });
        (port, held)
    }

    fn configured(dir: &std::path::Path, body: &str) -> crate::config::Config {
        let held = dir.join("operator-config");
        std::fs::create_dir_all(&held).unwrap();
        std::fs::write(held.join(crate::config::load::CONFIG_FILE), body).unwrap();
        let nowhere = dir.join("nothing-here");
        let paths = crate::config::load::Paths {
            system_dir: nowhere.clone(),
            user_dir: held,
            project_dir: nowhere,
        };
        crate::config::load(&paths).expect("a configuration the schema accepts")
    }

    #[test]
    fn a_reminder_reaches_the_platform_an_operator_named() {
        let (dir, roots) = rig("platform");
        let starts = 1_800_000_000;
        store_at(&roots)
            .create(&draft("Standup", starts, 1800))
            .unwrap();
        let (port, seen) = a_platform_that_records_what_it_was_sent();
        let config = configured(
            &dir,
            &format!(
                "[schedule]\nreminder_delivery = \"telegram\"\nreminder_destination = \"12345\"\n\n\
                 [platforms.telegram]\ntoken = \"test-token\"\n\
                 api_base_url = \"http://127.0.0.1:{port}\"\n"
            ),
        );

        let told = sweep(
            &roots,
            Policy::default(),
            None,
            Some(&config),
            starts - 1800,
            None,
        );
        assert_eq!(
            told, 1,
            "a reminder was sent to the platform and nothing counted it as delivered"
        );
        let requests = seen.lock().unwrap().clone();
        assert_eq!(
            requests.len(),
            1,
            "the platform was asked {} time(s) to carry the reminder",
            requests.len()
        );
        assert!(
            requests[0].contains("Standup"),
            "the reminder reached the platform without saying what it is about: {}",
            requests[0]
        );
        assert!(
            requests[0].contains("12345"),
            "the reminder reached the platform without the chat it was addressed to: {}",
            requests[0]
        );
        assert!(
            requests[0].contains("starts in 30 minutes"),
            "the reminder says something other than how long is left when it was \
             sent: {}",
            requests[0]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn a_platform_that_refuses_once() -> (u16, Arc<std::sync::atomic::AtomicUsize>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("no free port");
        let port = listener.local_addr().unwrap().port();
        let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counting = Arc::clone(&asked);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut buffer = [0u8; 8192];
                let _ = stream.read(&mut buffer);
                let (status, body) = match counting.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
                    0 => ("400 Bad Request", "{\"ok\":false,\"error_code\":400,\"description\":\"Bad Request: chat not found\"}"),
                    _ => ("200 OK", "{\"ok\":true,\"result\":{\"message_id\":1}}"),
                };
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(reply.as_bytes());
            }
        });
        (port, asked)
    }

    #[test]
    fn a_reminder_the_platform_refused_is_sent_again_and_arrives() {
        let (dir, roots) = rig("refused-once");
        let starts = 1_800_000_000;
        let id = store_at(&roots).create(&draft("Standup", starts, 1800)).unwrap();
        let (port, asked) = a_platform_that_refuses_once();
        let config = configured(
            &dir,
            &format!(
                "[schedule]\nreminder_delivery = \"telegram\"\nreminder_destination = \"12345\"\n\n\
                 [platforms.telegram]\ntoken = \"test-token\"\n\
                 api_base_url = \"http://127.0.0.1:{port}\"\n"
            ),
        );
        sweep(&roots, Policy::default(), None, Some(&config), starts - 1800, None);
        let first = asked.load(std::sync::atomic::Ordering::SeqCst);
        sweep(&roots, Policy::default(), None, Some(&config), starts - 1790, None);
        let asked = asked.load(std::sync::atomic::Ordering::SeqCst);
        let delivered = store_at(&roots).notice_for(id, starts).ok().flatten().and_then(|notice| notice.delivered_at).is_some();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(first, 1, "the control failed: the first sweep did not ask the platform once");
        assert_eq!(asked, 2, "a reminder the platform refused was never tried again");
        assert!(delivered, "a reminder the platform accepted on the second try is not recorded as delivered");
    }

    #[test]
    fn a_reminder_whose_sending_cannot_be_recorded_is_not_sent_again_on_every_tick() {
        let (dir, roots) = rig("sentonce");
        let starts = 1_800_000_000;
        store_at(&roots).create(&draft("Standup", starts, 1800)).unwrap();
        let (port, seen) = a_platform_that_records_what_it_was_sent();
        let config = configured(
            &dir,
            &format!(
                "[schedule]\nreminder_delivery = \"telegram\"\nreminder_destination = \"12345\"\n\n\
                 [platforms.telegram]\ntoken = \"test-token\"\n\
                 api_base_url = \"http://127.0.0.1:{port}\"\n"
            ),
        );
        let refusing = rusqlite::Connection::open(roots.get(Store::Schedule).join(crate::storage::stores::SCHEDULE_FILE)).unwrap();
        refusing
            .execute_batch("CREATE TRIGGER refuse_sent BEFORE UPDATE OF sent_at ON reminder_notices BEGIN SELECT RAISE(ABORT, 'sent_at cannot be written'); END;")
            .unwrap();
        let tick = |at: i64| sweep(&roots, Policy::default(), None, Some(&config), at, None);
        tick(starts - 1800);
        tick(starts - 1790);
        refusing.execute_batch("DROP TRIGGER refuse_sent").unwrap();
        tick(starts - 1780);
        tick(starts - 1770);
        let requests = seen.lock().unwrap().len();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            requests, 1,
            "the reminder went to the chat {requests} times across four ticks, two of them with its sending unrecordable"
        );
    }

    #[test]
    fn a_reminder_carried_late_says_how_long_is_left_rather_than_its_lead() {
        let (dir, roots) = rig("late-body");
        let starts = 1_800_000_000;
        store_at(&roots)
            .create(&draft("Standup", starts, 1800))
            .unwrap();
        let (port, seen) = a_platform_that_records_what_it_was_sent();
        let config = configured(
            &dir,
            &format!(
                "[schedule]\nreminder_delivery = \"telegram\"\nreminder_destination = \"12345\"\n\n\
                 [platforms.telegram]\ntoken = \"test-token\"\n\
                 api_base_url = \"http://127.0.0.1:{port}\"\n"
            ),
        );

        sweep(
            &roots,
            Policy::default(),
            None,
            Some(&config),
            starts - 120,
            None,
        );
        let requests = seen.lock().unwrap().clone();
        assert_eq!(requests.len(), 1, "the platform was not asked to carry it");
        assert!(
            requests[0].contains("starts in 2 minutes"),
            "a reminder sent two minutes before its event says the lead it was set \
             with rather than the time that is left: {}",
            requests[0]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_platform_with_nowhere_to_arrive_is_not_asked_to_carry_anything() {
        let (dir, roots) = rig("nowhere");
        let starts = 1_800_000_000;
        store_at(&roots)
            .create(&draft("Standup", starts, 1800))
            .unwrap();
        let (port, seen) = a_platform_that_records_what_it_was_sent();
        let config = configured(
            &dir,
            &format!(
                "[schedule]\nreminder_delivery = \"telegram\"\n\n\
                 [platforms.telegram]\ntoken = \"test-token\"\n\
                 api_base_url = \"http://127.0.0.1:{port}\"\n"
            ),
        );

        let told = sweep(
            &roots,
            Policy::default(),
            None,
            Some(&config),
            starts - 1800,
            None,
        );
        assert_eq!(
            told, 0,
            "a reminder with nowhere to arrive was counted as delivered"
        );
        assert!(
            seen.lock().unwrap().is_empty(),
            "a reminder was sent to a platform with no chat named, so it arrives \
             nowhere and reads as sent"
        );
        assert_eq!(
            store_at(&roots)
                .notice_for(1, starts)
                .unwrap()
                .unwrap()
                .state,
            crate::storage::schedule::NoticeState::Raised,
            "the reminder was closed rather than left for a page to show"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_reminder_with_no_page_open_stands_rather_than_being_answered() {
        let (dir, roots) = rig("nopage");
        let starts = 1_800_000_000;
        let id = store_at(&roots)
            .create(&draft("Standup", starts, 1800))
            .unwrap();

        let told = sweep(&roots, Policy::default(), None, None, starts - 1800, None);
        assert_eq!(told, 0);
        let held = store_at(&roots)
            .notice_for(id, starts)
            .unwrap()
            .expect("the notice");
        assert_eq!(
            held.state,
            crate::storage::schedule::NoticeState::Raised,
            "a reminder raised with nothing to show it on was closed, so opening a \
             page later shows nothing"
        );

        let (access, token) = one_page();
        let now = starts - 1700;
        let waiting = store_at(&roots).reminders_due(now, now).unwrap();
        assert_eq!(
            waiting.len(),
            1,
            "a page opening after the reminder was raised is told nothing about it"
        );
        let _ = sweep(&roots, Policy::default(), Some(&access), None, now, None);
        assert!(
            line_for(&access, &token).is_none(),
            "the sweep pushed a reminder the page reads for itself when it opens"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_snooze_the_page_is_offered_is_the_next_rung_down() {
        let (dir, roots) = rig("rung");
        let starts = 1_800_000_000;
        let store = store_at(&roots);
        let id = store.create(&draft("Standup", starts, DAY)).unwrap();
        let held = store
            .reminders_due(starts - DAY, starts - DAY - 60)
            .unwrap()
            .remove(0);
        let ServerMessage::Reminder { snooze_lead, .. } = message(&store, &held) else {
            panic!("the sweep sends something other than a reminder");
        };
        assert_eq!(snooze_lead, Some(2 * 3600));

        store.raise_notice(id, starts, starts - DAY).unwrap();
        store.snooze_notice(id, starts, starts - 300).unwrap();
        let shortest = store
            .reminders_due(starts - 300, starts - 400)
            .unwrap()
            .remove(0);
        let ServerMessage::Reminder { snooze_lead, .. } = message(&store, &shortest) else {
            panic!("the sweep sends something other than a reminder");
        };
        assert_eq!(
            snooze_lead, None,
            "a reminder at the shortest rung is offered a snooze that would move it \
             to a time the ladder does not hold"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn a_platform_that_never_answers() -> u16 {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("no free port");
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let mut held = Vec::new();
            for stream in listener.incoming().flatten() {
                held.push(stream);
            }
        });
        port
    }

    #[test]
    fn a_platform_that_never_answers_does_not_hold_the_next_reminder() {
        let (dir, roots) = rig("never-answers");
        let starts = 1_800_000_000;
        let first = store_at(&roots).create(&draft("First", starts, 1800)).unwrap();
        let second = store_at(&roots).create(&draft("Second", starts + 60, 1860)).unwrap();
        let port = a_platform_that_never_answers();
        let config = configured(
            &dir,
            &format!(
                "[schedule]\nreminder_delivery = \"telegram\"\nreminder_destination = \"12345\"\n\n\
                 [platforms.telegram]\ntoken = \"test-token\"\n\
                 api_base_url = \"http://127.0.0.1:{port}\"\n"
            ),
        );
        let sweeping = roots.clone();
        let (done, finished) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = done.send(sweep(&sweeping, Policy::default(), None, Some(&config), starts - 1800, None));
        });
        let returned = finished.recv_timeout(std::time::Duration::from_secs(20));
        let sent = |id: i64, at: i64| store_at(&roots).notice_for(id, at).ok().flatten().and_then(|notice| notice.sent_at).is_some();
        let both = (sent(first, starts), sent(second, starts + 60));
        assert!(returned.is_ok(), "a sweep was held for 20s by one platform that never answers, so the reminders behind it wait: {both:?}");
        assert_eq!(both, (true, true), "a reminder due beside one stuck on an unanswering platform was not sent in the same sweep");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
