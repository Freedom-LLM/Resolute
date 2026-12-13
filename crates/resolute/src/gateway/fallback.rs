use std::time::Duration;

use super::AdapterError;

pub const MAX_CONSECUTIVE_REFUSALS: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy {
    pub retries: u32,
    pub backoff: Option<Duration>,
    pub may_fall_back: bool,
}

impl Policy {
    const fn new(retries: u32, backoff: Option<Duration>, may_fall_back: bool) -> Policy {
        Policy {
            retries,
            backoff,
            may_fall_back,
        }
    }

    pub fn is_terminal(&self) -> bool {
        self.retries == 0 && !self.may_fall_back
    }
}

pub fn policy_for(error: &AdapterError) -> Policy {
    match error {
        AdapterError::TransientHttp { status, .. } => Policy::new(
            if *status == 529 { 1 } else { 3 },
            Some(Duration::from_secs(if *status == 529 { 2 } else { 10 })),
            true,
        ),
        AdapterError::RateLimitError { .. } => Policy::new(3, None, true),

        AdapterError::NetworkError(_) | AdapterError::ConnectionRefused(_) => {
            Policy::new(3, Some(Duration::from_secs(10)), true)
        }

        AdapterError::ModelOverloaded(_) => Policy::new(1, Some(Duration::from_secs(2)), true),

        AdapterError::ModelRefusal(_) => Policy::new(0, None, true),

        AdapterError::ModelNotFound(_) => Policy::new(0, None, true),
        AdapterError::PermissionDenied(_) => Policy::new(0, None, true),

        AdapterError::InvalidRequest(_) => Policy::new(0, None, false),
        AdapterError::ContextWindowExceeded(_) => Policy::new(0, None, true),
        AdapterError::AuthError(_) => Policy::new(0, None, false),
        AdapterError::ParseError(_) => Policy::new(0, None, false),

        AdapterError::BackendError(_) | AdapterError::BackendHttp { .. } | AdapterError::Unknown(_) => Policy::new(0, None, true),
    }
}

pub fn should_fail_fast(error: &AdapterError, retries_used: u32, reached_model: bool) -> bool {
    matches!(error, AdapterError::ConnectionRefused(_)) && retries_used == 0 && !reached_model
}

pub fn wrong_address_notice(model: &str, detail: &str) -> String {
    format!(
        "`{model}` refused the connection on the first attempt, and this session has never \
         reached it. Either its address is wrong or its server is not running, so Resolute did \
         not retry. Check the address with `resolute setup model` (on the page: the model's base \
         URL in Settings) and that the server is running, then send the message again. The \
         connection said: {detail}"
    )
}

pub fn backoff_for(error: &AdapterError, _attempt: u32) -> Duration {
    match error {
        AdapterError::RateLimitError {
            retry_after: Some(secs),
            ..
        }
        | AdapterError::TransientHttp {
            retry_after: Some(secs),
            ..
        } => Duration::from_secs(*secs as u64),
        AdapterError::RateLimitError { retry_after: None, .. } => Duration::from_secs(10),
        other => policy_for(other).backoff.unwrap_or(Duration::ZERO),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Refusal,
    Overloaded,
    NotFound,
    PermissionDenied,
    RateLimited,
    Network,
    BackendError,
    ContextWindow,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Reason::Refusal => "refusal",
            Reason::Overloaded => "overloaded",
            Reason::NotFound => "not_found",
            Reason::PermissionDenied => "permission_denied",
            Reason::RateLimited => "rate_limited",
            Reason::Network => "network",
            Reason::BackendError => "backend_error",
            Reason::ContextWindow => "context_window",
        }
    }

    pub fn of(error: &AdapterError) -> Option<Reason> {
        Some(match error {
            AdapterError::ModelRefusal(_) => Reason::Refusal,
            AdapterError::ModelOverloaded(_) => Reason::Overloaded,
            AdapterError::ModelNotFound(_) => Reason::NotFound,
            AdapterError::PermissionDenied(_) => Reason::PermissionDenied,
            AdapterError::RateLimitError { .. } => Reason::RateLimited,
            AdapterError::NetworkError(_) | AdapterError::ConnectionRefused(_) => Reason::Network,
            AdapterError::BackendError(_) | AdapterError::BackendHttp { .. } | AdapterError::Unknown(_) => Reason::BackendError,
            AdapterError::ContextWindowExceeded(_) => Reason::ContextWindow,
            AdapterError::TransientHttp { status: 529, .. } => Reason::Overloaded,
            AdapterError::TransientHttp { .. } => Reason::BackendError,
            AdapterError::InvalidRequest(_)
            | AdapterError::AuthError(_)
            | AdapterError::ParseError(_) => return None,
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ModeOverride {
    #[default]
    None,
    Disabled,
    Restrict(Vec<String>),
    Replace(Vec<String>),
}

impl ModeOverride {
    fn strictness(&self) -> u8 {
        match self {
            ModeOverride::None => 0,
            ModeOverride::Replace(_) => 1,
            ModeOverride::Restrict(_) => 2,
            ModeOverride::Disabled => 3,
        }
    }
}

pub fn compose<'a>(overrides: impl IntoIterator<Item = &'a ModeOverride>) -> ModeOverride {
    overrides
        .into_iter()
        .fold(ModeOverride::None, |winner, next| match (&winner, next) {
            (ModeOverride::Restrict(held), ModeOverride::Restrict(also)) => {
                ModeOverride::Restrict(held.iter().filter(|model| also.contains(model)).cloned().collect())
            }
            _ if next.strictness() > winner.strictness() => next.clone(),
            _ => winner,
        })
}

pub fn effective_chain(manifest_chain: &[String], mode: &ModeOverride) -> Vec<String> {
    match mode {
        ModeOverride::None => manifest_chain.to_vec(),
        ModeOverride::Disabled => Vec::new(),
        ModeOverride::Restrict(allowed) => manifest_chain
            .iter()
            .filter(|m| allowed.contains(m))
            .cloned()
            .collect(),
        ModeOverride::Replace(chain) => chain.clone(),
    }
}

pub fn fallback_notice(from: &str, reason: Reason, to: &str) -> String {
    if reason == Reason::RateLimited {
        return format!("Rate limit persisted on `{from}`. Falling back to `{to}`.");
    }
    format!(
        "Model fallback: `{from}` {}. Switching to `{to}`.",
        reason.as_str()
    )
}

pub const CHAIN_EXHAUSTED_NOTICE: &str =
    "All models in fallback chain failed. Session cannot continue.";

pub const REPEATED_REFUSAL_NOTICE: &str = "Multiple models refused. Prompt may be problematic.";

pub fn chain_exhausted_notice(
    primary: &str,
    fallbacks_tried: usize,
    last_error: &str,
    session_id: &str,
) -> String {
    format!(
        "{CHAIN_EXHAUSTED_NOTICE} `{primary}` and {fallbacks_tried} fallback \
         models attempted. Last error: `{last_error}`. Check `resolute log \
         {session_id}` for details."
    )
}

pub fn no_chain_error(model: &str, error: &str) -> String {
    format!(
        "The request to `{model}` failed and no fallback chain is configured, so \
         the turn stopped here.\nThe provider's own words were: {error}\n\
         `resolute models list` shows the ids this installation knows, and \
         `resolute setup model` configures another."
    )
}

pub fn repeated_refusal_notice(tried: &[String]) -> String {
    let models = tried
        .iter()
        .map(|m| format!("`{m}`"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "Multiple models refused this request. The prompt may be problematic. \
         Review and modify. Models tried: {models}."
    )
}

pub fn retry_notice(
    error: &AdapterError,
    model: &str,
    attempt: u32,
    after: Duration,
    limits: &crate::gateway::manifest::Fallback,
) -> String {
    let seconds = after.as_secs();
    let of = allowed_retries(&policy_for(error), limits);
    match error {
        AdapterError::RateLimitError { detail, .. } => format!(
            "Rate limited on `{model}`. Retrying in {seconds} seconds (attempt {attempt} of \
             {of}).{}",
            if detail.is_empty() { String::new() } else { format!(" Provider said: {detail}") }
        ),
        AdapterError::ModelOverloaded(_) => {
            format!("Model `{model}` overloaded. Retrying in {seconds} seconds.")
        }
        other => format!(
            "`{model}`: {other}. Retrying in {seconds} seconds (attempt {attempt} of {of})."
        ),
    }
}

pub fn auth_failure_notice(provider: &str, said: &str) -> String {
    format!(
        "Authentication failed for `{provider}`. Check API key.\n\
         The provider's own words were: {said}\n\
         Fallback chain not tried: this is a configuration issue."
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Retry { attempt: u32, after: Duration },
    FallBack { to: String, reason: Reason },
    ChainExhausted,
    SessionError { notice: String },
    StopOnRefusal,
}

#[derive(Clone, Debug, Default)]
pub struct Progress {
    pub retries_used: u32,
    pub chain_index: usize,
    pub consecutive_refusals: u32,
}

pub fn allowed_retries(policy: &Policy, limits: &crate::gateway::manifest::Fallback) -> u32 {
    if limits.retry_before_fallback {
        policy.retries.min(limits.max_retries)
    } else {
        0
    }
}

pub const LONGEST_WAIT_A_PROVIDER_MAY_ASK: Duration = Duration::from_secs(300);

pub fn a_wait_longer_than_resolute_holds(serving: &str, asked: Duration) -> String {
    format!(
        "`{serving}` asked for a wait of {}s before it is tried again, and Resolute waits at \
         most {}s on one provider's say-so when the turn has no deadline of its own. The turn \
         ended rather than sleep; send the message again later, or configure a fallback model \
         to move on to.",
        asked.as_secs(),
        LONGEST_WAIT_A_PROVIDER_MAY_ASK.as_secs()
    )
}

pub fn a_wait_longer_than_a_turn(serving: &str, asked: Duration, longest: Duration) -> String {
    format!(
        "`{serving}` asked for a wait of {}s before it is tried again, and Resolute does not \
         hold a turn that long: the longest wait is the model timeout, {}s \
         (`model_timeout_sec`). The turn ended rather than sleep; send the message again \
         later, or configure a fallback model to move on to.",
        asked.as_secs(),
        longest.as_secs()
    )
}

pub const WAIT_SLICE: Duration = Duration::from_millis(200);

pub fn wait_out(after: Duration, stopped: impl Fn() -> bool) -> bool {
    let until = std::time::Instant::now() + after;
    loop {
        if stopped() {
            return true;
        }
        let left = until.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return false;
        }
        std::thread::sleep(left.min(WAIT_SLICE));
    }
}

pub fn next_step(
    error: &AdapterError,
    serving: &str,
    chain: &[String],
    limits: &crate::gateway::manifest::Fallback,
    progress: &Progress,
    longest_wait: Option<Duration>,
) -> Step {
    let policy = policy_for(error);
    let retries = allowed_retries(&policy, limits);

    if retries == 0 && !policy.may_fall_back {
        return Step::SessionError {
            notice: match error {
                AdapterError::AuthError(said) => auth_failure_notice(serving, said),
                other => other.to_string(),
            },
        };
    }

    if progress.retries_used < retries {
        let attempt = progress.retries_used + 1;
        let after = backoff_for(error, attempt);
        let asked = matches!(
            error,
            AdapterError::RateLimitError { retry_after: Some(_), .. }
                | AdapterError::TransientHttp { retry_after: Some(_), .. }
        );
        let ceiling = longest_wait.unwrap_or(LONGEST_WAIT_A_PROVIDER_MAY_ASK);
        if !(asked && after > ceiling) {
            return Step::Retry { attempt, after };
        }
        if let (Some(next), Some(reason)) = (chain.get(progress.chain_index), Reason::of(error)) {
            return Step::FallBack { to: next.clone(), reason };
        }
        return Step::SessionError {
            notice: match longest_wait {
                Some(longest) => a_wait_longer_than_a_turn(serving, after, longest),
                None => a_wait_longer_than_resolute_holds(serving, after),
            },
        };
    }

    if matches!(error, AdapterError::ModelRefusal(_))
        && progress.consecutive_refusals >= MAX_CONSECUTIVE_REFUSALS
    {
        return Step::StopOnRefusal;
    }

    match chain.get(progress.chain_index) {
        Some(next) => Step::FallBack {
            to: next.clone(),
            reason: Reason::of(error).expect("a non-terminal error has a fallback reason"),
        },
        None => Step::ChainExhausted,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attempt {
    pub model: String,
    pub reason: Reason,
    pub http_status: Option<u16>,
    pub error: String,
}

impl Attempt {
    pub fn of(model: &str, error: &AdapterError) -> Option<Attempt> {
        Some(Attempt {
            model: model.to_string(),
            reason: Reason::of(error)?,
            http_status: error.http_status(),
            error: error.to_string(),
        })
    }
}

pub fn fallback_payload(
    from: &str,
    to: &str,
    reason: Reason,
    http_status: Option<u16>,
    retries_used: u32,
) -> serde_json::Map<String, serde_json::Value> {
    let mut payload = serde_json::Map::new();
    payload.insert("from_model".into(), from.into());
    payload.insert("to_model".into(), to.into());
    payload.insert("reason".into(), reason.as_str().into());
    if let Some(status) = http_status {
        payload.insert("http_status".into(), status.into());
    }
    if retries_used > 0 {
        payload.insert("retry_attempt".into(), retries_used.into());
    }
    payload
}

pub fn chain_exhausted_payload(
    primary: &str,
    attempted: &[Attempt],
) -> serde_json::Map<String, serde_json::Value> {
    let mut payload = serde_json::Map::new();
    payload.insert("primary_model".into(), primary.into());
    payload.insert(
        "attempted".into(),
        serde_json::Value::Array(
            attempted
                .iter()
                .map(|a| {
                    let mut entry = serde_json::Map::new();
                    entry.insert("model".into(), a.model.as_str().into());
                    entry.insert("reason".into(), a.reason.as_str().into());
                    if let Some(status) = a.http_status {
                        entry.insert("http_status".into(), status.into());
                    }
                    serde_json::Value::Object(entry)
                })
                .collect(),
        ),
    );
    payload.insert(
        "last_error".into(),
        attempted
            .last()
            .map(|a| a.error.as_str())
            .unwrap_or("no attempt was recorded")
            .into(),
    );
    payload
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_hour_asked_by_a_provider_is_not_waited_on_when_the_turn_has_no_deadline() {
        let limits = crate::gateway::manifest::Fallback::default();
        let asked_an_hour = AdapterError::RateLimitError { retry_after: Some(3600), detail: String::new() };
        let step = next_step(&asked_an_hour, "slow/model", &[], &limits, &Progress::default(), None);
        assert!(
            matches!(&step, Step::SessionError { notice } if notice.contains("300s")),
            "a provider's request to wait an hour was obeyed with no ceiling: {step:?}"
        );
        let asked_a_little = AdapterError::RateLimitError { retry_after: Some(5), detail: String::new() };
        assert!(
            matches!(next_step(&asked_a_little, "slow/model", &[], &limits, &Progress::default(), None), Step::Retry { .. }),
            "the control failed: a short asked wait was not honored"
        );
    }

    #[test]
    fn a_wait_the_provider_asks_for_longer_than_a_turn_is_not_a_retry() {
        let longest = Some(Duration::from_secs(60));
        let asked = AdapterError::RateLimitError { retry_after: Some(u32::MAX), detail: String::new() };
        match next_step(&asked, "test/model", &chain(), &declared(), &fresh(), longest) {
            Step::FallBack { to, .. } => assert_eq!(to, chain()[0]),
            other => panic!("a provider's Retry-After of {} seconds with a fallback model configured was {other:?}", u32::MAX),
        }
        match next_step(&asked, "test/model", &[], &declared(), &fresh(), longest) {
            Step::SessionError { notice } => {
                assert!(notice.contains("4294967295s") && notice.contains("60s") && notice.contains("model_timeout_sec"), "{notice}");
            }
            other => panic!("a provider's Retry-After of {} seconds held the turn: {other:?}", u32::MAX),
        }
        let brief = AdapterError::RateLimitError { retry_after: Some(45), detail: String::new() };
        assert!(
            matches!(next_step(&brief, "test/model", &chain(), &declared(), &fresh(), longest), Step::Retry { after, .. } if after == Duration::from_secs(45)),
            "the control failed: a wait shorter than a turn is not retried"
        );
        let short = Some(Duration::from_secs(1));
        for ours in [
            AdapterError::NetworkError(format!("{}x", crate::gateway::error::TIMED_OUT)),
            AdapterError::RateLimitError { retry_after: None, detail: String::new() },
        ] {
            assert!(
                matches!(next_step(&ours, "test/model", &[], &declared(), &fresh(), short), Step::Retry { .. }),
                "Resolute's own backoff after {ours:?} was taken for a wait the provider asked for, so a model with a 1s timeout was not retried"
            );
        }
    }

    #[test]
    fn a_wait_ends_as_soon_as_the_session_is_killed() {
        let killed = std::sync::atomic::AtomicBool::new(false);
        let started = std::time::Instant::now();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(300));
                killed.store(true, std::sync::atomic::Ordering::SeqCst);
            });
            assert!(wait_out(Duration::from_secs(60), || killed.load(std::sync::atomic::Ordering::SeqCst)), "a wait did not report the kill");
        });
        assert!(started.elapsed() < Duration::from_secs(2), "a killed session slept on for {:?}", started.elapsed());
        let control = std::time::Instant::now();
        assert!(!wait_out(Duration::from_millis(300), || false), "the control failed: a wait nobody stopped says it was stopped");
        assert!(control.elapsed() >= Duration::from_millis(300), "the control failed: the wait did not wait");
    }

    fn declared() -> crate::gateway::manifest::Fallback {
        crate::gateway::manifest::Fallback::default()
    }

    #[test]
    fn the_notice_counts_the_retries_the_operator_will_actually_get() {
        use crate::gateway::manifest::Fallback;

        let err = AdapterError::RateLimitError { retry_after: None, detail: String::new() };
        let capped = Fallback {
            max_retries: 1,
            ..declared()
        };
        let said = retry_notice(&err, "test/model", 1, Duration::from_secs(10), &capped);
        assert!(
            said.contains("attempt 1 of 1"),
            "the notice counts to the hard-coded policy, not to the number of retries \
             that will happen: {said}"
        );
        assert!(
            retry_notice(&err, "test/model", 1, Duration::from_secs(10), &declared())
                .contains("attempt 1 of 3"),
            "the default count is not the policy's own"
        );

        let other = AdapterError::NetworkError("down".into());
        assert!(
            retry_notice(&other, "test/model", 1, Duration::from_secs(1), &capped)
                .contains("attempt 1 of 1"),
            "the other wording carries the wrong count"
        );
    }

    #[test]
    fn the_manifests_retry_settings_decide_how_many_retries_happen() {
        use crate::gateway::manifest::Fallback;

        let err = AdapterError::RateLimitError { retry_after: None, detail: String::new() };
        assert_eq!(
            policy_for(&err).retries,
            3,
            "this error no longer retries, so the settings below prove nothing"
        );

        let capped = Fallback {
            max_retries: 1,
            ..declared()
        };
        assert_eq!(allowed_retries(&policy_for(&err), &capped), 1);
        let after_one = Progress {
            retries_used: 1,
            ..fresh()
        };
        assert!(
            matches!(
                next_step(&err, "test/model", &chain(), &capped, &after_one, None),
                Step::FallBack { .. }
            ),
            "`max_retries` was set to one and the second retry happened anyway"
        );
        assert!(matches!(
            next_step(&err, "test/model", &chain(), &declared(), &after_one, None),
            Step::Retry { .. }
        ));

        let straight_over = Fallback {
            retry_before_fallback: false,
            ..declared()
        };
        assert_eq!(allowed_retries(&policy_for(&err), &straight_over), 0);
        assert!(
            matches!(
                next_step(&err, "test/model", &chain(), &straight_over, &fresh(), None),
                Step::FallBack { .. }
            ),
            "`retry_before_fallback = false` retried before falling back"
        );

        let auth = AdapterError::AuthError("no key".into());
        assert!(
            matches!(
                next_step(&auth, "test/model", &chain(), &straight_over, &fresh(), None),
                Step::SessionError { .. }
            ),
            "turning retries off turned an unrecoverable error into a fallback"
        );

        let refusal = AdapterError::ModelRefusal("no".into());
        assert!(
            matches!(
                next_step(&refusal, "test/model", &chain(), &straight_over, &fresh(), None),
                Step::FallBack { .. }
            ),
            "an error that never retried anyway stopped falling back"
        );
    }

    fn chain() -> Vec<String> {
        vec!["z-ai/glm-5.1".to_string(), "z-ai/glm-5.0".to_string()]
    }

    fn fresh() -> Progress {
        Progress::default()
    }

    #[test]
    fn the_stricter_override_wins() {
        let disable = ModeOverride::Disabled;
        let restrict = ModeOverride::Restrict(chain());
        let replace = ModeOverride::Replace(chain());
        assert_eq!(compose([&disable, &replace]), ModeOverride::Disabled);
        assert_eq!(compose([&replace, &disable]), ModeOverride::Disabled);
        assert_eq!(compose([&restrict, &replace]), restrict);
        assert_eq!(compose([&replace, &restrict]), restrict);
    }

    #[test]
    fn two_modes_that_each_restrict_the_chain_allow_only_what_both_allow() {
        let a = ModeOverride::Restrict(vec!["x".to_string(), "y".to_string()]);
        let b = ModeOverride::Restrict(vec!["y".to_string(), "z".to_string()]);
        assert_eq!(compose([&a, &b]), ModeOverride::Restrict(vec!["y".to_string()]));
        assert_eq!(compose([&b, &a]), ModeOverride::Restrict(vec!["y".to_string()]));
    }

    #[test]
    fn a_mode_that_says_nothing_cannot_loosen_one_that_does() {
        let none = ModeOverride::None;
        let disable = ModeOverride::Disabled;
        assert_eq!(compose([&disable, &none, &none]), ModeOverride::Disabled);
    }

    #[test]
    fn no_active_modes_leaves_the_manifest_chain_alone() {
        assert_eq!(compose([]), ModeOverride::None);
        assert_eq!(
            effective_chain(&chain(), &compose([])),
            chain(),
            "a session with no mode must fall back on the manifest chain alone"
        );
    }

    #[test]
    fn two_restrictions_that_share_no_model_allow_none_whichever_comes_first() {
        let a = ModeOverride::Restrict(vec!["a".to_string()]);
        let b = ModeOverride::Restrict(vec!["b".to_string()]);
        assert_eq!(compose([&a, &b]), ModeOverride::Restrict(Vec::new()));
        assert_eq!(compose([&b, &a]), ModeOverride::Restrict(Vec::new()));
    }

    #[test]
    fn a_rate_limit_retries_three_times_then_falls_back() {
        let p = policy_for(&AdapterError::RateLimitError { retry_after: None, detail: String::new() });
        assert_eq!(p.retries, 3);
        assert!(p.may_fall_back);
    }

    #[test]
    fn a_rate_limit_honors_the_providers_retry_after_header() {
        let with_header = AdapterError::RateLimitError {
            retry_after: Some(45),
            detail: String::new(),
        };
        assert_eq!(backoff_for(&with_header, 1), Duration::from_secs(45));

        let without = AdapterError::RateLimitError { retry_after: None, detail: String::new() };
        assert_eq!(backoff_for(&without, 1), Duration::from_secs(10));
    }

    #[test]
    fn network_errors_retry_fast_and_briefly() {
        let p = policy_for(&AdapterError::NetworkError("refused".into()));
        assert_eq!(p.retries, 3);
        assert_eq!(p.backoff, Some(Duration::from_secs(10)));
        assert!(p.may_fall_back);
    }

    #[test]
    fn overload_gets_one_retry_not_three() {
        let p = policy_for(&AdapterError::ModelOverloaded("529".into()));
        assert_eq!(p.retries, 1);
        assert_eq!(p.backoff, Some(Duration::from_secs(2)));
        assert!(p.may_fall_back);
    }

    #[test]
    fn not_found_and_permission_denied_fall_back_immediately() {
        for err in [
            AdapterError::ModelNotFound("404".into()),
            AdapterError::PermissionDenied("403".into()),
        ] {
            let p = policy_for(&err);
            assert_eq!(p.retries, 0, "{err:?}");
            assert!(p.may_fall_back, "{err:?}");
        }
    }

    #[test]
    fn configuration_errors_neither_retry_nor_fall_back() {
        for err in [
            AdapterError::InvalidRequest("400".into()),
            AdapterError::AuthError("401".into()),
            AdapterError::ParseError("bad json".into()),
        ] {
            let p = policy_for(&err);
            assert!(p.is_terminal(), "{err:?}");
            assert_eq!(Reason::of(&err), None, "{err:?} has no fallback reason");
        }
    }

    #[test]
    fn retries_come_before_the_chain() {
        let err = AdapterError::NetworkError("refused".into());
        let mut progress = fresh();
        for expected in 1..=3 {
            match next_step(&err, "test/model", &chain(), &declared(), &progress, None) {
                Step::Retry { attempt, after } => {
                    assert_eq!(attempt, expected);
                    assert_eq!(after, Duration::from_secs(10));
                }
                other => panic!("expected Retry, got {other:?}"),
            }
            progress.retries_used += 1;
        }
        match next_step(&err, "test/model", &chain(), &declared(), &progress, None) {
            Step::FallBack { to, reason } => {
                assert_eq!(to, "z-ai/glm-5.1");
                assert_eq!(reason, Reason::Network);
            }
            other => panic!("expected FallBack, got {other:?}"),
        }
    }

    #[test]
    fn the_chain_is_walked_in_order_then_exhausts() {
        let err = AdapterError::ModelNotFound("404".into());
        let mut progress = fresh();

        for expected in ["z-ai/glm-5.1", "z-ai/glm-5.0"] {
            match next_step(&err, "test/model", &chain(), &declared(), &progress, None) {
                Step::FallBack { to, .. } => assert_eq!(to, expected),
                other => panic!("expected FallBack to {expected}, got {other:?}"),
            }
            progress.chain_index += 1;
        }
        assert_eq!(
            next_step(&err, "test/model", &chain(), &declared(), &progress, None),
            Step::ChainExhausted
        );
    }

    #[test]
    fn a_model_with_no_chain_exhausts_immediately() {
        let err = AdapterError::ModelNotFound("404".into());
        assert_eq!(
            next_step(&err, "test/model", &[], &declared(), &fresh(), None),
            Step::ChainExhausted
        );
    }

    #[test]
    fn two_consecutive_refusals_stop_the_chain_before_exhaustion() {
        let err = AdapterError::ModelRefusal("content".into());

        let first = Progress {
            consecutive_refusals: 1,
            ..fresh()
        };
        assert!(matches!(
            next_step(&err, "test/model", &chain(), &declared(), &first, None),
            Step::FallBack { .. }
        ));

        let second = Progress {
            consecutive_refusals: 2,
            chain_index: 1,
            ..fresh()
        };
        assert_eq!(
            next_step(&err, "test/model", &chain(), &declared(), &second, None),
            Step::StopOnRefusal
        );
    }

    #[test]
    fn a_configuration_error_ends_the_session_without_touching_the_chain() {
        let err = AdapterError::AuthError("401".into());
        match next_step(&err, "test/model", &chain(), &declared(), &fresh(), None) {
            Step::SessionError { notice } => {
                assert_eq!(notice, auth_failure_notice("test/model", "401"), "{notice}");
                assert!(notice.contains("Check API key"), "{notice}");
                assert!(notice.contains("401"), "{notice}");
                assert!(notice.contains("Fallback chain not tried"), "{notice}");
            }
            other => panic!("expected SessionError, got {other:?}"),
        }

        let parse = AdapterError::ParseError("bad json".into());
        match next_step(&parse, "test/model", &chain(), &declared(), &fresh(), None) {
            Step::SessionError { notice } => assert_eq!(notice, parse.to_string()),
            other => panic!("expected SessionError, got {other:?}"),
        }
    }

    #[test]
    fn without_a_mode_the_manifest_chain_applies() {
        assert_eq!(effective_chain(&chain(), &ModeOverride::None), chain());
    }

    #[test]
    fn a_mode_can_disable_fallback_entirely() {
        assert!(effective_chain(&chain(), &ModeOverride::Disabled).is_empty());
    }

    #[test]
    fn a_mode_can_restrict_the_chain_to_a_subset() {
        let restricted = effective_chain(
            &chain(),
            &ModeOverride::Restrict(vec!["z-ai/glm-5.0".to_string()]),
        );
        assert_eq!(restricted, vec!["z-ai/glm-5.0"]);
    }

    #[test]
    fn a_restriction_cannot_smuggle_in_a_model_the_manifest_never_listed() {
        let restricted = effective_chain(
            &chain(),
            &ModeOverride::Restrict(vec!["someone/else".to_string()]),
        );
        assert!(restricted.is_empty());
    }

    #[test]
    fn a_mode_can_replace_the_chain_outright() {
        let replaced = effective_chain(
            &chain(),
            &ModeOverride::Replace(vec!["safety/model".to_string()]),
        );
        assert_eq!(replaced, vec!["safety/model"]);
    }

    #[test]
    fn deactivating_a_mode_restores_the_manifest_chain() {
        let manifest = chain();
        let _ = effective_chain(&manifest, &ModeOverride::Disabled);
        assert_eq!(effective_chain(&manifest, &ModeOverride::None), manifest);
    }

    #[test]
    fn the_fallback_notice_names_both_models_and_the_reason() {
        assert_eq!(
            fallback_notice("z-ai/glm-5.2", Reason::Overloaded, "z-ai/glm-5.1"),
            "Model fallback: `z-ai/glm-5.2` overloaded. Switching to `z-ai/glm-5.1`."
        );
    }

    #[test]
    fn the_declared_notices_are_verbatim() {
        assert_eq!(
            CHAIN_EXHAUSTED_NOTICE,
            "All models in fallback chain failed. Session cannot continue."
        );
        assert_eq!(
            REPEATED_REFUSAL_NOTICE,
            "Multiple models refused. Prompt may be problematic."
        );
        assert_eq!(
            auth_failure_notice("openrouter", "401 Unauthorized: key disabled"),
            "Authentication failed for `openrouter`. Check API key.\n\
             The provider's own words were: 401 Unauthorized: key disabled\n\
             Fallback chain not tried: this is a configuration issue."
        );
    }

    #[test]
    fn every_fallback_reason_has_a_distinct_name() {
        let all = [
            Reason::Refusal,
            Reason::Overloaded,
            Reason::NotFound,
            Reason::PermissionDenied,
            Reason::RateLimited,
            Reason::Network,
            Reason::BackendError,
        ];
        let names: std::collections::BTreeSet<&str> = all.iter().map(|r| r.as_str()).collect();
        assert_eq!(names.len(), all.len());
    }

    #[test]
    fn the_four_declared_reasons_for_the_event_are_present() {
        for (err, reason) in [
            (AdapterError::ModelRefusal("x".into()), "refusal"),
            (AdapterError::ModelOverloaded("x".into()), "overloaded"),
            (AdapterError::ModelNotFound("x".into()), "not_found"),
            (
                AdapterError::PermissionDenied("x".into()),
                "permission_denied",
            ),
        ] {
            assert_eq!(Reason::of(&err).map(Reason::as_str), Some(reason));
        }
    }

    #[test]
    fn the_no_chain_error_says_what_happened_why_and_what_next() {
        let said = no_chain_error("acme/mini-3", "401 Unauthorized");
        assert!(said.contains("acme/mini-3"), "{said}");
        assert!(said.contains("no fallback chain is configured"), "{said}");
        assert!(said.contains("The provider's own words were: 401 Unauthorized"));
        assert!(
            said.contains("resolute models list"),
            "no next step: {said}"
        );
    }

    #[test]
    fn a_refused_first_attempt_to_a_never_reached_model_fails_fast_but_a_timeout_or_later_refusal_does_not()
     {
        let refused = AdapterError::ConnectionRefused("could not connect".into());
        let timed_out = AdapterError::NetworkError("timed out".into());
        assert!(
            should_fail_fast(&refused, 0, false),
            "a refusal on the first attempt of a session that never reached its model is a wrong              address, and must fail fast rather than wait out three retries"
        );
        assert!(
            !should_fail_fast(&timed_out, 0, false),
            "a timeout is not a refusal and a backend that is briefly unwell must keep the full              retry policy"
        );
        assert!(
            !should_fail_fast(&refused, 0, true),
            "a refusal on a session that has reached its model before is a backend that went              away, not a wrong address, and must keep the full retry policy"
        );
        assert!(
            !should_fail_fast(&refused, 1, false),
            "a refusal after a retry has already been spent must keep the full policy"
        );
        assert_eq!(
            refused.disposition(),
            crate::gateway::error::Disposition::RetryThenFallback,
            "when it does not fail fast, a refusal keeps the same disposition as any network error"
        );
        assert_eq!(
            policy_for(&refused).retries,
            policy_for(&timed_out).retries,
            "a refusal that does not fail fast retries as many times as a timeout"
        );
    }
}
