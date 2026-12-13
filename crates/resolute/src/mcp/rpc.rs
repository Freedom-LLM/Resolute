use serde_json::{Map, Value, json};

pub const VERSION: &str = "2.0";

pub const PROTOCOL_VERSION: &str = super::stdio::PROTOCOL_VERSION;

pub mod code {
    pub const PARSE_ERROR: i64 = -32700;
    pub const INVALID_REQUEST: i64 = -32600;
    pub const METHOD_NOT_FOUND: i64 = -32601;
    pub const INVALID_PARAMS: i64 = -32602;
    pub const INTERNAL_ERROR: i64 = -32603;
    pub const RATE_LIMITED: i64 = -32001;
    pub const UNAUTHORIZED: i64 = -32002;
    pub const FORBIDDEN: i64 = -32003;
}

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub id: Option<Value>,
    pub method: String,
    pub params: Map<String, Value>,
}

impl Request {
    pub fn is_notification(&self) -> bool {
        self.id.is_none()
    }

    pub fn str_param(&self, name: &str) -> Option<&str> {
        self.params.get(name).and_then(Value::as_str)
    }

    pub fn required_str(&self, name: &str) -> Result<&str, Response> {
        self.str_param(name)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                Response::error(
                    self.id.clone(),
                    code::INVALID_PARAMS,
                    &format!("`{name}` is required and must be a non-empty string."),
                )
            })
    }

    pub fn u64_param(&self, name: &str) -> Option<u64> {
        self.params.get(name).and_then(Value::as_u64)
    }

    pub fn ok(&self, result: Value) -> Response {
        Response::result(self.id.clone(), result)
    }

    pub fn fail(&self, code: i64, message: &str) -> Response {
        Response::error(self.id.clone(), code, message)
    }
}

pub fn parse(line: &str) -> Result<Request, Response> {
    let value: Value = match serde_json::from_str(line.trim()) {
        Ok(value) => value,
        Err(err) => {
            return Err(Response::error(
                None,
                code::PARSE_ERROR,
                &format!("not valid JSON: {err}"),
            ));
        }
    };

    if value.is_array() {
        return Err(Response::error(
            None,
            code::INVALID_REQUEST,
            "batched requests are not supported; send one request per line.",
        ));
    }

    let object = value.as_object().ok_or_else(|| {
        Response::error(
            None,
            code::INVALID_REQUEST,
            "a request must be a JSON object.",
        )
    })?;

    let id = object.get("id").filter(|v| !v.is_null()).cloned();

    if object.get("jsonrpc").and_then(Value::as_str) != Some(VERSION) {
        return Err(Response::error(
            id,
            code::INVALID_REQUEST,
            "`jsonrpc` must be \"2.0\".",
        ));
    }

    let method = match object.get("method").and_then(Value::as_str) {
        Some(method) if !method.is_empty() => method.to_string(),
        _ => {
            return Err(Response::error(
                id,
                code::INVALID_REQUEST,
                "`method` is required and must be a string.",
            ));
        }
    };

    let params = match object.get("params") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(map)) => map.clone(),
        Some(_) => {
            return Err(Response::error(
                id,
                code::INVALID_PARAMS,
                "`params` must be an object; positional parameters are not supported.",
            ));
        }
    };

    Ok(Request { id, method, params })
}

#[derive(Clone, Debug, PartialEq)]
pub struct Response(Value);

impl Response {
    pub fn result(id: Option<Value>, result: Value) -> Response {
        Response(json!({
            "jsonrpc": VERSION,
            "id": id.unwrap_or(Value::Null),
            "result": result,
        }))
    }

    pub fn error(id: Option<Value>, code: i64, message: &str) -> Response {
        Response(json!({
            "jsonrpc": VERSION,
            "id": id.unwrap_or(Value::Null),
            "error": { "code": code, "message": message },
        }))
    }

    pub fn notification(method: &str, params: Value) -> Response {
        Response(json!({
            "jsonrpc": VERSION,
            "method": method,
            "params": params,
        }))
    }

    pub fn value(&self) -> &Value {
        &self.0
    }

    pub fn error_code(&self) -> Option<i64> {
        self.0.get("error")?.get("code")?.as_i64()
    }

    pub fn line(&self) -> String {
        self.0.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_well_formed_request_parses() {
        let request =
            parse(r#"{"jsonrpc":"2.0","id":7,"method":"tool.list","params":{"a":1}}"#).unwrap();
        assert_eq!(request.method, "tool.list");
        assert_eq!(request.id, Some(json!(7)));
        assert!(!request.is_notification());
    }

    #[test]
    fn a_missing_id_is_a_notification() {
        let request = parse(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).unwrap();
        assert!(request.is_notification());
    }

    #[test]
    fn a_null_id_is_also_a_notification() {
        let request = parse(r#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#).unwrap();
        assert!(request.is_notification());
    }

    #[test]
    fn garbage_is_a_parse_error_not_a_panic() {
        let response = parse("not json at all").unwrap_err();
        assert_eq!(response.error_code(), Some(code::PARSE_ERROR));
    }

    #[test]
    fn the_wrong_protocol_version_is_refused_but_keeps_the_id() {
        let response = parse(r#"{"jsonrpc":"1.0","id":"abc","method":"ping"}"#).unwrap_err();
        assert_eq!(response.error_code(), Some(code::INVALID_REQUEST));
        assert_eq!(response.value()["id"], json!("abc"));
    }

    #[test]
    fn positional_params_are_refused_rather_than_ignored() {
        let response =
            parse(r#"{"jsonrpc":"2.0","id":1,"method":"ping","params":[1,2]}"#).unwrap_err();
        assert_eq!(response.error_code(), Some(code::INVALID_PARAMS));
    }

    #[test]
    fn a_batch_is_refused_in_one_clause() {
        let response = parse(r#"[{"jsonrpc":"2.0","id":1,"method":"ping"}]"#).unwrap_err();
        assert_eq!(response.error_code(), Some(code::INVALID_REQUEST));
    }

    #[test]
    fn a_response_is_one_line() {
        let response = Response::result(Some(json!(1)), json!({"text": "a\nb"}));
        assert_eq!(response.line().lines().count(), 1);
    }

    #[test]
    fn required_str_names_the_missing_parameter() {
        let request = parse(r#"{"jsonrpc":"2.0","id":1,"method":"session.status"}"#).unwrap();
        let err = request.required_str("session_id").unwrap_err();
        assert!(
            err.value()["error"]["message"]
                .as_str()
                .unwrap()
                .contains("session_id")
        );
    }
}
