use crate::session::state::State;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionsQuery {
    pub all: bool,
    pub agent: Option<String>,
    pub limit: usize,
}

impl Default for SessionsQuery {
    fn default() -> SessionsQuery {
        SessionsQuery {
            all: false,
            agent: None,
            limit: DEFAULT_SESSIONS_LIMIT,
        }
    }
}

pub const DEFAULT_SESSIONS_LIMIT: usize = 20;

pub static SESSIONS_COLUMNS: &[&str] = &[
    "Session ID",
    "State",
    "Agent",
    "Model",
    "Turns",
    "Duration",
    "Last Activity",
    "Name",
];

pub fn listed(query: &SessionsQuery, state: State, agent: Option<&str>) -> bool {
    if !query.all && state.is_terminal() {
        return false;
    }
    match &query.agent {
        Some(wanted) => agent == Some(wanted.as_str()),
        None => true,
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LogQuery {
    pub raw: bool,
    pub context: bool,
    pub verbose: bool,
    pub relay: bool,
    pub tail: Option<usize>,
    pub from: Option<u64>,
    pub to: Option<u64>,
}

pub fn select<'a>(query: &LogQuery, seqs: &'a [u64]) -> Vec<&'a u64> {
    let mut out: Vec<&u64> = seqs
        .iter()
        .filter(|seq| query.from.is_none_or(|from| **seq >= from))
        .filter(|seq| query.to.is_none_or(|to| **seq <= to))
        .collect();
    if let Some(tail) = query.tail
        && out.len() > tail
    {
        out = out.split_off(out.len() - tail);
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApproveDecision {
    Yes,
    Always,
    No,
}

impl ApproveDecision {
    pub fn parse(raw: &str) -> Option<ApproveDecision> {
        Some(match raw {
            "yes" => ApproveDecision::Yes,
            "always" => ApproveDecision::Always,
            "no" => ApproveDecision::No,
            _ => return None,
        })
    }
}

pub fn approval_words(rest: &[&str]) -> Result<(Option<String>, Option<String>), String> {
    let mut call_id = None;
    let mut words: Vec<&str> = Vec::new();
    let mut given = rest.iter();
    while let Some(word) = given.next() {
        match *word {
            "--call" => match given.next() {
                Some(id) if !id.starts_with("--") => call_id = Some(id.to_string()),
                _ => return Err("`--call` needs the id of the call to answer.".to_string()),
            },
            flag if flag.starts_with("--") => {
                return Err(format!(
                    "`{flag}` is not a flag `resolute session approve` takes. It takes a \
                     reason in words and `--call <question_id>`."
                ));
            }
            said => words.push(said),
        }
    }
    let reason = words.join(" ");
    let reason = (!reason.trim().is_empty()).then(|| reason.trim().to_string());
    Ok((call_id, reason))
}

pub fn approve(id: &str, state: State) -> Result<(), String> {
    if state == State::WaitingPermission {
        Ok(())
    } else {
        Err(format!("Session {id} has no pending permission request."))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CleanQuery {
    pub older_than_secs: Option<u64>,
    pub state: Option<State>,
    pub dry_run: bool,
}

pub fn cleaned(query: &CleanQuery, state: State, age_secs: u64) -> bool {
    if !state.is_terminal() {
        return false;
    }
    if let Some(wanted) = query.state
        && wanted != state
    {
        return false;
    }
    match query.older_than_secs {
        Some(older_than) => age_secs >= older_than,
        None => true,
    }
}

pub const CLEAN_IS_OPERATOR_INITIATED: &str = "The daemon never auto-cleans sessions. `resolute sessions clean` is the only thing that \
     removes a session directory, and --dry-run shows what it would take first.";

#[cfg(test)]
mod tests {
    #[test]
    fn an_approval_takes_a_reason_in_words_and_a_call_by_flag() {
        assert_eq!(approval_words(&[]), Ok((None, None)));
        assert_eq!(
            approval_words(&["too", "risky"]),
            Ok((None, Some("too risky".to_string())))
        );
        assert_eq!(
            approval_words(&["--call", "c_7", "not", "on", "main"]),
            Ok((Some("c_7".to_string()), Some("not on main".to_string())))
        );
        assert_eq!(
            approval_words(&["fine", "--call", "c_2"]),
            Ok((Some("c_2".to_string()), Some("fine".to_string())))
        );
        assert!(approval_words(&["--call"]).is_err());
        assert!(approval_words(&["--force"]).is_err());
    }

    use super::*;

    #[test]
    fn the_listing_hides_finished_sessions_by_default() {
        let query = SessionsQuery::default();
        assert!(listed(&query, State::Running, None));
        assert!(!listed(&query, State::Completed, None));
        assert_eq!(query.limit, 20);
    }

    #[test]
    fn all_includes_the_finished_ones() {
        let query = SessionsQuery {
            all: true,
            ..SessionsQuery::default()
        };
        assert!(listed(&query, State::Completed, None));
        assert!(listed(&query, State::Killed, None));
    }

    #[test]
    fn filtering_by_agent_excludes_sessions_with_no_agent() {
        let query = SessionsQuery {
            agent: Some("scout".into()),
            ..SessionsQuery::default()
        };
        assert!(listed(&query, State::Running, Some("scout")));
        assert!(!listed(&query, State::Running, Some("writer")));
        assert!(!listed(&query, State::Running, None));
    }

    #[test]
    fn the_table_has_the_eight_columns() {
        assert_eq!(SESSIONS_COLUMNS.len(), 8);
        assert_eq!(SESSIONS_COLUMNS[0], "Session ID");
    }

    #[test]
    fn a_range_selects_the_events_inside_it() {
        let seqs: Vec<u64> = (1..=10).collect();
        let query = LogQuery {
            from: Some(3),
            to: Some(5),
            ..LogQuery::default()
        };
        assert_eq!(select(&query, &seqs), vec![&3, &4, &5]);
    }

    #[test]
    fn a_range_past_the_end_is_empty_and_not_an_error() {
        let seqs: Vec<u64> = (1..=50).collect();
        let query = LogQuery {
            from: Some(100),
            ..LogQuery::default()
        };
        assert!(select(&query, &seqs).is_empty());
    }

    #[test]
    fn tail_takes_the_last_n() {
        let seqs: Vec<u64> = (1..=10).collect();
        let query = LogQuery {
            tail: Some(3),
            ..LogQuery::default()
        };
        assert_eq!(select(&query, &seqs), vec![&8, &9, &10]);
    }

    #[test]
    fn tail_applies_after_the_range_not_before() {
        let seqs: Vec<u64> = (1..=10).collect();
        let query = LogQuery {
            from: Some(3),
            to: Some(8),
            tail: Some(2),
            ..LogQuery::default()
        };
        assert_eq!(select(&query, &seqs), vec![&7, &8]);
    }

    #[test]
    fn a_tail_larger_than_the_log_returns_the_whole_log() {
        let seqs: Vec<u64> = (1..=3).collect();
        let query = LogQuery {
            tail: Some(50),
            ..LogQuery::default()
        };
        assert_eq!(select(&query, &seqs).len(), 3);
    }

    #[test]
    fn the_three_decisions_parse() {
        assert_eq!(ApproveDecision::parse("yes"), Some(ApproveDecision::Yes));
        assert_eq!(
            ApproveDecision::parse("always"),
            Some(ApproveDecision::Always)
        );
        assert_eq!(ApproveDecision::parse("no"), Some(ApproveDecision::No));
        assert_eq!(ApproveDecision::parse("maybe"), None);
    }

    #[test]
    fn approving_a_session_with_nothing_pending_says_so() {
        assert!(approve("s_1", State::WaitingPermission).is_ok());
        assert_eq!(
            approve("s_9f2c", State::Running),
            Err("Session s_9f2c has no pending permission request.".into())
        );
    }

    #[test]
    fn clean_never_touches_a_live_session() {
        let query = CleanQuery::default();
        for state in [State::Running, State::Detached, State::WaitingPermission] {
            assert!(!cleaned(&query, state, u64::MAX), "{state:?}");
        }
    }

    #[test]
    fn clean_respects_the_age_and_the_state_filter() {
        let week = 7 * 86_400;
        let query = CleanQuery {
            older_than_secs: Some(week),
            state: Some(State::Failed),
            ..CleanQuery::default()
        };
        assert!(cleaned(&query, State::Failed, week));
        assert!(!cleaned(&query, State::Failed, week - 1), "too young");
        assert!(!cleaned(&query, State::Completed, week), "wrong state");
    }

    #[test]
    fn clean_with_no_age_takes_every_matching_terminal_session() {
        let query = CleanQuery::default();
        assert!(cleaned(&query, State::Completed, 0));
    }

    #[test]
    fn nothing_cleans_itself() {
        assert!(CLEAN_IS_OPERATOR_INITIATED.contains("never auto-cleans"));
        assert!(CLEAN_IS_OPERATOR_INITIATED.contains("--dry-run"));
    }
}
