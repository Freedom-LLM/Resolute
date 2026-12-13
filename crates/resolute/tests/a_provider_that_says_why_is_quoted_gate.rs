use resolute::gateway::error::AdapterError;

fn rendered(err: &AdapterError) -> String {
    format!("{err:?}")
}

const SAID: &str = "the provider ran out of room";

#[test]
fn every_stream_parser_carries_what_the_provider_said_about_its_own_failure() {
    let mut openai = resolute::gateway::openai::Mapper::new();
    let from_openai = openai
        .frame(&format!(
            "{{\"error\":{{\"message\":\"{SAID}\",\"type\":\"server_error\"}}}}"
        ))
        .expect_err("a frame reporting an error is not a turn that went well");

    let mut gemini = resolute::gateway::gemini::Mapper::new();
    let from_gemini = gemini
        .chunk(&format!(
            "{{\"error\":{{\"code\":500,\"message\":\"{SAID}\"}}}}"
        ))
        .expect_err("a chunk reporting an error is not a turn that went well");

    let mut anthropic = resolute::gateway::anthropic::Mapper::new();
    let from_anthropic = anthropic
        .frame(
            Some("error"),
            &format!(
                "{{\"type\":\"error\",\"error\":{{\"type\":\"api_error\",\"message\":\"{SAID}\"}}}}"
            ),
        )
        .expect_err("an error event is not a turn that went well");

    for (adapter, err) in [
        ("openai", from_openai),
        ("gemini", from_gemini),
        ("anthropic", from_anthropic),
    ] {
        let said = rendered(&err);
        assert!(
            said.contains(SAID),
            "the {adapter} stream parser threw away what the provider said about its \
             own failure and reported its own reading instead: {said}"
        );
        assert!(
            !said.contains("ParseError"),
            "the {adapter} stream parser reported a provider failure as a failure to \
             read the provider: {said}"
        );
    }
}

#[test]
fn a_provider_error_is_classified_the_way_the_same_error_over_http_would_be() {
    let mut mapper = resolute::gateway::openai::Mapper::new();
    for (frame, expected) in [
        (
            format!("{{\"error\":{{\"code\":429,\"message\":\"{SAID}\"}}}}"),
            "RateLimitError",
        ),
        (
            format!("{{\"error\":{{\"code\":401,\"message\":\"{SAID}\"}}}}"),
            "AuthError",
        ),
        (
            format!("{{\"error\":{{\"type\":\"invalid_request_error\",\"message\":\"{SAID}\"}}}}"),
            "InvalidRequest",
        ),
        (
            format!("{{\"error\":{{\"message\":\"{SAID}\"}}}}"),
            "BackendError",
        ),
    ] {
        let said = rendered(&mapper.frame(&frame).expect_err("an error frame refuses"));
        assert!(
            said.starts_with(expected),
            "a provider error carrying that code or type decides retry and fallback, so \
             it has to be the decision the same error over HTTP gets: wanted \
             {expected}, got {said}"
        );
    }
}

#[test]
fn a_frame_that_carries_nothing_this_build_reads_does_not_end_the_turn() {
    let mut mapper = resolute::gateway::openai::Mapper::new();
    let chunks = mapper
        .frame("{\"id\":\"a\",\"object\":\"chat.completion.chunk\"}")
        .expect("a frame with no content cannot be losing content");
    assert!(chunks.is_empty(), "{chunks:?}");
}

#[test]
fn control_a_frame_this_build_cannot_read_at_all_is_still_refused() {
    let mut mapper = resolute::gateway::openai::Mapper::new();
    let said = rendered(
        &mapper
            .frame("{not json at all")
            .expect_err("an unreadable frame refuses"),
    );
    assert!(said.contains("ParseError"), "{said}");
}

#[test]
fn control_an_ordinary_frame_still_carries_its_content() {
    let mut mapper = resolute::gateway::openai::Mapper::new();
    let chunks = mapper
        .frame("{\"choices\":[{\"delta\":{\"content\":\"hello\"}}]}")
        .expect("an ordinary frame");
    assert!(
        format!("{chunks:?}").contains("hello"),
        "the error handling swallowed an ordinary frame: {chunks:?}"
    );
}
