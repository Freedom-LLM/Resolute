mod common;

use resolute::gateway::{BackendAdapter, CompletionRequest, StreamChunk};
use tokio_stream::StreamExt;

#[tokio::test]
async fn fallback_records_keep_the_http_status_that_actually_arrived() {
    let mut lost = Vec::new();
    for status in [500, 501, 505] {
        let provider = common::FakeProvider::start(vec![common::Reply::Failure {
            status,
            body: "fixture provider cannot serve this request".into(),
        }]);
        let adapter = resolute::gateway::openai::Adapter::new(provider.base_url(), None, 3).unwrap();
        let mut request = CompletionRequest::new("fixture/model", Vec::new());
        request.stream = true;
        let mut stream = adapter.complete(request);
        let error = loop {
            match stream.next().await {
                Some(Err(error)) => break error,
                Some(Ok(StreamChunk::Completion(_))) => panic!("error response completed"),
                Some(Ok(_)) => {}
                None => panic!("no error"),
            }
        };
        let attempt = resolute::gateway::fallback::Attempt::of("fixture/model", &error).unwrap();
        let payload = resolute::gateway::fallback::chain_exhausted_payload("fixture/model", &[attempt]);
        eprintln!("wire={status} class={} event_attempt={}", error.kind(), payload["attempted"]);
        if payload["attempted"][0]["http_status"] != status {
            lost.push(status);
        }
        if matches!(status, 501 | 505) {
            assert_eq!(error.kind(), "backend_error");
            let policy = resolute::gateway::fallback::policy_for(&error);
            assert_eq!(policy.retries, 0);
            assert!(policy.may_fall_back);
        }
        assert_eq!(provider.requests().len(), 1);
    }
    assert!(lost.is_empty(), "fallback attempt lost actual HTTP statuses {lost:?}");
}
