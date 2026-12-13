use std::time::Duration;

use serde_json::Value;

pub const TOKEN_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refresh {
    pub server: String,
    pub token_url: String,
    pub client_id: String,
    pub refresh_token: Option<String>,
    pub client_secret: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Granted {
    pub access_token: String,
    pub refresh_token: Option<String>,
}

fn form_encoded(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (byte as char).to_string()
            }
            other => format!("%{other:02X}"),
        })
        .collect()
}

pub fn form_body(refresh: &Refresh, refresh_token: &str) -> String {
    let mut fields = vec![
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
        ("client_id", refresh.client_id.as_str()),
    ];
    if let Some(secret) = &refresh.client_secret {
        fields.push(("client_secret", secret.as_str()));
    }
    fields
        .iter()
        .map(|(name, value)| format!("{name}={}", form_encoded(value)))
        .collect::<Vec<_>>()
        .join("&")
}

pub fn read_grant(body: &str) -> Result<Granted, String> {
    let parsed: Value = serde_json::from_str(body)
        .map_err(|_| "the token endpoint did not answer with JSON".to_string())?;
    let text = |key: &str| {
        parsed
            .get(key)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    let access_token = text("access_token")
        .ok_or_else(|| "the token endpoint's answer carries no access_token".to_string())?;
    Ok(Granted {
        access_token,
        refresh_token: text("refresh_token"),
    })
}

pub fn a_token_url_that_keeps_the_token_private(url: &str) -> Result<(), String> {
    if url.starts_with("https://") {
        return Ok(());
    }
    if !url.starts_with("http://") {
        return Err(format!("`oauth_token_url` is not an http or https URL: {url}"));
    }
    let parsed = reqwest::Url::parse(url).map_err(|why| format!("`oauth_token_url` is not a URL this build can read ({why}): {url}"))?;
    let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
    match host.as_str() {
        "127.0.0.1" | "localhost" | "[::1]" => Ok(()),
        _ => Err(format!(
            "`oauth_token_url` is plain http to {host}, which would send the refresh token \
             across the network in the clear. Use https."
        )),
    }
}

pub fn exchange_refresh_token(refresh: &Refresh, timeout: Duration) -> Result<Granted, String> {
    let refresh_token = refresh.refresh_token.as_deref().ok_or_else(|| {
        format!(
            "no refresh_token is stored for `{}`, so there is nothing to exchange",
            refresh.server
        )
    })?;
    a_token_url_that_keeps_the_token_private(&refresh.token_url).map_err(|why| without_refresh_credentials(refresh, &why))?;
    let body = form_body(refresh, refresh_token);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|err| format!("no async runtime: {err}"))?;
    let result = runtime.block_on(async {
        let client = crate::security::outbound::a_client_that_stays_where_it_was_sent()
            .timeout(timeout)
            .build()
            .map_err(|err| format!("HTTP client not available: {err}"))?;
        let response = client
            .post(&refresh.token_url)
            .header("content-type", "application/x-www-form-urlencoded")
            .header("accept", "application/json")
            .body(body)
            .send()
            .await
            .map_err(|err| format!("the token endpoint is not reachable: {err}"))?;
        let status = response.status();
        let answered = crate::security::outbound::read_peer_text(response).await
            .map_err(|err| format!("the token endpoint's answer could not be read: {err}"))?;
        if !status.is_success() {
            return Err(refusal_of_the_refresh(status.as_u16(), &answered));
        }
        read_grant(&answered)
    });
    result.map_err(|why| without_refresh_credentials(refresh, &why))
}

fn without_refresh_credentials(refresh: &Refresh, message: &str) -> String {
    let mut redactor = crate::sandbox::redaction::Redactor::new();
    for (name, value) in [("refresh_token", refresh.refresh_token.as_deref()), ("client_secret", refresh.client_secret.as_deref())] {
        if let Some(value) = value { redactor = redactor.with_known(name, value); }
    }
    redactor.redact(message).0
}

fn refusal_of_the_refresh(status: u16, answered: &str) -> String {
    let said: Value = serde_json::from_str(answered).unwrap_or(Value::Null);
    let text = |key: &str| said.get(key).and_then(Value::as_str).filter(|v| !v.is_empty());
    let named = match (text("error"), text("error_description")) {
        (Some(error), Some(description)) => format!(": `{error}`, {description}"),
        (Some(error), None) => format!(": `{error}`"),
        (None, _) if answered.trim().is_empty() => String::new(),
        (None, _) => format!(": {}", answered.trim().chars().take(300).collect::<String>()),
    };
    let then = match text("error") {
        Some("invalid_grant") => {
            " The stored refresh token is no longer accepted, so a new one comes only from \
             signing in to this server again."
        }
        _ => "",
    };
    format!("the token endpoint answered {status}{named}.{then}")
}

pub fn keep_granted_tokens(
    layout: &crate::storage::Layout,
    server: &str,
    granted: &Granted,
) -> Result<(), String> {
    let store = |leaf: &str, value: &str| {
        crate::config::edit::set_secret(
            &layout.config(),
            &layout.secrets(),
            &format!("mcp.servers.{server}.{leaf}"),
            &format!("mcp.{server}.{leaf}"),
            value,
        )
        .map_err(|err| format!("the new {leaf} could not be stored: {err}"))
    };
    keep_with(granted, store)
}

fn keep_with(
    granted: &Granted,
    mut store: impl FnMut(&str, &str) -> Result<(), String>,
) -> Result<(), String> {
    if let Some(rotated) = &granted.refresh_token {
        store("refresh_token", rotated).map_err(|why| {
            format!(
                "{why}. Nothing else was stored; the endpoint may already have retired the \
                 refresh token that is stored, and if so the next refresh is refused until \
                 you sign in to this server again."
            )
        })?;
    }
    store("auth_token", &granted.access_token)
}

pub fn refreshed_and_kept(refresh: &Refresh) -> Result<String, String> {
    let layout = crate::storage::Layout::held_by_this_process().ok_or_else(|| format!("The token for MCP server `{}` was not refreshed: this process was handed no data root, so the new token would have nowhere to be kept. The operator signs in to this server again with `resolute mcp auth {}` in their own terminal.", refresh.server, refresh.server))?;
    let granted = exchange_refresh_token(refresh, TOKEN_TIMEOUT)?;
    keep_granted_tokens(&layout, &refresh.server, &granted)?;
    Ok(granted.access_token)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_plain_http_token_url_is_judged_by_the_host_it_reaches() {
        let posing = [("localhost:x", "token.example"), ("127.0.0.1", "token.example"), ("localhost:1", "203.0.113.9:8080")]
            .map(|(userinfo, host)| format!("http://{userinfo}@{host}/token"));
        for elsewhere in posing.iter().map(String::as_str).chain(["http://localhost.token.example/token"]) {
            assert!(super::a_token_url_that_keeps_the_token_private(elsewhere).is_err(), "{elsewhere} sends the refresh token in clear to another host and was admitted");
        }
        for here in ["http://localhost:8080/token", "http://127.0.0.1/token", "http://[::1]:9000/token", "https://token.example/token"] {
            assert!(super::a_token_url_that_keeps_the_token_private(here).is_ok(), "{here} keeps the token on this machine or encrypted and was refused");
        }
    }

    use super::*;

    fn refresh() -> Refresh {
        Refresh {
            server: "remote".into(),
            token_url: "https://auth.example/token".into(),
            client_id: "resolute cli".into(),
            refresh_token: Some("r/1+2".into()),
            client_secret: None,
        }
    }

    #[test]
    fn the_refresh_request_is_a_form_with_every_value_encoded() {
        assert_eq!(
            form_body(&refresh(), "r/1+2"),
            "grant_type=refresh_token&refresh_token=r%2F1%2B2&client_id=resolute%20cli"
        );
    }

    #[test]
    fn a_grant_needs_an_access_token_and_keeps_a_rotated_refresh_token() {
        assert_eq!(
            read_grant(r#"{"access_token":"a2","refresh_token":"r2","expires_in":3600}"#),
            Ok(Granted {
                access_token: "a2".into(),
                refresh_token: Some("r2".into())
            })
        );
        assert!(read_grant(r#"{"token_type":"bearer"}"#).is_err());
        assert!(read_grant("not json").is_err());
    }

    #[test]
    fn a_refresh_token_is_never_sent_in_the_clear_to_another_machine() {
        assert!(a_token_url_that_keeps_the_token_private("https://auth.example/token").is_ok());
        assert!(a_token_url_that_keeps_the_token_private("http://127.0.0.1:9/token").is_ok());
        assert!(a_token_url_that_keeps_the_token_private("http://auth.example/token").is_err());
    }

    #[test]
    fn a_loopback_ipv6_token_url_is_loopback() {
        assert!(a_token_url_that_keeps_the_token_private("http://[::1]:8080/token").is_ok(), "the IPv6 loopback with a port was refused");
        assert!(a_token_url_that_keeps_the_token_private("http://[::1]/token").is_ok());
        let refused = a_token_url_that_keeps_the_token_private("http://[2001:db8::1]:8080/token").expect_err("the control failed");
        assert!(refused.contains("[2001:db8::1]"), "{refused}");
    }

    #[test]
    fn a_refused_refresh_says_what_the_endpoint_said() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            let Ok((mut stream, _)) = listener.accept() else { return };
            let mut buffer = [0u8; 4096];
            let _ = stream.read(&mut buffer);
            let body = r#"{"error":"invalid_grant","error_description":"Token has been revoked"}"#;
            let _ = stream.write_all(format!("HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
        });
        let mut asked = refresh();
        asked.token_url = format!("http://127.0.0.1:{port}/token");
        let refused = exchange_refresh_token(&asked, Duration::from_secs(5)).expect_err("a 400 is a refusal");
        assert!(
            refused.contains("invalid_grant") && refused.contains("Token has been revoked") && refused.contains("sign"),
            "the endpoint said why and the operator was told only: {refused}"
        );
        assert!(refusal_of_the_refresh(500, "").ends_with("answered 500."), "{}", refusal_of_the_refresh(500, ""));
    }

    #[test]
    fn an_echoed_oauth_credential_is_not_returned_to_the_operator() {
        let measured = std::time::Instant::now();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let secret = "opaque0oauth0refresh0042";
        let client_secret = "opaque0oauth0client0042";
        let responder = std::thread::spawn(move || {
            use std::io::{Read, Write};
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut buffer = [0u8; 4096];
            let _ = stream.read(&mut buffer).unwrap();
            let body = format!(r#"{{"error":"invalid_grant","error_description":"refused {secret} and {client_secret}"}}"#);
            stream.write_all(format!("HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).unwrap();
        });
        let mut asked = refresh();
        asked.token_url = format!("http://127.0.0.1:{port}/token");
        asked.refresh_token = Some(secret.into());
        asked.client_secret = Some(client_secret.into());
        let error = exchange_refresh_token(&asked, Duration::from_secs(5)).unwrap_err();
        responder.join().unwrap();
        eprintln!("measured an_echoed_oauth_credential_is_not_returned_to_the_operator: {} microseconds; real loopback request", measured.elapsed().as_micros());
        assert!(!error.contains(secret) && !error.contains(client_secret), "OAuth credentials reached the operator error: {error}");
        assert!(error.contains("invalid_grant"), "the refusal lost its useful diagnostic: {error}");
    }

    #[test]
    fn a_rotated_refresh_token_that_cannot_be_kept_leaves_the_stored_pair_as_it_was() {
        let granted = Granted { access_token: "a2".into(), refresh_token: Some("r2".into()) };
        let mut stored = Vec::new();
        keep_with(&granted, |leaf, value| {
            stored.push((leaf.to_string(), value.to_string()));
            Ok(())
        })
        .expect("the control failed");
        assert_eq!(stored.len(), 2, "the control failed: {stored:?}");
        let mut stored = Vec::new();
        let kept = keep_with(&granted, |leaf, value| match leaf {
            "refresh_token" => Err("the new refresh_token could not be stored: disk full".to_string()),
            _ => {
                stored.push((leaf.to_string(), value.to_string()));
                Ok(())
            }
        });
        let why = kept.expect_err("a refresh token that could not be kept was reported as kept");
        assert!(
            stored.is_empty(),
            "a new access token was stored beside a refresh token that could not be kept: {stored:?}"
        );
        assert!(why.contains("sign in"), "the operator was not told the next refresh may be refused: {why}");
    }

}

#[cfg(test)]
mod peer_input_bounds {
    use super::*;
    #[test]
    fn a_peer_reply_is_refused_before_it_exceeds_the_byte_limit() {
        let started=std::time::Instant::now();
        for large in [false,true] {
            let token=if large {"x".repeat(16*1024*1024+1)} else {"fixture-issued".to_string()};
            let (url,peer)=crate::security::outbound::peer_reply_for_bound("application/json",serde_json::json!({"access_token":token}).to_string());
            let request=Refresh {server:"fixture".into(),token_url:url,client_id:"fixture-client".into(),refresh_token:Some("fixture-refresh".into()),client_secret:None};
            let answer=exchange_refresh_token(&request,std::time::Duration::from_secs(10));
            let sent=peer.join().unwrap();
            eprintln!("peer OAuth reply: large={large} bytes_sent={sent} elapsed={:?}",started.elapsed());
            if large {assert!(answer.as_ref().err().is_some_and(|why|why.contains("byte limit")),"oversized token reply was accepted: {}",answer.is_ok());}
            else {assert_eq!(answer.unwrap().access_token,"fixture-issued");}
        }
    }
}
