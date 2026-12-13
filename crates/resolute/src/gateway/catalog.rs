use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub name: Option<String>,
    pub context_length: Option<u32>,
}

pub fn parse(body: &str) -> Result<Vec<Entry>, String> {
    let doc: serde_json::Value =
        serde_json::from_str(body).map_err(|err| format!("model list is not JSON: {err}"))?;
    let items = doc
        .get("data")
        .and_then(|d| d.as_array())
        .ok_or_else(|| "model list has no `data` array".to_string())?;

    let mut out = Vec::new();
    for item in items {
        let Some(id) = item.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        out.push(Entry {
            id: id.to_string(),
            name: item
                .get("name")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            context_length: item
                .get("context_length")
                .or_else(|| item.get("context_window"))
                .and_then(|v| v.as_u64())
                .and_then(|n| u32::try_from(n).ok())
                .filter(|n| *n > 0),
        });
    }
    Ok(out)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FetchError {
    NotAsked { why: String },
    NotSent { why: String },
    Unreachable { url: String, why: String },
    Refused { url: String, status: u16 },
    Unreadable { url: String, why: String },
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FetchError::NotAsked { why } => write!(f, "the model list could not be asked for: {why}"),
            FetchError::NotSent { why } => write!(f, "the model list was not asked for: {why}"),
            FetchError::Unreachable { url, why } => write!(f, "{url} is not reachable: {why}"),
            FetchError::Refused { url, status } => write!(f, "{url} returned HTTP {status}"),
            FetchError::Unreadable { url, why } => write!(f, "{url}: {why}"),
        }
    }
}

pub fn fetch(
    base_url: &str,
    api_key: Option<&str>,
    timeout: Duration,
) -> Result<Vec<Entry>, FetchError> {
    fetch_for(super::AdapterId::OpenAiCompat, base_url, api_key, timeout)
}

pub fn fetch_for(
    adapter: super::AdapterId,
    base_url: &str,
    api_key: Option<&str>,
    timeout: Duration,
) -> Result<Vec<Entry>, FetchError> {
    if let Some(why) = super::local_listener::a_local_endpoint_another_account_holds(base_url) {
        return Err(FetchError::NotSent { why });
    }
    let path = if adapter == super::AdapterId::AnthropicNative { "/v1/models" } else { "/models" };
    let url = format!("{}{path}", base_url.trim_end_matches('/'));
    let shown = crate::cli::providers::just_the_server(&url);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|err| FetchError::NotAsked { why: format!("no async runtime: {err}") })?;

    runtime.block_on(async {
        let client = crate::security::outbound::a_client_that_stays_where_it_was_sent()
            .connect_timeout(super::openai::CONNECT_TIMEOUT)
            .timeout(timeout)
            .build()
            .map_err(|err| FetchError::NotAsked { why: format!("HTTP client not available: {err}") })?;

        let mut request = client.get(&url);
        if adapter == super::AdapterId::AnthropicNative {
            if let Some(key) = api_key {
                for (name, value) in super::anthropic::auth_headers(key) {
                    request = request.header(name, value);
                }
            } else {
                request = request.header("anthropic-version", super::anthropic::VERSION);
            }
        } else if let Some(key) = api_key {
            let (name, value) = super::openai::auth_header(key);
            request = request.header(name, value);
        }

        let response = request.send().await.map_err(|err| FetchError::Unreachable {
            url: shown.clone(),
            why: err.without_url().to_string(),
        })?;
        let status = response.status();
        if !status.is_success() {
            return Err(FetchError::Refused { url: shown.clone(), status: status.as_u16() });
        }
        let body = crate::security::outbound::read_peer_text(response).await.map_err(|err| FetchError::Unreachable {
            url: shown.clone(),
            why: format!("the answer stopped part way: {err}"),
        })?;
        parse(&body).map_err(|why| FetchError::Unreadable { url: shown.clone(), why })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPENROUTER_SHAPE: &str = r#"{
      "data": [
        {"id": "openai/gpt-oss-120b", "name": "OpenAI: gpt-oss-120b", "context_length": 131072},
        {"id": "x-ai/grok-4.3", "name": "xAI: Grok 4.3", "context_length": 1000000}
      ]
    }"#;

    #[test]
    fn reads_id_name_and_window() {
        let entries = parse(OPENROUTER_SHAPE).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].id, "openai/gpt-oss-120b");
        assert_eq!(entries[0].name.as_deref(), Some("OpenAI: gpt-oss-120b"));
        assert_eq!(entries[0].context_length, Some(131_072));
        assert_eq!(entries[1].context_length, Some(1_000_000));
    }

    #[test]
    fn a_missing_window_is_absent_not_zero() {
        let entries = parse(r#"{"data":[{"id":"local/model"}]}"#).unwrap();
        assert_eq!(entries[0].context_length, None);
        assert_eq!(entries[0].name, None);
    }

    #[test]
    fn a_window_of_zero_is_absent_not_a_window() {
        let entries = parse(r#"{"data":[{"id":"a/b","context_length":0}]}"#).unwrap();
        assert_eq!(entries[0].id, "a/b", "the control failed: the entry was not read");
        assert_eq!(entries[0].context_length, None, "a provider's window of 0 was taken as the model's window");
    }

    #[test]
    fn unknown_fields_do_not_break_the_parse() {
        let body = r#"{"data":[{"id":"a/b","context_length":8192,"invented_later":{"x":1}}]}"#;
        assert_eq!(parse(body).unwrap()[0].context_length, Some(8192));
    }

    #[test]
    fn an_entry_with_no_id_is_skipped_not_fatal() {
        let body = r#"{"data":[{"name":"nameless"},{"id":"a/b"}]}"#;
        let entries = parse(body).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, "a/b");
    }

    #[test]
    fn a_body_that_is_not_a_catalog_is_an_error_not_an_empty_list() {
        assert!(parse("not json").is_err());
        assert!(parse(r#"{"error":"no such endpoint"}"#).is_err());
    }

    #[test]
    fn context_window_is_accepted_as_well_as_context_length() {
        let entries = parse(r#"{"data":[{"id":"a/b","context_window":4096}]}"#).unwrap();
        assert_eq!(entries[0].context_length, Some(4096));
    }
}

#[cfg(test)]
mod peer_input_bounds {
    use super::*;
    #[test]
    fn a_peer_reply_is_refused_before_it_exceeds_the_byte_limit() {
        let started=std::time::Instant::now();
        for large in [false,true] {
            let text=if large {"x".repeat(16*1024*1024+1)} else {"control".to_string()};
            let (url,peer)=crate::security::outbound::peer_reply_for_bound("application/json",serde_json::json!({"data":[],"extra":text}).to_string());
            let answer=fetch(&url,None,std::time::Duration::from_secs(10));
            let sent=peer.join().unwrap();
            eprintln!("peer catalog reply: large={large} bytes_sent={sent} elapsed={:?}",started.elapsed());
            if large {assert!(answer.as_ref().err().is_some_and(|why|why.to_string().contains("byte limit")),"oversized reply was accepted: {}",answer.is_ok());}
            else {assert!(answer.is_ok(),"small reply control: {answer:?}");}
        }
    }
}
