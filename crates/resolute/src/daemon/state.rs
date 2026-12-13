use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LifecycleState {
    Starting,
    Running,
    Draining,
    Detaching,
    Stopped,
}

impl LifecycleState {
    pub fn as_str(self) -> &'static str {
        match self {
            LifecycleState::Starting => "starting",
            LifecycleState::Running => "running",
            LifecycleState::Draining => "draining",
            LifecycleState::Detaching => "detaching",
            LifecycleState::Stopped => "stopped",
        }
    }

    fn code(self) -> u8 {
        match self {
            LifecycleState::Starting => 0,
            LifecycleState::Running => 1,
            LifecycleState::Draining => 2,
            LifecycleState::Detaching => 3,
            LifecycleState::Stopped => 4,
        }
    }

    fn from_code(code: u8) -> Self {
        match code {
            0 => LifecycleState::Starting,
            1 => LifecycleState::Running,
            2 => LifecycleState::Draining,
            3 => LifecycleState::Detaching,
            _ => LifecycleState::Stopped,
        }
    }

    pub fn can_advance_to(self, next: LifecycleState) -> bool {
        next.code() > self.code()
    }
}

impl fmt::Display for LifecycleState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Clone, Debug)]
pub struct Lifecycle {
    state: Arc<AtomicU8>,
}

impl Lifecycle {
    pub fn new() -> Self {
        Lifecycle {
            state: Arc::new(AtomicU8::new(LifecycleState::Starting.code())),
        }
    }

    pub fn running() -> Self {
        Lifecycle {
            state: Arc::new(AtomicU8::new(LifecycleState::Running.code())),
        }
    }

    pub fn get(&self) -> LifecycleState {
        LifecycleState::from_code(self.state.load(Ordering::SeqCst))
    }

    pub fn advance(&self, next: LifecycleState) -> Option<LifecycleState> {
        let mut current = self.state.load(Ordering::SeqCst);
        loop {
            let from = LifecycleState::from_code(current);
            if !from.can_advance_to(next) {
                return None;
            }
            match self.state.compare_exchange(
                current,
                next.code(),
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => return Some(from),
                Err(actual) => current = actual,
            }
        }
    }

    pub fn accepting(&self) -> bool {
        self.get() == LifecycleState::Running
    }
}

impl Default for Lifecycle {
    fn default() -> Self {
        Lifecycle::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_in_starting_and_is_not_accepting() {
        let l = Lifecycle::new();
        assert_eq!(l.get(), LifecycleState::Starting);
        assert!(!l.accepting());
    }

    #[test]
    fn advances_forward_only() {
        let l = Lifecycle::new();
        assert_eq!(
            l.advance(LifecycleState::Running),
            Some(LifecycleState::Starting)
        );
        assert!(l.accepting());
        assert_eq!(
            l.advance(LifecycleState::Draining),
            Some(LifecycleState::Running)
        );
        assert!(!l.accepting());

        assert_eq!(l.advance(LifecycleState::Running), None);
        assert_eq!(l.advance(LifecycleState::Draining), None);
        assert_eq!(l.get(), LifecycleState::Draining);
    }

    #[test]
    fn runs_the_whole_shutdown_sequence() {
        let l = Lifecycle::new();
        for next in [
            LifecycleState::Running,
            LifecycleState::Draining,
            LifecycleState::Detaching,
            LifecycleState::Stopped,
        ] {
            assert!(l.advance(next).is_some(), "should advance to {next}");
        }
        assert_eq!(l.get(), LifecycleState::Stopped);
    }
}
