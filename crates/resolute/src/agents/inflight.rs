use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

#[derive(Default)]
struct OpenSessions { total: u32, children: u32 }

fn table() -> &'static Mutex<HashMap<String, OpenSessions>> {
    static TABLE: OnceLock<Mutex<HashMap<String, OpenSessions>>> = OnceLock::new();
    TABLE.get_or_init(|| Mutex::new(HashMap::new()))
}

#[derive(Debug)]
pub struct Running {
    agent: String,
    home: Option<PathBuf>,
    reads_messages: bool,
}

pub fn session_opened(agent: &str) -> Running {
    let mut held = table()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    held.entry(agent.to_string()).or_default().total += 1;
    Running {
        agent: agent.to_string(),
        home: None,
        reads_messages: true,
    }
}

pub fn session_opened_under(home: &Path, agent: &str) -> Running {
    let mut running = session_opened(agent);
    *under_homes()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .entry(home.to_path_buf())
        .or_insert(0) += 1;
    running.home = Some(home.to_path_buf());
    running
}

type Holding = Box<dyn Fn() -> usize + Send + Sync>;

struct Daemon {
    ceiling: usize,
    holding: Holding,
}

fn under_homes() -> &'static Mutex<HashMap<PathBuf, usize>> {
    static UNDER: OnceLock<Mutex<HashMap<PathBuf, usize>>> = OnceLock::new();
    UNDER.get_or_init(|| Mutex::new(HashMap::new()))
}

fn daemons() -> &'static Mutex<HashMap<PathBuf, Daemon>> {
    static DAEMONS: OnceLock<Mutex<HashMap<PathBuf, Daemon>>> = OnceLock::new();
    DAEMONS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn agent_sessions_under(home: &Path) -> usize {
    under_homes()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(home)
        .copied()
        .unwrap_or(0)
}

pub fn daemon_holds(home: &Path, ceiling: usize, holding: Holding) {
    daemons()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(home.to_path_buf(), Daemon { ceiling, holding });
}

pub fn no_daemon_slot(home: &Path) -> Option<String> {
    let live = {
        let held = daemons().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let daemon = held.get(home)?;
        let live = (daemon.holding)() + agent_sessions_under(home);
        (live >= daemon.ceiling).then_some(live)
    }?;
    Some(daemon_full(home, live))
}

fn daemon_full(home: &Path, live: usize) -> String {
    format!(
        "this daemon is already running {live} sessions, which is its limit \
         (`daemon.max_concurrent_sessions`, or fewer when `daemon.total_memory_budget_mb` \
         divided by `daemon.session_memory_budget_mb` is smaller), and a session an agent \
         starts, for a platform message or anything else, counts toward it like any other{}",
        crate::daemon::registry::idle_places_under(home)
    )
}

pub struct Reserved {
    pub running: Running,
    pub open_before: u32,
    pub daemon_full: Option<String>,
}

pub fn reserve_under(home: &Path, agent: &str) -> Reserved {
    let full_at = {
        let held = daemons().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut under = under_homes().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let full_at = held.get(home).and_then(|daemon| {
            let live = (daemon.holding)() + under.get(home).copied().unwrap_or(0);
            (live >= daemon.ceiling).then_some(live)
        });
        *under.entry(home.to_path_buf()).or_insert(0) += 1;
        full_at
    };
    let open_before = {
        let mut held = table().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let open = held.entry(agent.to_string()).or_default();
        let before = open.total;
        open.total += 1;
        before
    };
    Reserved {
        running: Running { agent: agent.to_string(), home: Some(home.to_path_buf()), reads_messages: true },
        open_before,
        daemon_full: full_at.map(|live| daemon_full(home, live)),
    }
}

pub fn sessions_open(agent: &str) -> u32 {
    table()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(agent)
        .map(|open| open.total)
        .unwrap_or(0)
}

pub fn message_readers_open(agent: &str) -> u32 {
    table().lock().unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(agent).map(|open| open.total - open.children).unwrap_or(0)
}

impl Running {
    pub(crate) fn into_spawned_child(mut self) -> Self {
        let mut held = table().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        held.get_mut(&self.agent).expect("running session is counted").children += 1;
        self.reads_messages = false;
        self
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let mut held = table()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(open) = held.get_mut(&self.agent) {
            open.total -= 1;
            if !self.reads_messages { open.children -= 1; }
            if open.total == 0 { held.remove(&self.agent); }
        }
        drop(held);
        if let Some(home) = &self.home {
            let mut under = under_homes().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            match under.get_mut(home) {
                Some(1) | None => {
                    under.remove(home);
                }
                Some(open) => *open -= 1,
            }
            drop(under);
            let layout = crate::storage::Layout::at(home);
            std::thread::spawn(move || crate::cli::team_cmd::land_held_updates(&layout));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(tag: &str) -> String {
        format!("inflight-{tag}-{:?}", std::thread::current().id())
    }

    #[test]
    fn an_agent_with_nothing_running_counts_zero() {
        assert_eq!(sessions_open(&name("idle")), 0);
    }

    #[test]
    fn a_session_is_counted_while_it_runs_and_not_after() {
        let agent = name("one");
        {
            let _running = session_opened(&agent);
            assert_eq!(sessions_open(&agent), 1);
        }
        assert_eq!(sessions_open(&agent), 0);
    }

    #[test]
    fn concurrent_sessions_all_count() {
        let agent = name("several");
        let first = session_opened(&agent);
        let second = session_opened(&agent);
        let third = session_opened(&agent);
        assert_eq!(sessions_open(&agent), 3);
        drop(second);
        assert_eq!(sessions_open(&agent), 2);
        drop(first);
        drop(third);
        assert_eq!(sessions_open(&agent), 0);
    }

    #[test]
    fn one_agents_sessions_do_not_count_towards_another() {
        let busy = name("busy");
        let quiet = name("quiet");
        let _running = session_opened(&busy);
        assert_eq!(sessions_open(&busy), 1);
        assert_eq!(sessions_open(&quiet), 0);
    }

    #[test]
    fn a_session_that_panics_is_still_counted_out() {
        let agent = name("panic");
        let result = std::panic::catch_unwind({
            let agent = agent.clone();
            move || {
                let _running = session_opened(&agent);
                panic!("the session failed");
            }
        });
        assert!(result.is_err());
        assert_eq!(sessions_open(&agent), 0);
    }
}
