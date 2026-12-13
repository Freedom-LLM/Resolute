pub const TIMED_OUT: &str = "timed out: ";

const THE_ATTEMPT_RAN_PAST: &str = "the model attempt ran past its ";

pub fn the_attempt_ran_out(limit: std::time::Duration) -> AdapterError {
    AdapterError::NetworkError(format!(
        "{TIMED_OUT}{THE_ATTEMPT_RAN_PAST}{}s limit (`model_timeout_sec`, halved for a \
         retry), which counts the whole attempt, connecting and the full response; receiving \
         data does not extend it",
        limit.as_secs()
    ))
}

pub fn reading_response_body(error: reqwest::Error, limit: std::time::Duration) -> AdapterError {
    if error.is_timeout() {
        the_attempt_ran_out(limit)
    } else {
        AdapterError::NetworkError(format!("could not read the response body: {error}"))
    }
}

pub fn is_an_attempt_that_ran_out(error: &AdapterError) -> bool {
    matches!(error, AdapterError::NetworkError(said) if said.starts_with(&format!("{TIMED_OUT}{THE_ATTEMPT_RAN_PAST}")))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AdapterError {
    NetworkError(String),
    ConnectionRefused(String),
    AuthError(String),
    RateLimitError {
        retry_after: Option<u32>,
        detail: String,
    },
    ModelNotFound(String),
    ModelOverloaded(String),
    ModelRefusal(String),
    PermissionDenied(String),
    InvalidRequest(String),
    ContextWindowExceeded(String),
    ParseError(String),
    BackendError(String),
    BackendHttp {
        status: u16,
        detail: String,
    },
    Unknown(String),
    TransientHttp {
        status: u16,
        retry_after: Option<u32>,
        detail: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Disposition {
    Fallback,
    RetryThenFallback,
    NoFallback,
}

impl AdapterError {
    pub fn disposition(&self) -> Disposition {
        match self {
            AdapterError::ModelRefusal(_)
            | AdapterError::ModelNotFound(_)
            | AdapterError::PermissionDenied(_) => Disposition::Fallback,

            AdapterError::RateLimitError { .. }
            | AdapterError::TransientHttp { .. }
            | AdapterError::ModelOverloaded(_) => Disposition::RetryThenFallback,

            AdapterError::NetworkError(_) | AdapterError::ConnectionRefused(_) => {
                Disposition::RetryThenFallback
            }

            AdapterError::InvalidRequest(_)
            | AdapterError::ParseError(_)
            | AdapterError::AuthError(_) => Disposition::NoFallback,

            AdapterError::ContextWindowExceeded(_) => Disposition::Fallback,

            AdapterError::BackendError(_) | AdapterError::BackendHttp { .. } | AdapterError::Unknown(_) => Disposition::Fallback,
        }
    }

    pub fn may_fall_back(&self) -> bool {
        matches!(
            self.disposition(),
            Disposition::Fallback | Disposition::RetryThenFallback
        )
    }

    pub fn may_retry(&self) -> bool {
        self.disposition() == Disposition::RetryThenFallback
    }

    pub fn kind(&self) -> &'static str {
        match self {
            AdapterError::NetworkError(_) => "network_error",
            AdapterError::ConnectionRefused(_) => "connection_refused",
            AdapterError::AuthError(_) => "auth_error",
            AdapterError::RateLimitError { .. } => "rate_limit",
            AdapterError::ModelNotFound(_) => "model_not_found",
            AdapterError::ModelOverloaded(_) => "model_overloaded",
            AdapterError::ModelRefusal(_) => "model_refusal",
            AdapterError::PermissionDenied(_) => "permission_denied",
            AdapterError::InvalidRequest(_) => "invalid_request",
            AdapterError::ContextWindowExceeded(_) => "context_window_exceeded",
            AdapterError::ParseError(_) => "parse_error",
            AdapterError::BackendError(_) | AdapterError::BackendHttp { .. } => "backend_error",
            AdapterError::Unknown(_) => "unknown",
            AdapterError::TransientHttp { .. } => "transient_http",
        }
    }

    pub fn is_timeout(&self) -> bool {
        matches!(self, AdapterError::NetworkError(message) if message.starts_with(TIMED_OUT))
    }

    pub fn recoverable(&self) -> bool {
        self.may_retry() || self.may_fall_back()
    }

    pub fn http_status(&self) -> Option<u16> {
        Some(match self {
            AdapterError::TransientHttp { status, .. } | AdapterError::BackendHttp { status, .. } => *status,
            AdapterError::AuthError(_) => 401,
            AdapterError::PermissionDenied(_) => 403,
            AdapterError::ModelNotFound(_) => 404,
            AdapterError::RateLimitError { .. } => 429,
            AdapterError::InvalidRequest(_) => 400,
            AdapterError::ContextWindowExceeded(_) => 400,
            AdapterError::ModelOverloaded(_) => 529,
            AdapterError::NetworkError(_)
            | AdapterError::ConnectionRefused(_)
            | AdapterError::ModelRefusal(_)
            | AdapterError::ParseError(_)
            | AdapterError::BackendError(_)
            | AdapterError::Unknown(_) => return None,
        })
    }
}

pub fn is_connection_refused(err: &reqwest::Error) -> bool {
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(err);
    while let Some(cause) = source {
        if let Some(io) = cause.downcast_ref::<std::io::Error>()
            && io.kind() == std::io::ErrorKind::ConnectionRefused
        {
            return true;
        }
        source = cause.source();
    }
    false
}

impl std::fmt::Display for AdapterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AdapterError::NetworkError(m) => write!(f, "network error: {m}"),
            AdapterError::ConnectionRefused(m) => write!(f, "connection refused: {m}"),
            AdapterError::AuthError(m) => write!(f, "authentication failed: {m}"),
            AdapterError::RateLimitError { retry_after, detail } => {
                write!(f, "rate limited")?;
                if !detail.is_empty() {
                    write!(f, ": {detail}")?;
                }
                if let Some(seconds) = retry_after {
                    write!(f, "; retry after {seconds}s")?;
                }
                Ok(())
            }
            AdapterError::ModelNotFound(m) => write!(f, "model not found: {m}"),
            AdapterError::ModelOverloaded(m) => write!(f, "model overloaded: {m}"),
            AdapterError::ModelRefusal(m) => write!(f, "model refused the request: {m}"),
            AdapterError::PermissionDenied(m) => write!(f, "permission denied: {m}"),
            AdapterError::InvalidRequest(m) => write!(f, "invalid request: {m}"),
            AdapterError::ContextWindowExceeded(m) => write!(f, "the request is longer than the model's context window: {m}"),
            AdapterError::ParseError(m) => write!(f, "could not parse the backend response: {m}"),
            AdapterError::BackendError(m) => write!(f, "backend error: {m}"),
            AdapterError::BackendHttp { detail, .. } => write!(f, "backend error: {detail}"),
            AdapterError::Unknown(m) => write!(f, "unknown error: {m}"),
            AdapterError::TransientHttp {
                status,
                retry_after,
                detail,
            } => {
                write!(f, "HTTP {status}: {detail}")?;
                if let Some(seconds) = retry_after {
                    write!(f, "; retry after {seconds}s")?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for AdapterError {}

pub fn provider_words(body: &str) -> String {
    let Ok(parsed) = serde_json::from_str::<serde_json::Value>(body) else {
        return body.to_string();
    };
    [
        parsed.pointer("/error/message"),
        parsed.pointer("/errors/0/message"),
        parsed.get("error"),
        parsed.get("message"),
        parsed.get("detail"),
        parsed.pointer("/error/detail"),
        parsed.pointer("/error/reason"),
    ]
    .into_iter()
    .flatten()
    .find_map(|held| held.as_str().map(str::trim).filter(|said| !said.is_empty()))
    .map(str::to_string)
    .or_else(|| a_message_somewhere_within(&parsed))
    .unwrap_or_else(|| body.to_string())
}

fn a_message_somewhere_within(value: &serde_json::Value) -> Option<String> {
    const CARRIES_A_SENTENCE: &[&str] = &["message", "detail", "reason", "description", "error"];
    match value {
        serde_json::Value::Object(map) => {
            for key in CARRIES_A_SENTENCE {
                if let Some(said) = map.get(*key).and_then(serde_json::Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
                    return Some(said.to_string());
                }
            }
            map.values().find_map(a_message_somewhere_within)
        }
        serde_json::Value::Array(items) => items.iter().find_map(a_message_somewhere_within),
        _ => None,
    }
}

pub fn invalid_or_too_long(message: String) -> AdapterError {
    const SAYS_THE_WINDOW_WAS_PASSED: &[&str] = &[
        "context_length_exceeded",
        "context length",
        "context window",
        "maximum context",
        "prompt is too long",
        "input is too long",
        "too many tokens",
        "exceeds the maximum number of tokens",
        "available context size",
        "maximum prompt length",
    ];
    let lower = message.to_ascii_lowercase();
    match SAYS_THE_WINDOW_WAS_PASSED.iter().any(|said| lower.contains(said)) {
        true => AdapterError::ContextWindowExceeded(message),
        false => AdapterError::InvalidRequest(message),
    }
}

fn names_the_model(raw: &str, requested: Option<&str>) -> bool {
    let said = raw.to_ascii_lowercase();
    let part_of_a_name = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '/');
    let whole_word = |name: &str| {
        !name.is_empty()
            && said.match_indices(name).any(|(at, _)| {
                let mut after = said[at..].chars().skip(name.chars().count());
                said[..at].chars().next_back().is_none_or(|c| !part_of_a_name(c))
                    && match after.next() {
                        None => true,
                        Some('.') => after.next().is_none_or(char::is_whitespace),
                        Some(c) => !part_of_a_name(c),
                    }
            })
    };
    requested
        .map(str::to_ascii_lowercase)
        .filter(|id| !id.is_empty())
        .is_some_and(|id| whole_word(&id) || id.rsplit('/').next().is_some_and(whole_word))
}

fn says_the_quota_is_spent(raw: &str) -> bool {
    let said = raw.to_ascii_lowercase();
    said.contains("insufficient_quota") || said.contains("exceeded your current quota")
}

pub fn says_the_request_offered_too_many_tools(message: &str) -> bool {
    message.to_ascii_lowercase().contains("invalid 'tools': array too long")
}

pub fn too_many_tools_offered(refused: AdapterError, tools: &[serde_json::Value]) -> AdapterError {
    let AdapterError::InvalidRequest(said) = &refused else { return refused };
    if !says_the_request_offered_too_many_tools(said) {
        return refused;
    }
    let offered = tools.len();
    AdapterError::InvalidRequest(match tools.iter().filter(|tool| crate::mcp::stdio::offered_by_an_mcp_server(tool)).count() {
        0 => format!("this turn offered the model {offered} tools, and the provider refuses that many in one request, so nothing was sent again. The provider said: {said}"),
        from_mcp => format!(
            "this turn offered the model {offered} tools, {from_mcp} of them from connected MCP servers, and the provider refuses that many in one request, so nothing was sent again. \
             Remove an MCP server this session does not need and start a new session. The provider said: {said}"
        ),
    })
}

fn says_the_route_has_no_tools(message: &str) -> bool {
    let said = message.to_ascii_lowercase();
    [
        "no endpoints found that support tool",
        "does not support tool",
        "doesn't support tool",
        "do not support tool",
        "tools are not supported",
        "tool use is not supported",
        "tool calls are not supported",
        "tool calling is not supported",
    ].iter().any(|phrase| said.contains(phrase))
}

pub fn from_status(status: u16, raw: &str, model_specific: bool, requested: Option<&str>) -> AdapterError {
    if crate::security::outbound::is_a_redirect(status) {
        return AdapterError::InvalidRequest(crate::security::outbound::redirect_notice(status));
    }
    let named_a_model = raw.to_ascii_lowercase().contains("model");
    let named_this_model = names_the_model(raw, requested);
    let said = provider_words(raw);
    let body = said.as_str();
    match status {
        400 | 404 if says_the_route_has_no_tools(body) => AdapterError::PermissionDenied(format!(
            "this model, as routed by the provider, does not accept tool calls; choose a model that does, or a provider route that offers tools. The provider said: {body}"
        )),
        402 => AdapterError::PermissionDenied(format!(
            "the provider declined to bill this call: {body}. Add credit with the provider; on OpenRouter, `resolute usage --balance` shows what is left"
        )),
        401 => AdapterError::AuthError(body.to_string()),
        403 if model_specific || named_this_model => AdapterError::PermissionDenied(body.to_string()),
        403 => AdapterError::AuthError(body.to_string()),
        404 if named_a_model => {
            AdapterError::ModelNotFound(body.to_string())
        }
        404 => AdapterError::BackendError(format!(
            "HTTP 404, and the answer names no model: the address answered that nothing is \
             there, so the endpoint's `base_url` is more likely wrong than the model missing. \
             It answered: {body}"
        )),
        429 if says_the_quota_is_spent(raw) => AdapterError::PermissionDenied(body.to_string()),
        429 => AdapterError::RateLimitError { retry_after: None, detail: said },
        408 | 500 | 502..=504 => AdapterError::TransientHttp {
            status,
            retry_after: None,
            detail: body.to_string(),
        },
        501 | 505 => AdapterError::BackendHttp { status, detail: format!(
            "HTTP {status}, the server saying it cannot serve this call, not that the call is \
             wrong: {body}"
        ) },
        400..=499 => invalid_or_too_long(format!("HTTP {status}: {body}")),
        529 => AdapterError::ModelOverloaded(body.to_string()),
        500..=599 => AdapterError::BackendError(body.to_string()),
        _ => AdapterError::Unknown(format!("HTTP {status}: {body}")),
    }
}

pub fn from_response_status(
    status: u16,
    header: Option<&str>,
    body: &str,
    model_specific: bool,
    requested: Option<&str>,
) -> AdapterError {
    let retry_after = header.and_then(|raw| retry_delay_at(raw, std::time::SystemTime::now()));
    match status {
        429 if says_the_quota_is_spent(body) => from_status(status, body, model_specific, requested),
        429 => AdapterError::RateLimitError { retry_after, detail: provider_words(body) },
        408 | 500 | 502..=504 => AdapterError::TransientHttp {
            status,
            retry_after,
            detail: body.to_string(),
        },
        413 | 506..=599 if retry_after.is_some() => AdapterError::TransientHttp {
            status,
            retry_after,
            detail: body.to_string(),
        },
        _ => from_status(status, body, model_specific, requested),
    }
}

fn retry_delay_at(raw: &str, now: std::time::SystemTime) -> Option<u32> {
    let raw = raw.trim();
    if !raw.is_empty() && raw.bytes().all(|b| b.is_ascii_digit()) {
        return raw.parse().ok();
    }
    let input = std::ffi::CString::new(raw).ok()?;
    for format in [
        c"%a, %d %b %Y %H:%M:%S GMT",
        c"%A, %d-%b-%y %H:%M:%S GMT",
        c"%a %b %e %H:%M:%S %Y",
    ] {
        let mut time = std::mem::MaybeUninit::<libc::tm>::zeroed();
        // SAFETY: both strings are terminated and time points to writable tm storage.
        let tail = unsafe { libc::strptime(input.as_ptr(), format.as_ptr(), time.as_mut_ptr()) };
        if tail.is_null() {
            continue;
        }
        // SAFETY: a successful strptime returns a pointer inside the input string.
        if unsafe { *tail } != 0 {
            continue;
        }
        // SAFETY: zeroed tm storage was initialized by strptime before conversion.
        let timestamp = unsafe { libc::timegm(time.as_mut_ptr()) };
        if timestamp < 0 {
            continue;
        }
        let deadline = std::time::UNIX_EPOCH + std::time::Duration::from_secs(timestamp as u64);
        let remaining = deadline
            .duration_since(now)
            .unwrap_or_default();
        return u32::try_from(remaining.as_secs() + u64::from(remaining.subsec_nanos() != 0)).ok();
    }
    None
}

pub fn a_stream_that_never_finished(frames: usize, carried: usize) -> AdapterError {
    if frames == 0 {
        return AdapterError::ParseError("the response contained no protocol frames".into());
    }
    if carried == 0 {
        return AdapterError::ParseError(format!(
            "the response carried {frames} protocol frame{} and none of them held any \
             part of a reply",
            if frames == 1 { "" } else { "s" }
        ));
    }
    AdapterError::NetworkError(
        "the response stream ended before the provider signaled completion".into(),
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_retry_after_date_is_read_in_all_three_http_date_forms() {
        let named = std::time::UNIX_EPOCH + std::time::Duration::from_secs(784_111_777);
        let now = named - std::time::Duration::from_secs(90);
        for date in ["Sun, 06 Nov 1994 08:49:37 GMT", "Sunday, 06-Nov-94 08:49:37 GMT", "Sun Nov  6 08:49:37 1994"] {
            assert_eq!(super::retry_delay_at(date, now), Some(90), "this build's C library does not read the Retry-After date `{date}` as the moment it names, so a provider that sends it is retried without waiting");
        }
        assert_eq!(super::retry_delay_at("Sun, 06 Nov 1994 08:49:37 GMT", named + std::time::Duration::from_secs(3600)), Some(0), "a Retry-After date already past is not read as no wait");
        assert_eq!(super::retry_delay_at("120", now), Some(120), "a Retry-After in seconds is not read as seconds");
        assert_eq!(super::retry_delay_at("Sun, 06 Nov 1994 08:49:37 GMT and more", now), None, "the control failed: a date followed by other text was read as a date, so the rows above cannot tell a read from a guess");
    }

    #[test]
    fn a_declined_bill_names_the_balance_command_only_for_the_provider_it_reads() {
        let said = super::from_status(402, r#"{"error":{"message":"Insufficient credits"}}"#, false, None).to_string();
        assert!(said.contains("Insufficient credits"), "the provider's words were lost: {said}");
        assert!(
            said.contains("on OpenRouter, `resolute usage --balance`"),
            "a declined bill from any provider sends the operator to `resolute usage --balance`, which reads only OpenRouter's: {said}"
        );
    }

    #[test]
    fn a_429_that_says_the_quota_is_spent_is_no_access_not_a_wait() {
        let spent = r#"{"error":{"message":"You exceeded your current quota, please check your plan and billing details.","type":"insufficient_quota","code":"insufficient_quota"}}"#;
        for error in [
            super::from_response_status(429, None, spent, false, None),
            super::from_response_status(429, Some("20"), spent, false, None),
            super::from_status(429, spent, false, None),
        ] {
            assert!(
                matches!(error, super::AdapterError::PermissionDenied(ref said) if said.contains("exceeded your current quota")),
                "an exhausted quota was read as a rate limit, so it is retried and then reported as \"rate limited\": {error:?}"
            );
        }
        let busy = r#"{"error":{"message":"Rate limit reached for requests","type":"requests","code":"rate_limit_exceeded"}}"#;
        assert!(
            matches!(super::from_response_status(429, None, busy, false, None), super::AdapterError::RateLimitError { .. }),
            "control: an ordinary rate limit is no longer a rate limit"
        );
    }

    #[test]
    fn the_overflow_wording_of_each_provider_is_read_as_an_overflow() {
        for said in [
            "This model's maximum context length is 8192 tokens. However, your messages resulted in 9000 tokens.",
            "prompt is too long: 210000 tokens > 200000 maximum",
            "The input token count (1196265) exceeds the maximum number of tokens allowed (1048575).",
            "the request exceeds the available context size, try increasing it",
            "This model's maximum prompt length is 131072 but the request contains 150000 tokens.",
        ] {
            assert!(
                matches!(super::invalid_or_too_long(said.to_string()), super::AdapterError::ContextWindowExceeded(_)),
                "a provider's way of saying the window was passed was read as an ordinary invalid request: {said}"
            );
        }
        assert!(
            matches!(
                super::invalid_or_too_long("max_tokens: 200000 > 64000, which is the maximum allowed number of output tokens".to_string()),
                super::AdapterError::InvalidRequest(_)
            ),
            "an output limit that compaction cannot fix was read as the window being passed"
        );
    }

    use super::*;

    #[test]
    fn a_provider_message_is_found_in_the_shapes_bodies_come_in() {
        for (body, want) in [
            (r#"{"error":{"message":"Incorrect API key"}}"#, "Incorrect API key"),
            (r#"{"message":"rate limited"}"#, "rate limited"),
            (r#"{"detail":"quota exceeded"}"#, "quota exceeded"),
            (r#"{"error":"bad request"}"#, "bad request"),
            (r#"{"error":{"reason":"model is overloaded"}}"#, "model is overloaded"),
            (r#"{"errors":[{"message":"first thing wrong"}]}"#, "first thing wrong"),
            (r#"{"error":{"type":"invalid","description":"the key is not valid"}}"#, "the key is not valid"),
        ] {
            assert_eq!(super::provider_words(body), want, "body: {body}");
        }
        let opaque = r#"{"error":{"type":"x","code":42}}"#;
        assert_eq!(super::provider_words(opaque), opaque, "a body with no sentence should come back whole");
        assert_eq!(super::provider_words("not json at all"), "not json at all");
    }

    #[test]
    fn a_timeout_is_known_as_one_and_other_network_errors_are_not() {
        assert!(AdapterError::NetworkError(format!("{TIMED_OUT}operation timed out")).is_timeout());
        assert!(!AdapterError::NetworkError("could not connect: refused".into()).is_timeout());
        assert!(AdapterError::NetworkError(format!("{TIMED_OUT}x")).recoverable());
    }

    #[test]
    fn model_specific_terminal_failures_allow_another_model() {
        for err in [
            AdapterError::ModelRefusal("x".into()),
            AdapterError::ModelNotFound("x".into()),
            AdapterError::PermissionDenied("x".into()),
        ] {
            assert_eq!(err.disposition(), Disposition::Fallback, "{err:?}");
        }
    }

    #[test]
    fn a_rate_limit_retries_first_and_may_then_fall_back() {
        let err = AdapterError::RateLimitError {
            retry_after: Some(30),
            detail: String::new(),
        };
        assert_eq!(err.disposition(), Disposition::RetryThenFallback);
        assert!(err.may_retry());
        assert!(err.may_fall_back());
    }

    #[test]
    fn a_network_error_retries_first_then_falls_back() {
        let err = AdapterError::NetworkError("connection refused".into());
        assert_eq!(err.disposition(), Disposition::RetryThenFallback);
        assert!(err.may_retry());
        assert!(err.may_fall_back());
    }

    #[test]
    fn configuration_and_daemon_bugs_never_fall_back() {
        for err in [
            AdapterError::InvalidRequest("bad json".into()),
            AdapterError::ParseError("unexpected token".into()),
            AdapterError::AuthError("401".into()),
        ] {
            assert_eq!(err.disposition(), Disposition::NoFallback, "{err:?}");
            assert!(!err.may_fall_back());
            assert!(!err.may_retry());
            assert!(!err.recoverable(), "{err:?} should end the session");
        }
    }

    #[test]
    fn every_variant_has_a_disposition_and_a_kind() {
        let all = [
            AdapterError::NetworkError("x".into()),
            AdapterError::AuthError("x".into()),
            AdapterError::RateLimitError { retry_after: None, detail: String::new() },
            AdapterError::ModelNotFound("x".into()),
            AdapterError::ModelOverloaded("x".into()),
            AdapterError::ModelRefusal("x".into()),
            AdapterError::PermissionDenied("x".into()),
            AdapterError::InvalidRequest("x".into()),
            AdapterError::ParseError("x".into()),
            AdapterError::BackendError("x".into()),
            AdapterError::Unknown("x".into()),
            AdapterError::TransientHttp {
                status: 503,
                retry_after: None,
                detail: "x".into(),
            },
        ];
        assert_eq!(all.len(), 12, "there are twelve declared variants");

        let kinds: std::collections::BTreeSet<&str> = all.iter().map(|e| e.kind()).collect();
        assert_eq!(kinds.len(), 12, "every variant needs a distinct kind");
        for err in &all {
            let _ = err.disposition();
            assert!(!err.to_string().is_empty());
        }
    }

    #[test]
    fn recoverability_matches_the_session_state_machine() {
        assert!(AdapterError::NetworkError("x".into()).recoverable());
        assert!(AdapterError::ModelOverloaded("x".into()).recoverable());
        assert!(!AdapterError::AuthError("x".into()).recoverable());
    }

    #[test]
    fn a_403_is_about_the_model_only_when_it_names_the_model_asked_for() {
        let generic = from_status(403, r#"{"error":{"message":"not permitted to use models with this API key"}}"#, false, Some("vendor/coder-7"));
        assert!(
            matches!(generic, AdapterError::AuthError(_)) && !generic.may_fall_back(),
            "a 403 that only mentions models in general was taken as this model's denial and falls back: {generic:?}"
        );
        let another = from_status(403, r#"{"error":{"message":"this key may not use coder-70b"}}"#, false, Some("vendor/coder-7"));
        assert!(
            matches!(another, AdapterError::AuthError(_)),
            "a 403 naming another model whose name begins with this one's was taken as this model's denial: {another:?}"
        );
        let this_one = from_status(403, r#"{"error":{"message":"this key may not use coder-7"}}"#, false, Some("vendor/coder-7"));
        assert!(
            matches!(this_one, AdapterError::PermissionDenied(_)) && this_one.may_fall_back(),
            "the control failed: a 403 naming the requested model is not a denial for it: {this_one:?}"
        );
    }

    #[test]
    fn a_404_that_names_no_model_is_an_address_and_a_501_is_the_server() {
        for body in [
            r#"{"error":{"message":"The model `gpt-x` does not exist","code":"model_not_found"}}"#,
            r#"{"type":"error","error":{"type":"not_found_error","message":"model: claude-x"}}"#,
            r#"{"error":"model \"llama9\" not found, try pulling it first"}"#,
        ] {
            assert!(matches!(from_status(404, body, false, None), AdapterError::ModelNotFound(_)), "the control failed: {body}");
        }
        for body in ["", "404 page not found", "<html><body>Not Found</body></html>", r#"{"detail":"Not Found"}"#] {
            let error = from_status(404, body, false, None);
            assert!(
                !matches!(error, AdapterError::ModelNotFound(_)) && error.to_string().contains("base_url"),
                "a 404 whose answer {body:?} names no model was reported as {error}"
            );
            assert!(error.may_fall_back(), "{error}");
        }
        for status in [501, 505] {
            let error = from_status(status, "", false, None);
            assert!(
                !matches!(error, AdapterError::InvalidRequest(_)) && error.to_string().contains("cannot serve"),
                "HTTP {status} was reported as {error}"
            );
        }
    }

    #[test]
    fn status_codes_map_to_the_documented_variants() {
        assert!(matches!(
            from_status(401, "", false, None),
            AdapterError::AuthError(_)
        ));
        assert!(matches!(
            from_status(404, "model `x` does not exist", false, Some("vendor/x")),
            AdapterError::ModelNotFound(_)
        ));
        assert!(matches!(
            from_status(400, "", false, None),
            AdapterError::InvalidRequest(_)
        ));
        assert!(matches!(
            from_status(529, "", false, None),
            AdapterError::ModelOverloaded(_)
        ));
        assert!(matches!(
            from_status(503, "", false, None),
            AdapterError::TransientHttp { status: 503, .. }
        ));
        assert!(matches!(
            from_status(429, "", false, None),
            AdapterError::RateLimitError { .. }
        ));
    }

    #[test]
    fn a_403_is_for_the_model_when_the_caller_or_the_answer_names_one() {
        assert_eq!(
            from_status(403, "", false, None),
            AdapterError::AuthError(String::new())
        );
        assert_eq!(
            from_status(403, "", true, None),
            AdapterError::PermissionDenied(String::new())
        );
        assert!(!from_status(403, "", false, None).may_fall_back());
        assert!(from_status(403, "", true, None).may_fall_back());
        let for_this_model = from_status(403, r#"{"error":{"message":"this key may not use model glm-5.2"}}"#, false, Some("z-ai/glm-5.2"));
        assert!(
            matches!(for_this_model, AdapterError::PermissionDenied(_)) && for_this_model.may_fall_back(),
            "an HTTP 403 that names the model is a permission denial for that model and falls back: {for_this_model:?}"
        );
        assert!(
            matches!(from_status(403, r#"{"error":{"message":"invalid key"}}"#, false, None), AdapterError::AuthError(_)),
            "the control: a 403 that names no model stays an auth error"
        );
    }

    #[test]
    fn an_unclassified_status_is_eligible_for_fallback() {
        assert_eq!(
            from_status(600, "unclassified", false, None).disposition(),
            Disposition::Fallback
        );
    }
}
