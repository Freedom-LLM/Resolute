use serde_json::{Value, json};

pub const METHOD: &str = "roots/list";

pub const CHANGED_NOTIFICATION: &str = "notifications/roots/list_changed";

pub fn is_roots_request(message: &Value) -> Option<u64> {
    if message.get("method").and_then(Value::as_str) != Some(METHOD) {
        return None;
    }
    message.get("id").and_then(Value::as_u64)
}

fn as_uri(path: &std::path::Path) -> Option<String> {
    path.to_str()?;
    reqwest::Url::from_file_path(path).ok().map(|url| url.to_string())
}

pub fn reply_with(id: u64, roots: &[std::path::PathBuf]) -> Value {
    let listed: Vec<Value> = roots
        .iter()
        .filter_map(|path| {
            as_uri(path).map(|uri| {
                json!({
                    "uri": uri,
                    "name": path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("project"),
                })
            })
        })
        .collect();
    json!({"jsonrpc": "2.0", "id": id, "result": {"roots": listed}})
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn a_request_is_recognized_by_method_and_id() {
        assert_eq!(
            is_roots_request(&json!({"jsonrpc": "2.0", "id": 4, "method": METHOD})),
            Some(4)
        );
        assert!(is_roots_request(&json!({"jsonrpc": "2.0", "method": METHOD})).is_none());
        assert!(is_roots_request(&json!({"jsonrpc": "2.0", "id": 4, "result": {}})).is_none());
    }

    #[test]
    fn the_reply_carries_a_file_uri_and_the_directory_name() {
        let reply = reply_with(1, &[PathBuf::from("/home/user/work/ledger")]);
        let roots = reply["result"]["roots"].as_array().expect("an array");
        assert_eq!(roots.len(), 1);
        assert_eq!(roots[0]["uri"], "file:///home/user/work/ledger");
        assert_eq!(roots[0]["name"], "ledger");
    }

    #[test]
    fn a_session_with_no_roots_answers_an_empty_list_rather_than_an_error() {
        let reply = reply_with(2, &[]);
        assert_eq!(reply["result"]["roots"].as_array().map(Vec::len), Some(0));
        assert!(reply.get("error").is_none());
    }

    #[test]
    fn a_root_that_is_not_valid_utf8_is_dropped_rather_than_mangled() {
        use std::os::unix::ffi::OsStrExt;
        let bad = PathBuf::from(std::ffi::OsStr::from_bytes(b"/tmp/\xff\xfe"));
        let reply = reply_with(3, &[PathBuf::from("/tmp/good"), bad]);
        let roots = reply["result"]["roots"].as_array().expect("an array");
        assert_eq!(roots.len(), 1, "the unusable root was offered anyway");
        assert_eq!(roots[0]["uri"], "file:///tmp/good");
    }
}
