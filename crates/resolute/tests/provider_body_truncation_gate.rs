mod common;

use std::io::Write;
use std::time::Duration;
use resolute::gateway::{self, AdapterId, CompletionRequest, Message, Role, StreamChunk};
use tokio_stream::StreamExt;

fn server(body: String, missing: usize) -> (String, std::thread::JoinHandle<()>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let worker = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        assert!(common::read_http_request(&mut socket).is_some());
        write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len() + missing, body).unwrap();
        socket.flush().unwrap();
    });
    (format!("http://{address}"), worker)
}

fn opening(adapter: AdapterId) -> &'static str {
    match adapter {
        AdapterId::AnthropicNative => "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Started\"}}\n\n",
        _ => "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Started\"}}]}\n\n",
    }
}

#[tokio::test]
async fn truncated_http_bodies_keep_the_network_retry_policy() {
    let mut wrong = Vec::new();
    for id in [AdapterId::OpenAiCompat, AdapterId::LlamaCpp, AdapterId::AnthropicNative] {
        for tail in ["", "data: {\"choices\":[{\"delta\":{\"tool_calls\":[", "data: {\"truncated\":\"é"] {
            for missing in [0, 50] {
                let (url, worker) = server(format!("{}{tail}", opening(id)), missing);
                let adapter = gateway::construct_adapter(id, url, None, 3).unwrap();
                let mut request = CompletionRequest::new("fixture", vec![Message::new(Role::User, "test")]);
                request.stream = true;
                let mut stream = adapter.complete(request);
                let mut text = String::new();
                let mut errors = Vec::new();
                while let Some(chunk) = stream.next().await {
                    match chunk {
                        Ok(StreamChunk::TextDelta(delta)) => text.push_str(&delta),
                        Err(error) => errors.push(error),
                        Ok(StreamChunk::Completion(_)) => panic!("an incomplete response became a completion"),
                        _ => {}
                    }
                }
                worker.join().unwrap();
                assert_eq!(text, "Started");
                assert_eq!(errors.len(), 1);
                let policy = gateway::fallback::policy_for(&errors[0]);
                eprintln!("{} missing={missing} tail={}: {}; retries={}", id.as_str(), tail.len(), errors[0], policy.retries);
                if missing > 0 && (policy.retries == 0 || !policy.may_fall_back) {
                    wrong.push(format!("{} tail={}", id.as_str(), tail.len()));
                }
            }
        }
        let (url, worker) = server(format!("{}data: {{\n\n", opening(id)), 0);
        let adapter = gateway::construct_adapter(id, url, None, 3).unwrap();
        let mut request = CompletionRequest::new("fixture", vec![Message::new(Role::User, "test")]);
        request.stream = true;
        let mut stream = adapter.complete(request);
        let mut errors = Vec::new();
        while let Some(chunk) = stream.next().await {
            if let Err(error) = chunk { errors.push(error); }
        }
        worker.join().unwrap();
        assert_eq!(errors.len(), 1);
        assert_eq!(gateway::fallback::policy_for(&errors[0]).retries, 0, "complete malformed protocol data must stay terminal");
    }
    assert!(wrong.is_empty(), "transport truncation became a terminal parse error: {wrong:?}");
}
