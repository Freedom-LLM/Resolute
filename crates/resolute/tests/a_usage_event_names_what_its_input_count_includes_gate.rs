mod common;

use common::Fixture;

#[test]
fn counted_turns_name_the_input_scope_without_relabeling_unmarked_turns() {
    let fixture = Fixture::new("usage-scope");
    let layout = resolute::storage::Layout::at(fixture.home());
    let mut session = resolute::session::live::LiveSession::start(&layout, Default::default(), 4096, fixture.project().to_str().unwrap(), "test/model", Default::default(), None, None, None, None).unwrap();
    let unmarked = serde_json::json!({"turn": 1, "content": "Earlier reply.", "finish_reason": "stop", "tokens_in": 42, "tokens_out": 7, "cached_tokens": 40, "cache_write_tokens": 8, "latency_ms": 1, "storage": "inline"});
    session.record("model_turn", unmarked.as_object().unwrap().clone()).unwrap();
    let raw = serde_json::json!({"input_tokens": 42, "cache_read_input_tokens": 40, "cache_creation_input_tokens": 8, "output_tokens": 7});
    let mut anthropic = resolute::gateway::anthropic::Mapper::new();
    anthropic.frame(Some("message_start"), &serde_json::json!({"message": {"usage": {"input_tokens": 42, "cache_read_input_tokens": 40, "cache_creation_input_tokens": 8}}}).to_string()).unwrap();
    anthropic.frame(Some("message_delta"), &serde_json::json!({"usage": {"output_tokens": 7}}).to_string()).unwrap();
    let counted = anthropic.finish(1).unwrap();
    session.model_turn(Some("Current reply."), &[], "stop", counted.usage, counted.usage_object.as_ref(), false, 1).unwrap();
    session.model_turn(Some("Uncounted reply."), &[], "stop", None, None, false, 1).unwrap();
    let mut openai = resolute::gateway::openai::Mapper::new();
    let openai_raw = serde_json::json!({"prompt_tokens": 90, "completion_tokens": 7, "prompt_tokens_details": {"cached_tokens": 40}});
    openai.frame(&serde_json::json!({"choices": [], "usage": openai_raw}).to_string()).unwrap();
    let counted = openai.finish(1).unwrap();
    session.model_turn(Some("Other adapter reply."), &[], "stop", counted.usage, counted.usage_object.as_ref(), false, 1).unwrap();
    let turns: Vec<_> = session.events().into_iter().filter(|event| event.event_type == "model_turn").collect();
    assert_eq!(turns.len(), 4);
    assert!(!turns[3].payload.contains_key("tokens_in_scope"), "an OpenAI-mapped turn claimed an input-count meaning its adapter did not establish: {:?}", turns[3].payload);
    assert_eq!(turns[3].payload["usage"], openai_raw);
    assert_eq!(turns[1].payload.get("tokens_in_scope").and_then(serde_json::Value::as_str), Some("prompt_including_cache"), "the counted turn carries no input-count meaning: {:?}", turns[1].payload);
    let reread = resolute::session::reading::of_session(&layout, session.id()).unwrap();
    let unmarked_on_disk = reread.events.iter().find(|event| event.event_type == "model_turn").expect("the control failed: the unmarked turn is not in the log read back from disk");
    assert_eq!(unmarked_on_disk.payload["content"], "Earlier reply.", "the control failed: the first turn read back is not the unmarked one this row wrote");
    assert!(!unmarked_on_disk.payload.contains_key("tokens_in_scope"), "reading the log back relabeled a turn that was written with no input-count meaning: {:?}", unmarked_on_disk.payload);
    assert!(!turns[0].payload.contains_key("tokens_in_scope"), "the session's own read relabeled a turn written with no input-count meaning: {:?}", turns[0].payload);
    assert!(!turns[2].payload.contains_key("tokens_in_scope"), "an uncounted turn was given an input-count meaning: {:?}", turns[2].payload);
    assert_eq!(turns[0].payload["tokens_in"], 42);
    assert_eq!(turns[1].payload["tokens_in"], 90);
    assert_eq!(turns[1].payload["usage"], raw);
    for turn in &turns {
        assert!(resolute::events::validate(turn).is_ok());
    }
    eprintln!("one unmarked, one scoped, one uncounted and one OpenAI-mapped turn were read from the event log");
}
