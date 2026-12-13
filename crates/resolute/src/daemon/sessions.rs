use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetachedSession {
    pub id: String,
    pub reason: DetachReason,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DetachReason {
    Shutdown,
    CrashRecovery,
}

impl DetachReason {
    pub fn as_str(self) -> &'static str {
        match self {
            DetachReason::Shutdown => "shutdown",
            DetachReason::CrashRecovery => "crash recovery",
        }
    }
}

pub trait SessionSupervisor: Send + Sync {
    fn active_count(&self) -> usize;

    fn working_count(&self) -> usize {
        self.active_count()
    }

    fn detached_count(&self) -> usize;

    fn notify_shutdown(&self);

    fn detach_remaining(&self) -> Vec<DetachedSession>;

    fn recover_crashed(&self) -> Vec<DetachedSession>;
}

#[derive(Debug, Default)]
pub struct NoSessions {
    detached: AtomicUsize,
}

impl NoSessions {
    pub fn new() -> Arc<Self> {
        Arc::new(NoSessions::default())
    }
}

impl SessionSupervisor for NoSessions {
    fn active_count(&self) -> usize {
        0
    }

    fn detached_count(&self) -> usize {
        self.detached.load(Ordering::SeqCst)
    }

    fn notify_shutdown(&self) {}

    fn detach_remaining(&self) -> Vec<DetachedSession> {
        Vec::new()
    }

    fn recover_crashed(&self) -> Vec<DetachedSession> {
        Vec::new()
    }
}

pub fn recovery_summary(recovered: &[DetachedSession]) -> Option<String> {
    if recovered.is_empty() {
        return None;
    }
    let ids: Vec<&str> = recovered.iter().map(|s| s.id.as_str()).collect();
    Some(format!(
        "{} session{} recovered from crash: {}. Run `resolute resume <id>` to continue.",
        recovered.len(),
        if recovered.len() == 1 { "" } else { "s" },
        ids.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_summary_when_nothing_was_recovered() {
        assert_eq!(recovery_summary(&[]), None);
    }

    #[test]
    fn summary_names_every_session() {
        let recovered = vec![
            DetachedSession {
                id: "s_9f2c".into(),
                reason: DetachReason::CrashRecovery,
            },
            DetachedSession {
                id: "s_1a4b".into(),
                reason: DetachReason::CrashRecovery,
            },
        ];
        let summary = recovery_summary(&recovered).unwrap();
        assert!(summary.starts_with("2 sessions recovered from crash: s_9f2c, s_1a4b."));
        assert!(summary.contains("resolute resume <id>"));
    }

    #[test]
    fn singular_reads_correctly() {
        let recovered = vec![DetachedSession {
            id: "s_9f2c".into(),
            reason: DetachReason::CrashRecovery,
        }];
        assert!(
            recovery_summary(&recovered)
                .unwrap()
                .starts_with("1 session recovered")
        );
    }
}
