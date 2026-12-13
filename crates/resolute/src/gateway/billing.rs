use std::time::Duration;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Balance {
    pub total_credits: Option<f64>,
    pub total_usage: Option<f64>,
    pub key_usage: Option<f64>,
    pub key_limit: Option<f64>,
    pub limit_remaining: Option<f64>,
    pub key_label: Option<String>,
    pub is_free_tier: Option<bool>,
    pub updated_at: Option<String>,
    pub not_answered: Vec<String>,
}

impl Balance {
    pub fn is_empty(&self) -> bool {
        self.total_credits.is_none()
            && self.total_usage.is_none()
            && self.key_usage.is_none()
            && self.key_limit.is_none()
            && self.limit_remaining.is_none()
    }
}

fn data<'a>(doc: &'a serde_json::Value, body_name: &str) -> Result<&'a serde_json::Value, String> {
    doc.get("data")
        .ok_or_else(|| format!("{body_name} has no `data` object"))
}

fn money(node: &serde_json::Value, key: &str) -> Option<f64> {
    node.get(key)
        .and_then(serde_json::Value::as_f64)
        .filter(|n| n.is_finite())
}

pub fn parse_credits(body: &str, into: &mut Balance) -> Result<(), String> {
    let doc: serde_json::Value =
        serde_json::from_str(body).map_err(|err| format!("credits body is not JSON: {err}"))?;
    let node = data(&doc, "credits body")?;
    into.total_credits = money(node, "total_credits");
    into.total_usage = money(node, "total_usage");
    if into.updated_at.is_none() {
        into.updated_at = node
            .get("updated_at")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string);
    }
    Ok(())
}

pub fn parse_key(body: &str, into: &mut Balance) -> Result<(), String> {
    let doc: serde_json::Value =
        serde_json::from_str(body).map_err(|err| format!("key body is not JSON: {err}"))?;
    let node = data(&doc, "key body")?;
    into.key_usage = money(node, "usage");
    into.key_limit = money(node, "limit");
    into.limit_remaining = money(node, "limit_remaining");
    into.key_label = node
        .get("label")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
        .filter(|s| !s.is_empty());
    into.is_free_tier = node
        .get("is_free_tier")
        .and_then(serde_json::Value::as_bool);
    if into.updated_at.is_none() {
        into.updated_at = node
            .get("updated_at")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string);
    }
    Ok(())
}

pub fn endpoint_url(base_url: &str, spec_path: &str) -> String {
    let leaf = spec_path
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(spec_path);
    format!("{}/{}", base_url.trim_end_matches('/'), leaf)
}

#[derive(Debug, PartialEq, Eq)]
pub enum BalanceError {
    NotSent(String),
    Failed(String),
}

impl std::fmt::Display for BalanceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BalanceError::NotSent(why) | BalanceError::Failed(why) => f.write_str(why),
        }
    }
}

pub fn fetch(
    base_url: &str,
    api_key: &str,
    endpoints: &[&str],
    timeout: Duration,
) -> Result<Balance, BalanceError> {
    if endpoints.is_empty() {
        return Err(BalanceError::NotSent("this backend declares no billing endpoint".to_string()));
    }
    if let Some(why) = super::local_listener::a_local_endpoint_another_account_holds_as(base_url, "billing endpoint", "read the key and could answer with any balance") {
        return Err(BalanceError::NotSent(why));
    }
    asked(base_url, api_key, endpoints, timeout).map_err(BalanceError::Failed)
}

fn asked(base_url: &str, api_key: &str, endpoints: &[&str], timeout: Duration) -> Result<Balance, String> {
    let Some((primary, rest)) = endpoints.split_first() else {
        return Err("this backend declares no billing endpoint".to_string());
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|err| format!("no async runtime: {err}"))?;

    runtime.block_on(async {
        let client = crate::security::outbound::a_client_that_stays_where_it_was_sent()
            .connect_timeout(super::openai::CONNECT_TIMEOUT)
            .timeout(timeout)
            .build()
            .map_err(|err| format!("HTTP client not available: {err}"))?;

        let get = |url: String| {
            let client = client.clone();
            let (name, value) = super::openai::auth_header(api_key);
            async move {
                let response = client
                    .get(&url)
                    .header(name, value)
                    .send()
                    .await
                    .map_err(|err| format!("{url} is not reachable: {err}"))?;
                let status = response.status();
                if !status.is_success() {
                    return Err(format!("{url} returned HTTP {}", status.as_u16()));
                }
                crate::security::outbound::read_peer_text(response).await.map_err(|err| format!("{url}: {err}"))
            }
        };

        let mut balance = Balance::default();
        let credits_url = endpoint_url(base_url, primary);
        parse_credits(&get(credits_url).await?, &mut balance)?;

        for path in rest {
            let url = endpoint_url(base_url, path);
            match get(url.clone()).await {
                Ok(body) => {
                    if let Err(reason) = parse_key(&body, &mut balance) {
                        balance.not_answered.push(format!("{url}: {reason}"));
                    }
                }
                Err(reason) => balance.not_answered.push(reason),
            }
        }
        Ok(balance)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_openrouter_credits() {
        let mut balance = Balance::default();
        parse_credits(
            r#"{"data":{"total_credits":42.5,"total_usage":12.34}}"#,
            &mut balance,
        )
        .unwrap();
        assert_eq!(balance.total_credits, Some(42.5));
        assert_eq!(balance.total_usage, Some(12.34));
        assert_eq!(balance.limit_remaining, None);
    }

    #[test]
    fn reads_openrouter_key() {
        let mut balance = Balance::default();
        parse_key(
            r#"{"data":{"label":"beta key","usage":12.34,"limit":50.0,"is_free_tier":false}}"#,
            &mut balance,
        )
        .unwrap();
        assert_eq!(balance.key_usage, Some(12.34));
        assert_eq!(balance.key_limit, Some(50.0));
        assert_eq!(balance.key_label.as_deref(), Some("beta key"));
        assert_eq!(balance.is_free_tier, Some(false));
    }

    #[test]
    fn a_remaining_figure_is_taken_only_when_the_provider_sends_one() {
        let mut balance = Balance::default();
        parse_key(
            r#"{"data":{"usage":1.0,"limit_remaining":8.5}}"#,
            &mut balance,
        )
        .unwrap();
        assert_eq!(balance.limit_remaining, Some(8.5));
    }

    #[test]
    fn a_null_limit_is_absent_not_zero() {
        let mut balance = Balance::default();
        parse_key(r#"{"data":{"usage":1.0,"limit":null}}"#, &mut balance).unwrap();
        assert_eq!(balance.key_limit, None);
    }

    #[test]
    fn a_string_figure_is_not_coerced_into_a_number() {
        let mut balance = Balance::default();
        parse_credits(r#"{"data":{"total_credits":"42.50"}}"#, &mut balance).unwrap();
        assert_eq!(balance.total_credits, None);
    }

    #[test]
    fn unknown_fields_do_not_break_the_parse() {
        let mut balance = Balance::default();
        parse_credits(
            r#"{"data":{"total_credits":1.0,"invented_later":{"x":1}}}"#,
            &mut balance,
        )
        .unwrap();
        assert_eq!(balance.total_credits, Some(1.0));
    }

    #[test]
    fn a_body_that_is_not_a_balance_is_an_error() {
        let mut balance = Balance::default();
        assert!(parse_credits("not json", &mut balance).is_err());
        assert!(parse_credits(r#"{"error":"no such endpoint"}"#, &mut balance).is_err());
    }

    #[test]
    fn an_answer_carrying_no_figures_is_empty_not_a_zero_balance() {
        let mut balance = Balance::default();
        parse_credits(r#"{"data":{}}"#, &mut balance).unwrap();
        assert!(balance.is_empty());
        parse_credits(r#"{"data":{"total_usage":0.0}}"#, &mut balance).unwrap();
        assert!(!balance.is_empty());
    }

    #[test]
    fn the_url_hangs_off_the_operators_base_url() {
        assert_eq!(
            endpoint_url("https://openrouter.ai/api/v1", "/api/v1/credits"),
            "https://openrouter.ai/api/v1/credits"
        );
        assert_eq!(
            endpoint_url("https://openrouter.ai/api/v1/", "/api/v1/key"),
            "https://openrouter.ai/api/v1/key"
        );
        assert_eq!(
            endpoint_url("http://127.0.0.1:8080/or", "/api/v1/credits"),
            "http://127.0.0.1:8080/or/credits"
        );
    }

    #[test]
    fn a_backend_with_no_billing_endpoint_is_refused_before_any_request() {
        let err = fetch("http://127.0.0.1:1", "k", &[], Duration::from_millis(1)).unwrap_err();
        assert!(matches!(&err, BalanceError::NotSent(why) if why.contains("no billing endpoint")), "{err}");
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
            let (url,peer)=crate::security::outbound::peer_reply_for_bound("application/json",serde_json::json!({"data":{"total_credits":5},"extra":text}).to_string());
            let answer=fetch(&url,"fixture-key",&["credits"],std::time::Duration::from_secs(10));
            let sent=peer.join().unwrap();
            eprintln!("peer billing reply: large={large} bytes_sent={sent} elapsed={:?}",started.elapsed());
            if large {assert!(answer.as_ref().err().is_some_and(|why|why.to_string().contains("byte limit")),"oversized reply was accepted: {}",answer.is_ok());}
            else {assert!(answer.is_ok(),"small reply control: {answer:?}");}
        }
    }
}
