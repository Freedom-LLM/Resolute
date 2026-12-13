use serde_json::Value;

pub fn message(challenge: &Value, channel_binding: &str) -> String {
    format!("resolute-mcp-device/2\n{}\n{}\n{}\n{}\n{}\n{}",
        challenge["nonce"].as_str().unwrap(),
        challenge["token_id"].as_str().unwrap(),
        challenge["address"].as_str().unwrap(),
        challenge["client_id"].as_u64().unwrap(),
        challenge["expires_at"].as_u64().unwrap(),
        channel_binding)
}
