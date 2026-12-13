use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex};
#[cfg(test)]
use std::time::{Duration, Instant};

use super::protocol::{Answer, ServerMessage};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pending {
    pub session_id: String,
    pub call_id: String,
    pub tool: String,
    pub summary: String,
    pub whole: String,
    pub classification: String,
    pub sandbox: String,
    pub grant_scope: String,
    pub folder_scope: String,
    pub facts: Vec<String>,
    pub details: Vec<String>,
    pub kind: String,
    pub heading: String,
    pub confirm: bool,
    pub needs_user_password: bool,
    pub answer: Option<Answer>,
    pub operator: Option<String>,
    pub reach: Option<Box<NetworkReach>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetworkReach {
    pub named: String,
    pub host: String,
    pub peer: std::net::SocketAddr,
    pub user: Option<String>,
    pub runs: Option<String>,
}

pub fn hides_how_it_reads(c: char) -> bool {
    c.is_control()
        || matches!(
            c as u32,
            0x00AD | 0x061C | 0x180E | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2064 | 0x2066..=0x206F | 0xFEFF | 0xFFF9..=0xFFFB
        )
}

pub fn shown_whole(text: &str) -> (String, Vec<String>) {
    let mut shown = String::new();
    let mut outside: Vec<String> = Vec::new();
    for c in text.chars() {
        match c {
            '\n' => shown.push_str("\\n"),
            '\t' => shown.push_str("\\t"),
            '\r' => shown.push_str("\\r"),
            _ if hides_how_it_reads(c) => shown.push_str(&format!("<U+{:04X}>", c as u32)),
            _ => {
                shown.push(c);
                if !c.is_ascii() && !crate::cli::ui::permission::plain_punctuation(c) {
                    let named = format!("{c} U+{:04X}", c as u32);
                    if !outside.contains(&named) {
                        outside.push(named);
                    }
                }
            }
        }
    }
    (shown, outside)
}

impl Pending {
    pub fn to_message(&self) -> ServerMessage {
        ServerMessage::PermRequest {
            session_id: self.session_id.clone(),
            call_id: self.call_id.clone(),
            tool: self.tool.clone(),
            summary: self.summary.clone(),
            whole: self.whole.clone(),
            classification: self.classification.clone(),
            sandbox: self.sandbox.clone(),
            grant_scope: self.grant_scope.clone(),
            folder_scope: self.folder_scope.clone(),
            facts: self.facts.clone(),
            details: self.details.clone(),
            kind: self.kind.clone(),
            heading: self.heading.clone(),
            confirm: self.confirm,
            needs_user_password: self.needs_user_password,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Decided {
        answer: Answer,
        operator: String,
        reason: Option<String>,
    },
    Canceled { reason: String },
}

#[derive(Default)]
struct Inner {
    pending: HashMap<String, Pending>,
    issued_questions: std::collections::HashSet<String>,
    version: u64,
    canceled: HashMap<String, String>,
    refusing: HashMap<String, String>,
    reasons: HashMap<String, String>,
    refused_in_order: std::collections::VecDeque<String>,
    lapsed: std::collections::VecDeque<String>,
    runs_over: std::collections::VecDeque<String>,
}

const SESSIONS_REMEMBERED_AS_REFUSING: usize = 256;

const LAPSED_QUESTIONS_REMEMBERED: usize = 256;

impl Inner {
    fn refuse_from_now_on(&mut self, session_id: &str, reason: &str) {
        if self
            .refusing
            .insert(session_id.to_string(), reason.to_string())
            .is_none()
        {
            self.refused_in_order.push_back(session_id.to_string());
        }
        while self.refused_in_order.len() > SESSIONS_REMEMBERED_AS_REFUSING
            && let Some(oldest) = self.refused_in_order.pop_front()
        {
            self.refusing.remove(&oldest);
        }
    }

    fn its_run_is_over(&self, session_id: &str) -> bool {
        self.runs_over.iter().any(|over| over == session_id)
    }
}

pub trait Announce: Send + Sync {
    fn raised(&self, session_id: &str, message: &ServerMessage, answer_by: Option<std::time::Instant>);
}

pub const THE_QUESTION_WINDOW_LAPSED: &str = "nobody answered within `limits.question_timeout_minutes`";

#[derive(Clone, Default)]
pub struct Broker {
    inner: Arc<(Mutex<Inner>, Condvar)>,
    announce: Arc<Mutex<Option<Arc<dyn Announce>>>>,
    asked_elsewhere: Arc<Mutex<HashMap<String, Broker>>>,
}

#[cfg(test)]
pub(crate) fn asked_again_about(question: &str, call_id: &str) -> bool {
    question.strip_prefix(call_id).is_some_and(|rest| rest.starts_with(QUESTION_AGAIN))
}

const QUESTION_AGAIN: &str = ":question:";

fn key(session_id: &str, call_id: &str) -> String {
    format!("{session_id}/{call_id}")
}

impl Broker {
    pub fn new() -> Broker {
        Broker::default()
    }

    pub fn announce_to(&self, listener: Arc<dyn Announce>) {
        *self.announce.lock().unwrap_or_else(|e| e.into_inner()) = Some(listener);
    }

    fn announce(&self, session_id: &str, message: &ServerMessage, answer_by: Option<std::time::Instant>) {
        let listener = self
            .announce
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(listener) = listener {
            listener.raised(session_id, message, answer_by);
        }
    }

    #[cfg(test)]
    pub(crate) fn question_for_call(&self, session: &str, call: &str) -> String {
        self.outstanding(session).iter().find(|pending| asked_again_about(&pending.call_id, call))
            .map(|pending| pending.call_id.clone()).unwrap_or_else(|| call.to_string())
    }

    pub fn request(&self, pending: Pending) -> Outcome {
        self.request_until(pending, None)
    }

    pub fn request_until(&self, pending: Pending, answer_by: Option<std::time::Instant>) -> Outcome {
        self.request_until_controlled(pending, answer_by, || false).0
    }

    pub(crate) fn request_until_controlled(&self, mut pending: Pending, answer_by: Option<std::time::Instant>, mut rebel_decides: impl FnMut() -> bool) -> (Outcome, bool) {
        let session_id = pending.session_id.clone();
        let (lock, condvar) = &*self.inner;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(reason) = inner.refusing.get(&session_id) {
            return (Outcome::Canceled { reason: reason.clone() }, false);
        }
        let original_call = pending.call_id.clone();
        let mut id;
        loop {
            let nonce = match crate::mcp::tokens::random_hex_32() {
                Ok(nonce) => nonce,
                Err(why) => return (Outcome::Canceled { reason: format!("Permission question could not be identified securely: {why}. The call was not approved; restore the system random source and ask again.") }, false),
            };
            pending.call_id = format!("{original_call}{QUESTION_AGAIN}{nonce}");
            id = key(&session_id, &pending.call_id);
            if inner.issued_questions.insert(id.clone()) { break; }
        }
        let call_id = pending.call_id.clone();
        let raised = pending.to_message();
        inner.pending.insert(id.clone(), pending);
        inner.version += 1;
        condvar.notify_all();
        drop(inner);

        self.announce(&session_id, &raised, answer_by);

        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut rebel_profile = false;
        let outcome = loop {
            if let Some(reason) = inner.canceled.remove(&id) {
                inner.pending.remove(&id);
                break Outcome::Canceled { reason };
            }
            if let Some(entry) = inner.pending.get(&id)
                && let Some(answer) = entry.answer
            {
                let operator = entry.operator.clone().unwrap_or_else(|| "operator".into());
                inner.pending.remove(&id);
                let reason = inner.reasons.remove(&id);
                inner.version += 1;
                condvar.notify_all();
                break Outcome::Decided {
                    answer,
                    operator,
                    reason,
                };
            }
            drop(inner);
            let rebel = rebel_decides();
            inner = lock.lock().unwrap_or_else(|e| e.into_inner());
            if rebel && inner.pending.get(&id).is_some_and(|entry| entry.answer.is_none()) && !inner.canceled.contains_key(&id) {
                inner.pending.remove(&id);
                inner.version += 1;
                condvar.notify_all();
                rebel_profile = true;
                break Outcome::Decided { answer: Answer::Once, operator: "Rebel Mode".to_string(), reason: None };
            }
            inner = match answer_by {
                None => condvar.wait_timeout(inner, std::time::Duration::from_millis(50)).unwrap_or_else(std::sync::PoisonError::into_inner).0,
                Some(by) => {
                    let left = by.saturating_duration_since(std::time::Instant::now());
                    if left.is_zero() {
                        inner.pending.remove(&id);
                        if inner.lapsed.len() >= LAPSED_QUESTIONS_REMEMBERED {
                            inner.lapsed.pop_front();
                        }
                        inner.lapsed.push_back(id.clone());
                        inner.version += 1;
                        condvar.notify_all();
                        break Outcome::Canceled {
                            reason: THE_QUESTION_WINDOW_LAPSED.to_string(),
                        };
                    }
                    condvar
                        .wait_timeout(inner, left.min(std::time::Duration::from_millis(50)))
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .0
                }
            };
        };
        drop(inner);
        let answer = match &outcome {
            Outcome::Decided { answer, .. } => *answer,
            Outcome::Canceled { .. } => Answer::Deny,
        };
        let settled_by = match &outcome {
            Outcome::Decided { operator, .. } => operator.clone(),
            Outcome::Canceled { reason } => format!("Resolute: {reason}"),
        };
        self.announce(&session_id, &ServerMessage::PermResolved { session_id: session_id.clone(), call_id, answer, settled_by }, None);
        (outcome, rebel_profile)
    }

    pub fn decide(
        &self,
        session_id: &str,
        call_id: &str,
        answer: Answer,
        operator: &str,
    ) -> Result<(), String> {
        self.decide_with_phrase(session_id, call_id, answer, operator, None)
    }

    pub fn decide_with_phrase(
        &self,
        session_id: &str,
        call_id: &str,
        answer: Answer,
        operator: &str,
        typed: Option<&str>,
    ) -> Result<(), String> {
        self.decide_giving_reason(session_id, call_id, answer, operator, typed, None)
    }

    pub fn decide_giving_reason(
        &self,
        session_id: &str,
        call_id: &str,
        answer: Answer,
        operator: &str,
        typed: Option<&str>,
        reason: Option<&str>,
    ) -> Result<(), String> {
        self.decide_credentialed(session_id, call_id, answer, operator, typed, reason, false)
    }

    pub fn reach_asked_of(&self, session_id: &str, call_id: &str) -> Option<NetworkReach> {
        let (lock, _) = &*self.inner;
        let inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        inner.pending.get(&key(session_id, call_id)).and_then(|entry| entry.reach.as_deref().cloned())
    }

    pub fn question_kind_of(&self, session_id: &str, call_id: &str) -> Option<String> {
        let (lock, _) = &*self.inner;
        let inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        inner.pending.get(&key(session_id, call_id)).map(|entry| entry.kind.clone())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn decide_credentialed(
        &self,
        session_id: &str,
        call_id: &str,
        answer: Answer,
        operator: &str,
        typed: Option<&str>,
        reason: Option<&str>,
        verified: bool,
    ) -> Result<(), String> {
        let (lock, condvar) = &*self.inner;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        let id = key(session_id, call_id);
        let Some(entry) = inner.pending.get_mut(&id) else {
            return Err(format!(
                "Session {session_id} has no permission question waiting under that id: it may have been answered or withdrawn elsewhere, on another page, in a terminal or in a chat. Nothing was done. `resolute session approve {session_id} <yes|no>` answers the one waiting now."
            ));
        };
        if entry.answer.is_some() {
            return Err(format!(
                "The request for call {call_id} has already been answered."
            ));
        }
        if answer == Answer::Always && (entry.kind != "single" || entry.confirm || !crate::sandbox::grants::is_folder_scope(&entry.grant_scope)) {
            return Err("Always is available only for a named folder permission. The operator must choose this call or deny for this question.".into());
        }
        let physical = crate::sandbox::tiers::Tier::parse(&entry.kind).filter(|tier| tier.asks_every_time());
        let answer = match (physical, answer) {
            (Some(_), Answer::Session | Answer::Folder) => Answer::Once,
            (_, Answer::Folder) if entry.folder_scope.is_empty() => Answer::Session,
            (_, answer) => answer,
        };
        if entry.confirm && matches!(answer, Answer::Session | Answer::Folder | Answer::Always) {
            return Err(format!(
                "The request for call {call_id} runs a command that cannot be undone, \
                 so it is answered once or not at all."
            ));
        }
        if entry.grant_scope.is_empty() && answer == Answer::Session {
            return Err(format!(
                "The request for call {call_id} carries no scope to keep, so a grant \
                 for the session would cover nothing and the next call like it would \
                 be put to you again anyway. Answer it for this call, or refuse it."
            ));
        }
        if entry.needs_user_password
            && answer != Answer::Deny
            && !verified
        {
            return Err(format!(
                "The request for call {call_id} runs a command that cannot be undone. \
                 {}",
                "The operator must re-enter the user password after reviewing exactly what runs."
            ));
        }
        if entry.confirm && !entry.needs_user_password && answer != Answer::Deny && !typed.is_some_and(crate::sandbox::catastrophic::type_back_accepted) {
            return Err(format!("The operator must type the confirmation phrase after reviewing the command for call {call_id}. {}", crate::sandbox::catastrophic::CONFIRM_INSTRUCTION));
        }
        if entry.kind == crate::cli::ui::permission::WAIVER_KIND
            && answer != Answer::Deny
            && typed.and_then(|typed| crate::cli::ui::permission::waiver_answer(&entry.tool, typed))
                != Some(crate::cli::run::PromptAnswer::Session)
        {
            return Err(format!(
                "The request for call {call_id} lifts the syscall filter for {tool} for the rest \
                 of the session, so it is answered by typing the tool's name. Type {tool} to \
                 lift it, or refuse it.",
                tool = entry.tool
            ));
        }
        entry.answer = Some(answer);
        entry.operator = Some(operator.to_string());
        if let Some(reason) = reason.map(str::trim).filter(|reason| !reason.is_empty()) {
            inner.reasons.insert(id, reason.to_string());
        }
        inner.version += 1;
        condvar.notify_all();
        Ok(())
    }

    pub fn lapsed_unanswered(&self, session_id: &str, call_id: &str) -> bool {
        let (lock, _) = &*self.inner;
        let inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        inner.lapsed.contains(&key(session_id, call_id))
    }

    pub fn withdraw_the_question(&self, session_id: &str, call_id: &str, reason: &str) -> bool {
        let (lock, condvar) = &*self.inner;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        let id = key(session_id, call_id);
        let open = inner.pending.get(&id).is_some_and(|entry| entry.answer.is_none());
        if open {
            inner.canceled.insert(id, reason.to_string());
            inner.version += 1;
            condvar.notify_all();
        }
        open
    }

    pub fn cancel(&self, session_id: &str, reason: &str) {
        self.withdraw(session_id, reason, true);
    }

    pub fn withdraw_every_question(&self, session_id: &str, reason: &str) {
        self.withdraw(session_id, reason, false);
    }

    pub fn withdraws_also_reach(&self, session_id: &str, asked_on: Broker) {
        if self.is_the_same_broker_as(&asked_on) {
            return;
        }
        match self.refusal_of(session_id) {
            Some(reason) => asked_on.withdraw_here(session_id, &reason, true),
            None => asked_on.no_longer_refuse(session_id),
        }
        self.asked_elsewhere.lock().unwrap_or_else(|e| e.into_inner()).insert(session_id.to_string(), asked_on);
    }

    pub(crate) fn forget_where_it_asks(&self, session_id: &str) {
        let elsewhere = self.asked_elsewhere.lock().unwrap_or_else(|e| e.into_inner()).remove(session_id);
        self.no_longer_refuse(session_id);
        {
            let (lock, _) = &*self.inner;
            let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
            if !inner.its_run_is_over(session_id) {
                inner.runs_over.push_back(session_id.to_string());
            }
            while inner.runs_over.len() > SESSIONS_REMEMBERED_AS_REFUSING {
                inner.runs_over.pop_front();
            }
        }
        if let Some(asked_on) = elsewhere {
            asked_on.no_longer_refuse(session_id);
        }
    }

    pub(crate) fn a_run_begins(&self, session_id: &str) {
        self.no_longer_refuse(session_id);
        let (lock, _) = &*self.inner;
        lock.lock().unwrap_or_else(|e| e.into_inner()).runs_over.retain(|over| over != session_id);
    }

    fn refusal_of(&self, session_id: &str) -> Option<String> {
        let (lock, _) = &*self.inner;
        lock.lock().unwrap_or_else(|e| e.into_inner()).refusing.get(session_id).cloned()
    }

    fn no_longer_refuse(&self, session_id: &str) {
        let (lock, _) = &*self.inner;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        if inner.refusing.remove(session_id).is_some() {
            inner.refused_in_order.retain(|held| held != session_id);
        }
    }

    fn withdraw(&self, session_id: &str, reason: &str, for_good: bool) {
        self.withdraw_here(session_id, reason, for_good);
        let elsewhere = self.asked_elsewhere.lock().unwrap_or_else(|e| e.into_inner()).get(session_id).cloned();
        if let Some(asked_on) = elsewhere {
            asked_on.withdraw_here(session_id, reason, for_good);
        }
    }

    fn withdraw_here(&self, session_id: &str, reason: &str, for_good: bool) {
        let (lock, condvar) = &*self.inner;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        let prefix = format!("{session_id}/");
        let ids: Vec<String> = inner
            .pending
            .keys()
            .filter(|k| k.starts_with(&prefix))
            .cloned()
            .collect();
        for id in ids {
            inner.canceled.insert(id, reason.to_string());
        }
        if for_good && !inner.its_run_is_over(session_id) {
            inner.refuse_from_now_on(session_id, reason);
        }
        inner.version += 1;
        condvar.notify_all();
    }


    pub fn is_the_same_broker_as(&self, other: &Broker) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }

    pub fn still_asks(&self, session_id: &str, call_id: &str) -> bool {
        self.outstanding(session_id).iter().any(|pending| pending.call_id == call_id)
    }

    pub fn outstanding(&self, session_id: &str) -> Vec<Pending> {
        let (lock, _) = &*self.inner;
        let inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        let prefix = format!("{session_id}/");
        let mut found: Vec<Pending> = inner
            .pending
            .iter()
            .filter(|(k, _)| k.starts_with(&prefix))
            .map(|(_, v)| v.clone())
            .filter(|p| p.answer.is_none())
            .collect();
        found.sort_by(|a, b| a.call_id.cmp(&b.call_id));
        found
    }

    pub fn is_waiting(&self, session_id: &str) -> bool {
        !self.outstanding(session_id).is_empty()
    }

    #[cfg(test)]
    pub fn wait_until_pending(&self, session_id: &str, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let (lock, condvar) = &*self.inner;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            let prefix = format!("{session_id}/");
            if inner
                .pending
                .values()
                .any(|p| p.answer.is_none() && key(&p.session_id, &p.call_id).starts_with(&prefix))
            {
                return true;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            let (guard, _) = condvar
                .wait_timeout(inner, left)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            inner = guard;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asking_on(broker: &Broker, session: &str) -> std::sync::mpsc::Receiver<Outcome> {
        let (told, outcome) = std::sync::mpsc::channel();
        let asking = broker.clone();
        let question = pending(session, "call-asked-elsewhere");
        std::thread::spawn(move || {
            let _ = told.send(asking.request_until(question, None));
        });
        outcome
    }

    fn still_open_or_answered(broker: &Broker, session: &str, outcome: &std::sync::mpsc::Receiver<Outcome>) -> Option<Outcome> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(answered) = outcome.try_recv() {
                return Some(answered);
            }
            if !broker.outstanding(session).is_empty() {
                return None;
            }
            assert!(Instant::now() < deadline, "the question neither opened nor was answered");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_session_ended_before_its_route_moved_is_refused_where_it_now_asks() {
        let daemon = Broker::new();
        let conversation = Broker::new();
        daemon.cancel("s_ended_early", "the session was ended");
        daemon.withdraws_also_reach("s_ended_early", conversation.clone());
        let outcome = asking_on(&conversation, "s_ended_early");
        let seen = still_open_or_answered(&conversation, "s_ended_early", &outcome);
        conversation.cancel("s_ended_early", "the row is over");
        assert!(
            matches!(seen, Some(Outcome::Canceled { ref reason }) if reason == "the session was ended"),
            "a session ended before its route moved still asks where it now asks: {seen:?}"
        );
    }

    #[test]
    fn an_end_that_lands_after_the_run_is_over_leaves_nothing_the_next_run_inherits() {
        let daemon = Broker::new();
        let conversation = Broker::new();
        daemon.withdraws_also_reach("s_raced", conversation.clone());
        daemon.forget_where_it_asks("s_raced");
        daemon.cancel("s_raced", "the session was ended");
        daemon.withdraws_also_reach("s_raced", conversation.clone());
        let outcome = asking_on(&conversation, "s_raced");
        let seen = still_open_or_answered(&conversation, "s_raced", &outcome);
        conversation.cancel("s_raced", "the row is over");
        assert!(seen.is_none(), "an end that landed after the run was over refused the next run's question: {seen:?}");
    }

    #[test]
    fn the_next_run_of_an_ended_session_is_asked_again_where_it_asks() {
        let daemon = Broker::new();
        let conversation = Broker::new();
        daemon.withdraws_also_reach("s_resumed", conversation.clone());
        daemon.cancel("s_resumed", "the session was ended");
        daemon.forget_where_it_asks("s_resumed");
        daemon.withdraws_also_reach("s_resumed", conversation.clone());
        let outcome = asking_on(&conversation, "s_resumed");
        let seen = still_open_or_answered(&conversation, "s_resumed", &outcome);
        conversation.cancel("s_resumed", "the row is over");
        assert!(seen.is_none(), "the next run of an ended session was refused before anyone was asked: {seen:?}");
    }

    fn pending(session: &str, call: &str) -> Pending {
        Pending { needs_user_password: false,
            session_id: session.into(),
            call_id: call.into(),
            tool: "Bash".into(),
            summary: "rm -rf build/".into(),
            whole: "rm -rf build/".into(),
            classification: "write (layer 2)".into(),
            sandbox: "./build/**".into(),
            grant_scope: "Bash for this session".into(),
            folder_scope: String::new(),
            facts: vec!["Bash  rm -rf ./build".into()],
            details: Vec::new(),
            kind: "single".into(),
            heading: String::new(),
            confirm: false,
            answer: None,
            operator: None,
            reach: None,
        }
    }

    #[test]
    fn a_rebel_settlement_names_its_source_after_raising_the_question() {
        #[derive(Default)]
        struct Recorded { frames: Mutex<Vec<ServerMessage>> }
        impl Announce for Recorded {
            fn raised(&self, _: &str, message: &ServerMessage, _: Option<Instant>) { self.frames.lock().unwrap().push(message.clone()); }
        }
        let broker = Broker::new();
        let recorded = Arc::new(Recorded::default());
        broker.announce_to(recorded.clone());
        let (_, rebel) = broker.request_until_controlled(pending("s_settlement", "call"), None, || true);
        assert!(rebel);
        let frames = recorded.frames.lock().unwrap();
        assert!(matches!(frames[0], ServerMessage::PermRequest { .. }));
        let resolved = frames.iter().find(|frame| matches!(frame, ServerMessage::PermResolved { .. })).unwrap().to_json();
        assert_eq!(resolved["settled_by"], "Rebel Mode");
    }

    #[test]
    fn every_decided_or_withdrawn_question_announces_its_own_resolution() {
        #[derive(Default)]
        struct Recorded { frames: Mutex<Vec<ServerMessage>> }
        impl Announce for Recorded {
            fn raised(&self, _: &str, message: &ServerMessage, _: Option<Instant>) {
                self.frames.lock().unwrap().push(message.clone());
            }
        }
        let mut missing = Vec::new();
        for ending in ["decided", "withdrawn", "lapsed"] {
            let broker = Broker::new();
            let recorded = Arc::new(Recorded::default());
            broker.announce_to(recorded.clone());
            let waiter = broker.clone();
            let end = ending.to_string();
            let request = std::thread::spawn(move || waiter.request_until(pending("s_resolved", "c1"),
                (end == "lapsed").then(|| Instant::now() + Duration::from_millis(500))));
            assert!(broker.wait_until_pending("s_resolved", Duration::from_secs(5)));
            let question_id = broker.outstanding("s_resolved")[0].call_id.clone();
            if ending == "decided" { broker.decide("s_resolved", &broker.question_for_call("s_resolved", "c1"), Answer::Once, "owner").unwrap(); }
            if ending == "withdrawn" { assert!(broker.withdraw_the_question("s_resolved", &broker.question_for_call("s_resolved", "c1"), "closed by operator")); }
            request.join().unwrap();
            let frames = recorded.frames.lock().unwrap();
            let resolved = frames.iter().filter(|frame| matches!(frame, ServerMessage::PermResolved { session_id, call_id, .. } if session_id == "s_resolved" && call_id == &question_id)).count();
            if resolved != 1 { missing.push((ending, resolved)); }
            let source = frames.iter().find(|frame| matches!(frame, ServerMessage::PermResolved { .. })).unwrap().to_json()["settled_by"].as_str().unwrap().to_string();
            assert!(!source.is_empty() && if ending == "decided" { !source.starts_with("Resolute:") } else { source.starts_with("Resolute:") }, "{source}");
        }
        assert!(missing.is_empty(), "the clients were not told exactly once that these questions ended: {missing:?}");
    }

    #[test]
    fn a_question_from_an_earlier_broker_cannot_answer_a_repeated_model_call() {
        let first_broker = Broker::new();
        let waiter = first_broker.clone();
        let first = std::thread::spawn(move || {
            let mut call = pending("s_restart", "call_1");
            call.whole = "mkdir /tmp/old".into();
            waiter.request(call)
        });
        assert!(first_broker.wait_until_pending("s_restart", Duration::from_secs(5)));
        let old_id = first_broker.outstanding("s_restart")[0].call_id.clone();
        first_broker.cancel("s_restart", "daemon stopping");
        assert!(matches!(first.join().unwrap(), Outcome::Canceled { .. }));
        let broker = Broker::new();
        let waiter = broker.clone();
        let second = std::thread::spawn(move || {
            let mut call = pending("s_restart", "call_1");
            call.whole = "mkdir /tmp/new".into();
            waiter.request(call)
        });
        assert!(broker.wait_until_pending("s_restart", Duration::from_secs(5)));
        let current = broker.outstanding("s_restart")[0].clone();
        let stale = broker.decide("s_restart", &old_id, Answer::Once, "operator");
        let raw = broker.decide("s_restart", "call_1", Answer::Once, "operator");
        let different = old_id != current.call_id;
        if stale.is_err() && raw.is_err() {
            broker.decide("s_restart", &current.call_id, Answer::Once, "operator").unwrap();
        }
        let outcome = second.join().unwrap();
        assert!(different, "a new daemon reused the earlier question identity");
        assert!(stale.is_err(), "the old question approved a different command");
        assert!(raw.is_err(), "the model call id was accepted as a question identity");
        assert_eq!(current.whole, "mkdir /tmp/new");
        assert!(matches!(outcome, Outcome::Decided { answer: Answer::Once, .. }));
    }

    #[test]
    fn a_reused_call_id_is_a_new_question_and_rejects_the_old_answer() {
        let broker = Broker::new();
        let waiter = broker.clone();
        let first = std::thread::spawn(move || waiter.request(pending("s_reused", "c1")));
        assert!(broker.wait_until_pending("s_reused", Duration::from_secs(5)));
        let first_id = broker.outstanding("s_reused")[0].call_id.clone();
        broker.decide("s_reused", &first_id, Answer::Once, "owner").unwrap();
        first.join().unwrap();
        let waiter = broker.clone();
        let second = std::thread::spawn(move || waiter.request(pending("s_reused", "c1")));
        assert!(broker.wait_until_pending("s_reused", Duration::from_secs(5)));
        let second_id = broker.outstanding("s_reused")[0].call_id.clone();
        let stale = broker.decide("s_reused", &first_id, Answer::Deny, "late client");
        if stale.is_err() { broker.decide("s_reused", &second_id, Answer::Once, "owner").unwrap(); }
        let outcome = second.join().unwrap();
        assert!(stale.is_err(), "the earlier question's answer decided the later question");
        assert_ne!(first_id, second_id, "the client cannot distinguish the questions");
        assert!(matches!(outcome, Outcome::Decided { answer: Answer::Once, .. }));
    }

    #[test]
    fn the_call_id_the_log_names_finds_the_question_asked_again_about_that_call() {
        let broker = Broker::new();
        broker.request_until(pending("s_logged", "c1"), Some(Instant::now()));
        let waiter = broker.clone();
        let again = std::thread::spawn(move || waiter.request(pending("s_logged", "c1")));
        assert!(broker.wait_until_pending("s_logged", Duration::from_secs(5)));
        let asked = broker.outstanding("s_logged")[0].call_id.clone();
        assert_ne!(asked, "c1", "the control failed: the second question kept the call's own id");
        assert!(asked_again_about(&asked, "c1"), "the call id the log names does not find the question asked again about it: {asked}");
        assert!(!asked_again_about(&asked, "c"), "a shorter call id matched a longer one's question: {asked}");
        assert!(!asked_again_about("c1", "c1") && !asked_again_about("c10:question:x", "c1"));
        broker.decide("s_logged", &asked, Answer::Once, "owner").unwrap();
        again.join().unwrap();
    }

    #[test]
    fn a_lapsed_call_id_does_not_mark_a_later_question_lapsed() {
        let broker = Broker::new();
        #[derive(Default)]
        struct Question(Mutex<Option<String>>);
        impl Announce for Question {
            fn raised(&self, _: &str, message: &ServerMessage, _: Option<Instant>) {
                if let ServerMessage::PermRequest { call_id, .. } = message {
                    *self.0.lock().unwrap() = Some(call_id.clone());
                }
            }
        }
        let captured = Arc::new(Question::default());
        broker.announce_to(captured.clone());
        broker.request_until(pending("s_reused", "c1"), Some(Instant::now()));
        let first_id = captured.0.lock().unwrap().clone().unwrap();
        assert!(broker.lapsed_unanswered("s_reused", &first_id));
        let waiter = broker.clone();
        let later = std::thread::spawn(move || waiter.request(pending("s_reused", "c1")));
        assert!(broker.wait_until_pending("s_reused", Duration::from_secs(5)));
        let later_id = broker.outstanding("s_reused")[0].call_id.clone();
        let stale = broker.lapsed_unanswered("s_reused", &later_id);
        broker.decide("s_reused", &later_id, Answer::Once, "owner").unwrap();
        later.join().unwrap();
        assert!(!stale, "the earlier timeout was attributed to the later question");
    }

    #[test]
    fn high_security_questions_need_an_ordinary_answer_and_no_device_question_grants_the_session() {
        let broker = Broker::new();
        let mut waiting = Vec::new();
        for (call, kind) in [("c_safety", "safety"), ("c_appliance", "appliance"), ("c_single", "single")] {
            let waiter = broker.clone();
            let mut asked = pending("s_tier", call);
            asked.kind = kind.into();
            waiting.push((call, std::thread::spawn(move || waiter.request(asked))));
        }
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while broker.outstanding("s_tier").len() < 3 && std::time::Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(broker.question_kind_of("s_tier", &broker.question_for_call("s_tier", "c_safety")).as_deref(), Some("safety"));
        assert_eq!(broker.decide("s_tier", &broker.question_for_call("s_tier", "c_safety"), Answer::Session, "owner"), Ok(()), "high-security devices need an ordinary one-call answer");
        assert_eq!(broker.decide("s_tier", &broker.question_for_call("s_tier", "c_appliance"), Answer::Session, "owner"), Ok(()), "an appliance question needs more than one tap");
        assert_eq!(broker.decide("s_tier", &broker.question_for_call("s_tier", "c_single"), Answer::Session, "owner"), Ok(()));
        for (call, asked) in waiting {
            let expected = if call == "c_single" { Answer::Session } else { Answer::Once };
            assert!(
                matches!(asked.join().unwrap(), Outcome::Decided { answer, .. } if answer == expected),
                "{call} was not decided {}", expected.as_str()
            );
        }
    }

    #[test]
    fn a_question_nobody_answers_lapses_when_its_window_runs_out() {
        let broker = Broker::new();
        let waiter = broker.clone();
        let started = std::time::Instant::now();
        let asked = std::thread::spawn(move || {
            waiter.request_until(pending("s_1", "c1"), Some(std::time::Instant::now() + Duration::from_millis(300)))
        });
        assert!(broker.wait_until_pending("s_1", Duration::from_secs(5)), "control: the question was never raised");
        let outcome = asked.join().unwrap();
        assert!(started.elapsed() < Duration::from_secs(5), "the question outlived the turn by {:?}", started.elapsed());
        assert!(
            matches!(&outcome, Outcome::Canceled { reason } if reason == THE_QUESTION_WINDOW_LAPSED),
            "an unanswered question was not ended for the turn's time"
        );
        assert!(broker.outstanding("s_1").is_empty(), "the lapsed question is still shown as waiting");
    }

    #[test]
    fn control_a_question_answered_before_the_turn_time_runs_out_is_decided() {
        let broker = Broker::new();
        let waiter = broker.clone();
        let asked = std::thread::spawn(move || {
            waiter.request_until(pending("s_1", "c1"), Some(std::time::Instant::now() + Duration::from_secs(30)))
        });
        assert!(broker.wait_until_pending("s_1", Duration::from_secs(5)));
        broker.decide("s_1", &broker.question_for_call("s_1", "c1"), Answer::Once, "owner").unwrap();
        assert!(matches!(asked.join().unwrap(), Outcome::Decided { answer: Answer::Once, .. }));
    }

    #[test]
    fn withdrawing_one_call_leaves_it_unanswered_and_the_next_one_askable() {
        let broker = Broker::new();
        let waiter = broker.clone();
        let first = std::thread::spawn(move || waiter.request(pending("s_1", "c1")));
        assert!(broker.wait_until_pending("s_1", Duration::from_secs(5)));
        let first_id = broker.outstanding("s_1")[0].call_id.clone();
        assert!(broker.withdraw_the_question("s_1", &first_id, "nobody answered on the platform"));
        assert!(matches!(first.join().unwrap(), Outcome::Canceled { .. }));
        assert!(!broker.withdraw_the_question("s_1", &first_id, "again"), "a call no longer open was withdrawn");

        let waiter = broker.clone();
        let second = std::thread::spawn(move || waiter.request(pending("s_1", "c2")));
        assert!(broker.wait_until_pending("s_1", Duration::from_secs(5)), "the session was refused from then on");
        broker.decide("s_1", &broker.question_for_call("s_1", "c2"), Answer::Deny, "owner").unwrap();
        assert!(matches!(second.join().unwrap(), Outcome::Decided { answer: Answer::Deny, .. }));
    }

    #[test]
    fn a_request_with_nobody_attached_waits_and_does_not_decide_itself() {
        let broker = Broker::new();
        let waiter = broker.clone();
        let handle = std::thread::spawn(move || waiter.request(pending("s_1", "c1")));

        assert!(
            broker.wait_until_pending("s_1", Duration::from_secs(5)),
            "the request never registered"
        );
        std::thread::sleep(Duration::from_millis(500));
        assert!(broker.is_waiting("s_1"), "the request resolved itself");
        assert!(!handle.is_finished(), "the wait ended with nobody attached");

        broker.decide("s_1", &broker.question_for_call("s_1", "c1"), Answer::Once, "owner").unwrap();
        let outcome = handle.join().unwrap();
        assert_eq!(
            outcome,
            Outcome::Decided {
                answer: Answer::Once,
                operator: "owner".into(),
                reason: None,
            }
        );
        assert!(
            !broker.is_waiting("s_1"),
            "the request stayed pending after a decision"
        );
    }

    #[test]
    fn a_decision_from_a_second_cli_releases_the_wait() {
        let broker = Broker::new();
        let waiter = broker.clone();
        let handle = std::thread::spawn(move || waiter.request(pending("s_2", "c9")));
        assert!(broker.wait_until_pending("s_2", Duration::from_secs(5)));

        assert!(broker.is_waiting("s_2"));
        broker
            .decide("s_2", &broker.question_for_call("s_2", "c9"), Answer::Session, "operator")
            .unwrap();
        let Outcome::Decided { answer, .. } = handle.join().unwrap() else {
            panic!("the wait was canceled, not decided");
        };
        assert_eq!(answer, Answer::Session);
    }

    #[test]
    fn a_folder_answer_is_kept_only_where_the_question_offered_a_folder() {
        for (folder, sent, kept) in [
            ("write:./src/*", Answer::Folder, Answer::Folder),
            ("", Answer::Folder, Answer::Session),
            ("write:./src/*", Answer::Session, Answer::Session),
        ] {
            let broker = Broker::new();
            let waiter = broker.clone();
            let mut asked = pending("s_folder", "c1");
            asked.grant_scope = "write:./src/a.txt".into();
            asked.folder_scope = folder.into();
            let handle = std::thread::spawn(move || waiter.request(asked));
            assert!(broker.wait_until_pending("s_folder", Duration::from_secs(5)));
            broker.decide("s_folder", &broker.question_for_call("s_folder", "c1"), sent, "operator").unwrap();
            let Outcome::Decided { answer, .. } = handle.join().unwrap() else {
                panic!("the wait was canceled, not decided");
            };
            assert_eq!(answer, kept, "folder scope {folder:?}, answered {sent:?}");
        }
    }

    #[test]
    fn the_first_decision_wins_and_the_second_is_refused() {
        let broker = Broker::new();
        let waiter = broker.clone();
        let handle = std::thread::spawn(move || waiter.request(pending("s_3", "c1")));
        assert!(broker.wait_until_pending("s_3", Duration::from_secs(5)));

        let question_id = broker.outstanding("s_3")[0].call_id.clone();
        broker.decide("s_3", &question_id, Answer::Deny, "first").unwrap();
        let outcome = handle.join().unwrap();
        assert_eq!(
            outcome,
            Outcome::Decided {
                answer: Answer::Deny,
                operator: "first".into(),
                reason: None,
            }
        );
        let err = broker
            .decide("s_3", &question_id, Answer::Once, "second")
            .unwrap_err();
        assert!(err.contains("no permission question waiting") && !err.contains(":question:"), "{err}");
    }

    #[test]
    fn a_permission_raised_after_the_kill_does_not_wait_for_an_answer() {
        let broker = Broker::new();

        let control = broker.clone();
        let waiting = std::thread::spawn(move || control.request(pending("s_5", "c0")));
        assert!(
            broker.wait_until_pending("s_5", Duration::from_secs(5)),
            "the control failed: a request before any cancel did not become pending, \
             so the refusal below says nothing"
        );
        broker.cancel("s_5", "session killed");
        match waiting.join().unwrap() {
            Outcome::Canceled { .. } => {}
            other => panic!("the pending ask was not canceled: {other:?}"),
        }

        let answered = std::sync::Arc::new(std::sync::Mutex::new(None));
        let into = std::sync::Arc::clone(&answered);
        let late = broker.clone();
        let raised = std::thread::spawn(move || {
            *into.lock().unwrap() = Some(late.request(pending("s_5", "c1")));
        });
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !raised.is_finished() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            raised.is_finished(),
            "a permission raised AFTER the session was killed is still waiting for an \
             answer nobody will give. The kill then waits for a session end the ask \
             blocks, and every watcher is shown an answerable prompt for a session \
             the daemon has already called killed"
        );
        raised.join().unwrap();
        match answered.lock().unwrap().take() {
            Some(Outcome::Canceled { reason }) => assert_eq!(reason, "session killed"),
            other => panic!("the late ask was not refused as canceled: {other:?}"),
        }

        let neighbor = broker.clone();
        let other = std::thread::spawn(move || neighbor.request(pending("s_6", "c0")));
        assert!(
            broker.wait_until_pending("s_6", Duration::from_secs(5)),
            "killing one session stopped a DIFFERENT session raising a permission, so \
             the refusal is not scoped to the session it belongs to"
        );
        broker.cancel("s_6", "done");
        other.join().unwrap();
    }

    #[test]
    fn a_canceled_wait_is_not_recorded_as_a_denial() {
        let broker = Broker::new();
        let waiter = broker.clone();
        let handle = std::thread::spawn(move || waiter.request(pending("s_4", "c1")));
        assert!(broker.wait_until_pending("s_4", Duration::from_secs(5)));

        broker.cancel("s_4", "session killed");
        let outcome = handle.join().unwrap();
        match outcome {
            Outcome::Canceled { reason } => assert_eq!(reason, "session killed"),
            other => panic!("a kill was turned into a decision: {other:?}"),
        }
    }

    #[test]
    fn a_client_attaching_late_is_handed_the_outstanding_request() {
        let broker = Broker::new();
        let waiter = broker.clone();
        let handle = std::thread::spawn(move || waiter.request(pending("s_5", "c7")));
        assert!(broker.wait_until_pending("s_5", Duration::from_secs(5)));

        let outstanding = broker.outstanding("s_5");
        assert_eq!(outstanding.len(), 1);
        assert!(asked_again_about(&outstanding[0].call_id, "c7"));
        assert_eq!(outstanding[0].tool, "Bash");
        let super::ServerMessage::PermRequest { summary, .. } = outstanding[0].to_message() else {
            panic!("wrong message");
        };
        assert_eq!(summary, "rm -rf build/");

        broker
            .decide("s_5", &broker.question_for_call("s_5", "c7"), Answer::Deny, "operator")
            .unwrap();
        handle.join().unwrap();
    }

    #[test]
    fn a_waiver_is_answered_by_the_tool_name_typed_back() {
        let broker = Broker::new();
        let waiter = broker.clone();
        let handle = std::thread::spawn(move || {
            waiter.request(Pending {
                kind: crate::cli::ui::permission::WAIVER_KIND.into(),
                heading: String::new(),
                ..pending("s_w", "c1")
            })
        });
        assert!(broker.wait_until_pending("s_w", Duration::from_secs(5)));

        let without = broker
            .decide("s_w", &broker.question_for_call("s_w", "c1"), Answer::Once, "operator")
            .expect_err("the syscall filter was lifted for the session with nothing typed");
        assert!(without.contains("Type Bash"), "the refusal does not say what to type: {without}");
        broker
            .decide_with_phrase("s_w", &broker.question_for_call("s_w", "c1"), Answer::Once, "operator", Some("yes"))
            .expect_err("a yes was taken for the tool's name");
        broker
            .decide_with_phrase("s_w", &broker.question_for_call("s_w", "c1"), Answer::Once, "operator", Some(" bash "))
            .expect("the tool's name, typed back, did not lift the filter");
        handle.join().unwrap();
    }

    #[test]
    fn a_destructive_request_requires_a_verified_user_password_and_never_a_phrase() {
        let broker = Broker::new();
        let waiter = broker.clone();
        let handle = std::thread::spawn(move || {
            waiter.request(Pending { needs_user_password: true,
                kind: "single".into(),
                heading: String::new(),
                confirm: true,
                ..pending("s_c", "c1")
            })
        });
        assert!(broker.wait_until_pending("s_c", Duration::from_secs(5)));

        let without = broker
            .decide("s_c", &broker.question_for_call("s_c", "c1"), Answer::Once, "operator")
            .expect_err("a command that cannot be undone was allowed with nothing typed");
        assert!(
            without.contains("re-enter the user password"),
            "the refusal does not say what to type: {without}"
        );

        let wrong = broker
            .decide_with_phrase("s_c", &broker.question_for_call("s_c", "c1"), Answer::Once, "operator", Some("yes"))
            .expect_err("any word at all was taken for the phrase");
        assert!(wrong.contains("re-enter the user password"));

        let standing = broker
            .decide_with_phrase("s_c", &broker.question_for_call("s_c", "c1"),
                Answer::Session,
                "operator",
                Some(crate::sandbox::catastrophic::CONFIRM_PHRASE),
            )
            .expect_err("a command that cannot be undone was granted for a whole session");
        assert!(standing.contains("once or not at all"), "{standing}");

        broker.decide_with_phrase("s_c", &broker.question_for_call("s_c", "c1"), Answer::Once, "operator", Some(crate::sandbox::catastrophic::CONFIRM_PHRASE))
            .expect_err("the old phrase bypassed user-password verification");
        broker.decide_credentialed("s_c", &broker.question_for_call("s_c", "c1"), Answer::Once, "operator", None, None, true)
            .expect("a verified user password did not approve the one command");
        assert!(matches!(
            handle.join().unwrap(),
            Outcome::Decided {
                answer: Answer::Once,
                ..
            }
        ));
    }

    #[test]
    fn an_ordinary_request_takes_an_answer_with_nothing_typed() {
        let broker = Broker::new();
        let waiter = broker.clone();
        let handle = std::thread::spawn(move || waiter.request(pending("s_o", "c1")));
        assert!(broker.wait_until_pending("s_o", Duration::from_secs(5)));
        broker
            .decide("s_o", &broker.question_for_call("s_o", "c1"), Answer::Session, "operator")
            .expect("an ordinary request refused an ordinary answer");
        assert!(matches!(
            handle.join().unwrap(),
            Outcome::Decided {
                answer: Answer::Session,
                ..
            }
        ));
    }

    #[test]
    fn always_answers_require_one_explicit_folder_scope() {
        for (scope, allowed) in [("evidence:/outside/shared/**", true), ("write:/outside/shared/**", true), ("evidence:/outside/file", false), ("bash_command:cargo test", false), ("write:**", false), ("", false)] {
            let broker = Broker::new();
            let waiter = broker.clone();
            let mut question = pending("s_folder", "c_folder");
            question.kind = "single".into();
            question.grant_scope = scope.into();
            question.folder_scope = scope.into();
            let handle = std::thread::spawn(move || waiter.request(question));
            assert!(broker.wait_until_pending("s_folder", Duration::from_secs(5)));
            let id = broker.question_for_call("s_folder", "c_folder");
            let result = broker.decide("s_folder", &id, Answer::Always, "operator");
            assert_eq!(result.is_ok(), allowed, "{scope}: {result:?}");
            if !allowed { broker.decide("s_folder", &id, Answer::Deny, "operator").unwrap(); }
            assert!(matches!(handle.join().unwrap(), Outcome::Decided { answer, .. } if answer == if allowed { Answer::Always } else { Answer::Deny }));
        }
    }

    #[test]
    fn requests_are_kept_apart_by_session() {
        let broker = Broker::new();
        let a = broker.clone();
        let b = broker.clone();
        let one = std::thread::spawn(move || a.request(pending("s_a", "c1")));
        let two = std::thread::spawn(move || b.request(pending("s_b", "c1")));
        assert!(broker.wait_until_pending("s_a", Duration::from_secs(5)));
        assert!(broker.wait_until_pending("s_b", Duration::from_secs(5)));
        assert!(broker.is_waiting("s_a") && broker.is_waiting("s_b"));

        broker
            .decide("s_a", &broker.question_for_call("s_a", "c1"), Answer::Once, "operator")
            .unwrap();
        one.join().unwrap();
        assert!(broker.is_waiting("s_b"), "deciding s_a released s_b");
        assert!(!broker.is_waiting("s_a"), "s_a was decided");

        broker.cancel("s_b", "shutdown");
        two.join().unwrap();
    }

    #[test]
    fn deciding_a_call_nobody_asked_about_is_an_error() {
        let broker = Broker::new();
        let err = broker
            .decide("s_none", &broker.question_for_call("s_none", "c1"), Answer::Once, "operator")
            .unwrap_err();
        assert!(err.contains("no permission question waiting") && !err.contains(":question:"), "{err}");
    }
}
