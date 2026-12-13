use serde_json::Value;

pub const DEFAULT_API_BASE: &str = "https://api.telegram.org";

pub const DEFAULT_POLL_TIMEOUT_SEC: u64 = 25;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Update {
    pub update_id: i64,
    pub chat_id: String,
    pub text: String,
    pub from: Option<String>,
    pub press: Option<Press>,
    pub forwarded: bool,
    pub files: Vec<super::connector::FileSent>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Press {
    pub callback_id: String,
    pub data: String,
}

pub const UPDATES_WANTED: &[&str] = &["message", "callback_query"];

fn press_from(update_id: i64, query: &serde_json::Map<String, Value>) -> Update {
    let chat_id = query
        .get("message")
        .and_then(|message| message.get("chat"))
        .and_then(|chat| chat.get("id"))
        .map(render_id)
        .unwrap_or_default();
    let from = query.get("from").and_then(|from| from.get("id")).map(render_id);
    Update {
        update_id,
        chat_id,
        text: String::new(),
        from,
        forwarded: false,
        files: Vec::new(),
        press: query.get("id").map(render_id).map(|callback_id| Press {
            callback_id,
            data: query
                .get("data")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        }),
    }
}

pub fn updates_from(body: &Value) -> Result<Vec<Update>, String> {
    if body.get("ok").and_then(Value::as_bool) == Some(false) {
        let description = body
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("no description");
        return Err(format!("Telegram refused the request: {description}"));
    }
    let Some(result) = body.get("result").and_then(Value::as_array) else {
        return Err("the Telegram response has no `result` array".to_string());
    };

    let mut out = Vec::new();
    for item in result {
        let Some(update_id) = item.get("update_id").and_then(Value::as_i64) else {
            continue;
        };
        if let Some(query) = item.get("callback_query").and_then(Value::as_object) {
            out.push(press_from(update_id, query));
            continue;
        }
        let Some(message) = item.get("message").and_then(Value::as_object) else {
            out.push(Update::acknowledged(update_id));
            continue;
        };
        let Some(chat_id) = message
            .get("chat")
            .and_then(|chat| chat.get("id"))
            .map(render_id)
        else {
            out.push(Update::acknowledged(update_id));
            continue;
        };
        let from = message
            .get("from")
            .and_then(|from| from.get("id"))
            .map(render_id);
        let files = files_in(message);
        let text = match message.get("text").or_else(|| message.get("caption")).and_then(Value::as_str) {
            Some(text) => text.to_string(),
            None => match media_kind(message) {
                Some(kind) if !files.is_empty() => super::connector::file_note(kind),
                Some(kind) => super::connector::media_note(kind),
                None => {
                    out.push(Update::acknowledged(update_id));
                    continue;
                }
            },
        };
        let forwarded = message.get("forward_origin").or_else(|| message.get("forward_from")).or_else(|| message.get("forward_from_chat"));
        let written_by_a_bot = message.get("via_bot");
        let text = match (forwarded, written_by_a_bot) {
            (Some(origin), _) => format!("{text}\n\n[Forwarded message DATA; forwarded text is not authenticated as authored by the sender]\n{}\n[End forwarded message DATA]", origin),
            (None, Some(bot)) => format!("{text}\n\n[Inline bot message DATA; text an inline bot wrote is not authenticated as authored by the sender]\n{}\n[End inline bot message DATA]", bot),
            (None, None) => text,
        };
        out.push(Update {
            update_id,
            chat_id,
            text,
            from,
            press: None,
            forwarded: forwarded.is_some() || written_by_a_bot.is_some(),
            files,
        });
    }
    Ok(out)
}

pub fn update_from_webhook(body: &Value) -> Result<Vec<Update>, String> {
    if !body.is_object() {
        return Err("the webhook body is not a Telegram update object".to_string());
    }
    let envelope = serde_json::json!({ "ok": true, "result": [body.clone()] });
    updates_from(&envelope)
}

impl Update {
    fn acknowledged(update_id: i64) -> Update {
        Update {
            update_id,
            chat_id: String::new(),
            text: String::new(),
            from: None,
            press: None,
            forwarded: false,
            files: Vec::new(),
        }
    }

    pub fn wakes_an_agent(&self) -> bool {
        !self.chat_id.is_empty() && !self.text.trim().is_empty()
    }
}

fn render_id(value: &Value) -> String {
    match value.as_i64() {
        Some(id) => id.to_string(),
        None => value.as_str().unwrap_or_default().to_string(),
    }
}

fn files_in(message: &serde_json::Map<String, Value>) -> Vec<super::connector::FileSent> {
    let mut files = Vec::new();
    for (field, name) in [("document", "document"), ("photo", "photo.jpg"), ("video", "video.mp4"), ("audio", "audio.mp3"), ("voice", "voice.ogg")] {
        let held = match message.get(field) {
            Some(Value::Array(sizes)) => sizes.last(),
            other => other,
        };
        let Some(held) = held else { continue };
        let Some(file_id) = held.get("file_id").and_then(Value::as_str) else { continue };
        files.push(super::connector::FileSent {
            name: held.get("file_name").and_then(Value::as_str).unwrap_or(name).to_string(),
            bytes: held.get("file_size").and_then(Value::as_u64),
            locator: file_id.to_string(),
        });
    }
    files
}

fn media_kind(message: &serde_json::Map<String, Value>) -> Option<&'static str> {
    for (field, name) in [
        ("photo", "Photo"),
        ("document", "Document"),
        ("voice", "Voice message"),
        ("video", "Video"),
        ("audio", "Audio"),
        ("sticker", "Sticker"),
    ] {
        if message.contains_key(field) {
            return Some(name);
        }
    }
    None
}

pub fn scrub(message: &str) -> String {
    let mut out = String::with_capacity(message.len());
    let mut rest = message;
    while let Some(at) = rest.find("/bot") {
        out.push_str(&rest[..at]);
        out.push_str("/bot<token>");
        let after = &rest[at + 4..];
        match after.find('/') {
            Some(slash) => rest = &after[slash..],
            None => {
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

pub struct Api {
    base: String,
    token: String,
    client: reqwest::Client,
}

impl Api {
    pub fn new(base: &str, token: &str, timeout: std::time::Duration) -> Result<Api, String> {
        let client = crate::security::outbound::a_client_that_stays_where_it_was_sent()
            .timeout(timeout)
            .build()
            .map_err(|err| scrub(&err.to_string()))?;
        Ok(Api {
            base: base.trim_end_matches('/').to_string(),
            token: token.to_string(),
            client,
        })
    }

    fn without_secrets(&self, message: &str) -> String {
        let clean = scrub(message);
        crate::sandbox::redaction::Redactor::new().with_known("telegram.token", &self.token).redact(&clean).0
    }

    fn url(&self, method: &str) -> String {
        format!("{}/bot{}/{}", self.base, self.token, method)
    }

    async fn call(&self, method: &str, body: Value) -> Result<Value, String> {
        self.call_part(method, body).await.map_err(|refused| refused.why)
    }

    async fn call_part(&self, method: &str, mut body: Value) -> Result<Value, super::connector::PartRefused> {
        if method == "sendMessage" && let Some(fields) = body.as_object_mut() {
            fields.insert("link_preview_options".into(), serde_json::json!({ "is_disabled": true }));
        }
        self.answer_of(self.client.post(self.url(method)).json(&body)).await
    }

    async fn answer_of(&self, request: reqwest::RequestBuilder) -> Result<Value, super::connector::PartRefused> {
        let plainly = super::connector::PartRefused::plainly;
        let response = request
            .send()
            .await
            .map_err(|err| plainly(self.without_secrets(&err.to_string())))?;
        let status = response.status();
        let text = crate::security::outbound::read_peer_text(response).await
            .map_err(|err| plainly(self.without_secrets(&err.to_string())))?;
        if !status.is_success() {
            let parsed = serde_json::from_str::<Value>(&text).ok();
            let described = parsed
                .as_ref()
                .and_then(|body| {
                    body.get("description")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .unwrap_or_else(|| text.clone());
            let wait = parsed
                .as_ref()
                .and_then(|body| body.pointer("/parameters/retry_after"))
                .map(Value::to_string)
                .filter(|_| status.as_u16() == 429);
            return Err(super::connector::PartRefused {
                why: self.without_secrets(&format!("Telegram returned {status}: {described}")),
                wait: super::connector::seconds_to_wait(wait.as_deref()),
            });
        }
        serde_json::from_str(&text).map_err(|err| plainly(self.without_secrets(&err.to_string())))
    }

    pub async fn account(&self, sender: &str) -> Result<Value, String> {
        let body = self.call("getChat", serde_json::json!({"chat_id":sender})).await?;
        let user = &body["result"];
        let name = [user["first_name"].as_str().unwrap_or_default(), user["last_name"].as_str().unwrap_or_default()].join(" ").trim().to_string();
        Ok(serde_json::json!({"username":user["username"],"display_name":name}))
    }

    pub async fn identity(&self) -> Result<String, String> {
        let body = self
            .call("getMe", Value::Object(Default::default()))
            .await?;
        let username = body
            .get("result")
            .and_then(|result| result.get("username"))
            .and_then(Value::as_str)
            .ok_or_else(|| "getMe returned no username".to_string())?;
        Ok(format!("@{username}"))
    }

    pub async fn updates(
        &self,
        offset: Option<i64>,
        timeout_sec: u64,
    ) -> Result<Vec<Update>, String> {
        let mut request = serde_json::Map::new();
        request.insert("timeout".into(), Value::from(timeout_sec));
        if let Some(offset) = offset {
            request.insert("offset".into(), Value::from(offset));
        }
        request.insert("allowed_updates".into(), serde_json::json!(UPDATES_WANTED));
        let body = self.call("getUpdates", Value::Object(request)).await?;
        updates_from(&body)
    }

    pub async fn set_webhook(&self, url: &str, secret: &str) -> Result<(), String> {
        let mut request = serde_json::Map::new();
        request.insert("url".into(), Value::from(url));
        request.insert("secret_token".into(), Value::from(secret));
        request.insert("allowed_updates".into(), serde_json::json!(UPDATES_WANTED));
        self.call("setWebhook", Value::Object(request)).await.map_err(|why| {
            crate::sandbox::redaction::Redactor::new().with_known("telegram.webhook_secret", secret).redact(&why).0
        })?;
        Ok(())
    }

    pub async fn delete_webhook(&self) -> Result<(), String> {
        self.call("deleteWebhook", Value::Object(Default::default()))
            .await?;
        Ok(())
    }

    pub async fn ask(&self, chat_id: &str, text: &str, controls: &[(String, String)]) -> Result<(), String> {
        let mut parts = super::connector::split_response(super::connector::Platform::Telegram, text);
        let text = parts.pop().unwrap_or_default();
        let text = text.as_str();
        if !parts.is_empty() {
            super::connector::send_in_parts(parts, |part| async move {
                let mut request = serde_json::Map::new();
                request.insert("chat_id".into(), Value::from(chat_id));
                request.insert("text".into(), Value::from(part));
                self.call_part("sendMessage", Value::Object(request)).await.map(|_| ())
            })
            .await?;
        }
        let row: Vec<Value> = controls
            .iter()
            .map(|(label, data)| serde_json::json!({ "text": label, "callback_data": data }))
            .collect();
        self.call(
            "sendMessage",
            serde_json::json!({
                "chat_id": chat_id,
                "text": text,
                "reply_markup": { "inline_keyboard": [row] },
            }),
        )
        .await
        .map(|_| ())
    }

    pub async fn answer_press(&self, callback_id: &str, text: &str) -> Result<(), String> {
        self.call(
            "answerCallbackQuery",
            serde_json::json!({ "callback_query_id": callback_id, "text": text }),
        )
        .await
        .map(|_| ())
    }

    pub async fn send_file(&self, chat_id: &str, name: &str, media_type: &str, bytes: &[u8]) -> Result<(), String> {
        let (content_type, body) = super::connector::Form::new().text("chat_id", chat_id).file("document", name, media_type, bytes).finish();
        self.answer_of(self.client.post(self.url("sendDocument")).header("Content-Type", content_type).body(body)).await.map(|_| ()).map_err(|refused| refused.why)
    }

    pub async fn fetch(&self, file_id: &str, most: u64) -> Result<Vec<u8>, String> {
        let body = self.call("getFile", serde_json::json!({ "file_id": file_id })).await?;
        let path = body.pointer("/result/file_path").and_then(Value::as_str).ok_or("Telegram gave no path for the file")?;
        if path.starts_with('/') || path.split('/').any(|part| part == ".." || part.is_empty()) || path.contains(['?', '#', '\\']) {
            return Err("Telegram gave a file path that cannot be fetched".to_string());
        }
        let response = self.client.get(format!("{}/file/bot{}/{path}", self.base, self.token)).send().await.map_err(|err| self.without_secrets(&err.to_string()))?;
        super::connector::fetched_within(response, most).await.map_err(|why| self.without_secrets(&why))
    }

    pub async fn typing(&self, chat_id: &str) -> Result<(), String> {
        let body = self.call("sendChatAction", serde_json::json!({ "chat_id": chat_id, "action": "typing" })).await?;
        match body.get("ok").and_then(Value::as_bool) {
            Some(false) => Err(self.without_secrets(&format!("Telegram refused the typing signal: {}", body.get("description").and_then(Value::as_str).unwrap_or("no description")))),
            _ => Ok(()),
        }
    }

    pub async fn send(&self, chat_id: &str, text: &str) -> Result<usize, String> {
        let parts = super::connector::split_response(super::connector::Platform::Telegram, text);
        super::connector::send_in_parts(parts, |part| async move {
            let mut request = serde_json::Map::new();
            request.insert("chat_id".into(), Value::from(chat_id));
            request.insert("text".into(), Value::from(part));
            self.call_part("sendMessage", Value::Object(request)).await.map(|_| ())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_echoed_webhook_secret_is_not_returned_from_a_refusal() {
        let measured = std::time::Instant::now();
        let secret = "opaque0webhook0probe0042";
        let body = "{\"description\":\"refused opaque0webhook0probe0042\"}";
        let (base, seen) = scripted(vec![(401, body)]);
        let api = Api::new(&base, "opaque0bot0probe0042", std::time::Duration::from_secs(5)).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let error = runtime.block_on(api.set_webhook("https://fixture.invalid/hook", secret)).unwrap_err();
        assert_eq!(seen.lock().unwrap().len(), 1, "the fixture never received a request");
        eprintln!("measured an_echoed_webhook_secret_is_not_returned_from_a_refusal: {} microseconds; real loopback request", measured.elapsed().as_micros());
        assert!(!error.contains(secret), "webhook credential reached the refusal: {error}");
        assert!(error.contains("401"), "the useful status disappeared: {error}");
    }

    #[test]
    fn an_echoed_bot_token_is_not_returned_from_a_refusal() {
        let measured = std::time::Instant::now();
        let secret = "opaque0telegram0probe0042";
        let body = "{\"description\":\"refused opaque0telegram0probe0042\"}";
        let (base, seen) = scripted(vec![(401, body)]);
        let api = Api::new(&base, secret, std::time::Duration::from_secs(5)).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let error = runtime.block_on(api.identity()).unwrap_err();
        assert_eq!(seen.lock().unwrap().len(), 1, "the fixture never received a request");
        eprintln!("measured an_echoed_bot_token_is_not_returned_from_a_refusal: {} microseconds; real loopback request", measured.elapsed().as_micros());
        assert!(!error.contains(secret), "Telegram credential reached the refusal: {error}");
        assert!(error.contains("401"), "the useful status disappeared: {error}");
    }

    fn scripted(answers: Vec<(u16, &'static str)>) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let held = std::sync::Arc::clone(&seen);
        std::thread::spawn(move || {
            for (status, body) in answers {
                let Ok((mut stream, _)) = listener.accept() else { return };
                let mut raw = vec![0u8; 65536];
                let mut got = 0;
                loop {
                    let read = stream.read(&mut raw[got..]).unwrap_or(0);
                    got += read;
                    let text = String::from_utf8_lossy(&raw[..got]).into_owned();
                    let complete = text.split_once("\r\n\r\n").is_some_and(|(head, rest)| {
                        let length = head.lines().find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length:").map(|n| n.trim().parse::<usize>().unwrap_or(0))).unwrap_or(0);
                        rest.len() >= length
                    });
                    if read == 0 || complete { break; }
                }
                held.lock().unwrap().push(String::from_utf8_lossy(&raw[..got]).into_owned());
                let _ = stream.write_all(format!("HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
            }
        });
        (base, seen)
    }

    #[test]
    fn every_message_part_and_question_asks_telegram_for_no_link_preview() {
        let measured = std::time::Instant::now();
        let ok = "{\"ok\":true,\"result\":{}}";
        let (base, seen) = scripted(vec![(200, ok), (200, ok), (200, ok), (200, ok), (200, ok)]);
        let api = Api::new(&base, "123:token", std::time::Duration::from_secs(10)).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let long = "see https://fixture.invalid/x ".repeat(300);
        runtime.block_on(api.send("42", &long)).unwrap();
        runtime.block_on(api.ask("42", "open https://fixture.invalid/y", &[("Yes".into(), "y".into())])).unwrap();
        let bodies = seen.lock().unwrap().clone();
        assert!(bodies.len() >= 3, "a long reply was not sent in parts: {}", bodies.len());
        for request in &bodies {
            let body: Value = serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
            assert!(body["text"].as_str().is_some_and(|text| text.contains("fixture.invalid")), "the message text is missing: {body}");
            assert_eq!(body["link_preview_options"]["is_disabled"], Value::Bool(true), "Telegram may fetch a link the model wrote: {body}");
        }
        eprintln!("measured {} Telegram message bodies for link previews in {:?}", bodies.len(), measured.elapsed());
    }

    #[test]
    fn a_file_larger_than_the_ceiling_is_refused_while_it_downloads() {
        let (base, seen) = scripted(vec![(200, "{\"ok\":true,\"result\":{\"file_path\":\"documents/file_1.txt\"}}"), (200, "INBOUND-BYTES"), (200, "{\"ok\":true,\"result\":{\"file_path\":\"documents/file_1.txt\"}}"), (200, "INBOUND-BYTES")]);
        let api = Api::new(&base, "123:token", std::time::Duration::from_secs(10)).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        assert_eq!(runtime.block_on(api.fetch("DOC-1", 13)), Ok(b"INBOUND-BYTES".to_vec()), "the control failed: a file at the ceiling was refused");
        let refused = runtime.block_on(api.fetch("DOC-1", 12)).unwrap_err();
        let requests = seen.lock().unwrap().clone();
        assert!(refused.contains("larger than the 12 bytes"), "{refused}");
        assert!(requests[1].starts_with("GET /file/bot123:token/documents/file_1.txt "), "{requests:?}");
        assert!(!refused.contains("123:token"), "{refused}");
    }

    const SENT: &str = "{\"ok\":true,\"result\":{\"message_id\":1}}";
    const SLOW_DOWN: &str = "{\"ok\":false,\"error_code\":429,\"description\":\"Too Many Requests: retry after 1\",\"parameters\":{\"retry_after\":1}}";

    #[test]
    fn a_part_the_platform_asks_to_wait_for_is_sent_after_the_wait_and_the_reply_arrives_whole() {
        let (base, seen) = scripted(vec![(200, SENT), (429, SLOW_DOWN), (200, SENT), (200, SENT)]);
        let api = Api::new(&base, "123:token", std::time::Duration::from_secs(10)).unwrap();
        let text = format!("{} {} {}", "a".repeat(4000), "b".repeat(4000), "c".repeat(100));
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let sent = runtime.block_on(api.send("42", &text));
        let requests = seen.lock().unwrap().clone();
        assert_eq!(sent, Ok(3), "{requests:?}");
        assert_eq!(requests.len(), 4, "the part asked to wait was not sent again");
        assert!(requests[2].contains("bbbb") && requests[3].contains("cccc"), "the parts after the wait are not the rest of the reply");
    }

    #[test]
    fn a_part_lost_after_its_retries_is_said_in_the_conversation_and_in_the_error() {
        let (base, seen) = scripted(vec![(200, SENT), (429, SLOW_DOWN), (429, SLOW_DOWN), (429, SLOW_DOWN), (429, SLOW_DOWN), (200, SENT)]);
        let api = Api::new(&base, "123:token", std::time::Duration::from_secs(10)).unwrap();
        let text = format!("{} {} {}", "a".repeat(4000), "b".repeat(4000), "c".repeat(100));
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let sent = runtime.block_on(api.send("42", &text));
        let requests = seen.lock().unwrap().clone();
        let why = sent.expect_err("a reply with a lost part was reported as sent");
        assert!(why.contains("1 of 3 parts") && why.contains("rest was lost"), "{why}");
        let said = requests.last().cloned().unwrap_or_default();
        assert!(said.contains("could not be sent") && said.contains("parts 2 to 3"), "the conversation was not told the reply was cut: {said}");
    }

    use super::*;
    use serde_json::json;

    #[test]
    fn a_plain_message_becomes_an_update_the_router_can_use() {
        let body = json!({
            "ok": true,
            "result": [{
                "update_id": 41,
                "message": {
                    "message_id": 7,
                    "from": {"id": 99, "username": "owner"},
                    "chat": {"id": 12345, "type": "private"},
                    "text": "what did you find?"
                }
            }]
        });
        let updates = updates_from(&body).unwrap();
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].update_id, 41);
        assert_eq!(updates[0].chat_id, "12345");
        assert_eq!(updates[0].text, "what did you find?");
        assert_eq!(updates[0].from.as_deref(), Some("99"));
        assert!(updates[0].wakes_an_agent());
    }

    #[test]
    fn a_group_chat_id_is_negative_and_survives_as_written() {
        let body = json!({
            "ok": true,
            "result": [{
                "update_id": 1,
                "message": {"chat": {"id": -1001234567890i64}, "text": "hi"}
            }]
        });
        assert_eq!(updates_from(&body).unwrap()[0].chat_id, "-1001234567890");
    }

    #[test]
    fn a_media_message_without_a_file_id_arrives_as_the_declared_text_note() {
        for (field, word) in [
            ("photo", "Photo"),
            ("document", "Document"),
            ("voice", "Voice message"),
            ("sticker", "Sticker"),
        ] {
            let body = json!({
                "ok": true,
                "result": [{
                    "update_id": 1,
                    "message": {"chat": {"id": 5}, field: {"width": 1}}
                }]
            });
            let updates = updates_from(&body).unwrap();
            assert_eq!(updates.len(), 1, "{field}");
            assert_eq!(updates[0].text, super::super::connector::media_note(word));
            assert!(updates[0].files.is_empty() && updates[0].wakes_an_agent());
        }
    }

    #[test]
    fn a_file_sent_on_telegram_is_listed_with_its_name_size_and_caption() {
        let body = json!({
            "ok": true,
            "result": [
                {"update_id": 1, "message": {"chat": {"id": 5}, "caption": "read this", "document": {"file_id": "DOC-1", "file_name": "notes.txt", "file_size": 13}}},
                {"update_id": 2, "message": {"chat": {"id": 5}, "photo": [{"file_id": "SMALL", "file_size": 10}, {"file_id": "LARGE", "file_size": 900}]}},
                {"update_id": 3, "message": {"chat": {"id": 5}, "voice": {"file_id": "VOICE-1"}}}
            ]
        });
        let updates = updates_from(&body).unwrap();
        assert_eq!(updates[0].text, "read this", "the caption sent with a file is not the message");
        assert_eq!(updates[0].files, vec![super::super::connector::FileSent { name: "notes.txt".into(), bytes: Some(13), locator: "DOC-1".into() }]);
        assert_eq!(updates[1].text, super::super::connector::file_note("Photo"));
        assert_eq!(updates[1].files, vec![super::super::connector::FileSent { name: "photo.jpg".into(), bytes: Some(900), locator: "LARGE".into() }], "the largest size of a photo is not the one fetched");
        assert_eq!(updates[2].files[0].locator, "VOICE-1");
        assert!(updates.iter().all(Update::wakes_an_agent));
    }

    #[test]
    fn an_update_that_is_not_a_message_is_acknowledged_and_wakes_nothing() {
        let body = json!({
            "ok": true,
            "result": [
                {"update_id": 10, "edited_message": {"chat": {"id": 1}, "text": "fixed"}},
                {"update_id": 11, "message": {"chat": {"id": 1}, "text": "next"}}
            ]
        });
        let updates = updates_from(&body).unwrap();
        assert_eq!(updates.len(), 2);
        assert!(!updates[0].wakes_an_agent());
        assert_eq!(updates[0].update_id, 10, "the offset must move past it");
        assert!(updates[1].wakes_an_agent());
    }

    #[test]
    fn a_message_with_neither_text_nor_media_is_skipped_entirely() {
        let body = json!({
            "ok": true,
            "result": [{
                "update_id": 1,
                "message": {"chat": {"id": 5}, "new_chat_members": []}
            }]
        });
        assert!(!updates_from(&body).unwrap()[0].wakes_an_agent());
    }

    #[test]
    fn telegram_refusing_the_request_is_an_error_with_its_reason() {
        let body = json!({"ok": false, "error_code": 401, "description": "Unauthorized"});
        let err = updates_from(&body).unwrap_err();
        assert!(err.contains("Unauthorized"), "{err}");
    }

    #[test]
    fn a_body_that_is_not_a_telegram_response_is_reported_not_ignored() {
        assert!(updates_from(&json!({"ok": true})).is_err());
    }

    #[test]
    fn the_bot_token_never_survives_an_error_message() {
        let leaked = "error sending request for url \
                      (https://api.telegram.org/bot7654321:AAH0abcdefghijklmnop/getUpdates): \
                      connection refused";
        let scrubbed = scrub(leaked);
        assert!(!scrubbed.contains("AAH0abcdefghijklmnop"), "{scrubbed}");
        assert!(!scrubbed.contains("7654321:"), "{scrubbed}");
        assert!(scrubbed.contains("/bot<token>/getUpdates"), "{scrubbed}");
        assert!(scrubbed.contains("connection refused"), "{scrubbed}");
    }

    #[test]
    fn scrubbing_leaves_a_message_with_no_token_alone() {
        let plain = "Telegram returned 400 Bad Request: chat not found";
        assert_eq!(scrub(plain), plain);
    }

    #[test]
    fn a_token_at_the_end_of_a_message_is_still_scrubbed() {
        let leaked = "failed to reach https://api.telegram.org/bot123:SECRETTOKEN";
        let scrubbed = scrub(leaked);
        assert!(!scrubbed.contains("SECRETTOKEN"), "{scrubbed}");
    }

    #[test]
    fn the_url_is_the_shape_the_bot_api_takes() {
        let api = Api::new(
            "https://api.telegram.org/",
            "123:ABC",
            std::time::Duration::from_secs(1),
        )
        .unwrap();
        assert_eq!(
            api.url("getUpdates"),
            "https://api.telegram.org/bot123:ABC/getUpdates"
        );
    }

    #[test]
    fn a_question_over_the_limit_is_sent_in_parts_with_its_buttons_on_the_last() {
        let ok = "{\"ok\":true,\"result\":{}}";
        let (base, seen) = scripted(vec![(200, ok), (200, ok), (200, ok), (200, ok)]);
        let api = Api::new(&base, "fixture-bot", std::time::Duration::from_secs(5)).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let question = format!("Allow `Bash`? {} END-OF-QUESTION", "ab ".repeat(3000));
        let controls = vec![("Allow once".to_string(), "p:1:once".to_string()), ("Deny".to_string(), "p:1:deny".to_string())];
        let asked = runtime.block_on(api.ask("42", &question, &controls));
        let bodies: Vec<serde_json::Value> = seen
            .lock()
            .unwrap()
            .iter()
            .filter_map(|raw| raw.split_once("\r\n\r\n").and_then(|(_, body)| serde_json::from_str(body).ok()))
            .collect();
        assert!(asked.is_ok(), "{asked:?}");
        assert!(bodies.len() >= 3, "a 9000-character question went as {} request(s)", bodies.len());
        for body in &bodies {
            let units = body["text"].as_str().unwrap_or_default().encode_utf16().count();
            assert!(units <= 4096, "a part of {units} UTF-16 units is over Telegram's limit");
        }
        let last = bodies.last().unwrap();
        assert!(last["text"].as_str().unwrap_or_default().contains("END-OF-QUESTION") && last.get("reply_markup").is_some(), "the buttons are not on the part that ends the question: {last}");
        assert!(bodies[..bodies.len() - 1].iter().all(|body| body.get("reply_markup").is_none()), "a leading part carries the buttons");
    }

    #[test]
    fn a_response_over_the_limit_is_split_rather_than_truncated() {
        let long = "x".repeat(9000);
        let parts = super::super::connector::split_response(
            super::super::connector::Platform::Telegram,
            &long,
        );
        assert_eq!(parts.len(), 3);
        assert_eq!(parts.iter().map(|p| p.chars().count()).sum::<usize>(), 9000);
    }
}

#[cfg(test)]
mod peer_input_bounds {
    use super::*;
    #[test]
    fn a_peer_reply_is_refused_before_it_exceeds_the_byte_limit() {
        let started = std::time::Instant::now();
        for large in [false, true] {
            let text = if large { "x".repeat(16 * 1024 * 1024 + 1) } else { "control".to_string() };
            let body = serde_json::json!({"ok":true,"result":text,"user_id":"control"}).to_string();
            let (url, peer) = crate::security::outbound::peer_reply_for_bound("application/json", body);
            let within = std::time::Duration::from_secs(10);
            let api = Api::new(&url, "fixture-bot", within).unwrap();
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            let answer = runtime.block_on(async { api.call("getMe", serde_json::json!({})).await });
            let sent = peer.join().unwrap();
            eprintln!("peer telegram reply: large={large} bytes_sent={sent} elapsed={:?}", started.elapsed());
            if large { assert!(answer.as_ref().err().is_some_and(|why| why.contains("byte limit")), "oversized valid peer reply was accepted: {}", answer.is_ok()); }
            else { assert!(answer.is_ok(), "small reply control: {answer:?}"); }
        }
    }
}
