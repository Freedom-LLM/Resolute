mod common;
use serde_json::Value;
use resolute::storage::Layout;

fn run(fixture: &common::Fixture, usage: Option<(u64, u64)>) -> String {
    serve(fixture, common::Reply::TextUsage { content: "Complete.".into(), usage })
}
fn serve(fixture: &common::Fixture, reply: common::Reply) -> String {
    let provider = common::FakeProvider::start(vec![reply]);
    fixture.write_config(&format!("[model]\nbackend = \"openai\"\nid = \"{}\"\nbase_url = \"{}\"\n", common::MODEL_ID, provider.base_url()));
    let result = fixture.cli(&["run", "--no-setup", "--max-turns", "1", "Say complete."]);
    assert!(result.ok, "{}", result.all());
    let layout = Layout::at(fixture.home());
    std::fs::read_dir(layout.sessions()).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).max_by_key(|id| layout.session_events(id).metadata().unwrap().modified().unwrap()).unwrap()
}
fn model_event(fixture: &common::Fixture, id: &str) -> Value {
    let events = std::fs::read_to_string(Layout::at(fixture.home()).session_events(id)).unwrap();
    events.lines().map(|line| serde_json::from_str::<Value>(line).unwrap()).find(|event| event["type"] == "model_turn").unwrap()
}
#[test]
fn a_real_run_distinguishes_unreported_usage_from_reported_zero() {
    for usage in [None, Some((0, 0)), Some((9, 3))] {
        let fixture = common::Fixture::new("usage-presence");
        let id = run(&fixture, usage);
        let event = model_event(&fixture, &id);
        assert_eq!(event["payload"].get("tokens_in").and_then(Value::as_u64), usage.map(|(input, _)| input));
        assert_eq!(event["payload"].get("tokens_out").and_then(Value::as_u64), usage.map(|(_, output)| output));
        let result = fixture.cli(&["usage", &id, "--json"]);
        println!("$ resolute usage {id} --json\n{}", result.all());
        assert!(result.ok, "{}", result.all());
        let json: Value = serde_json::from_str(&result.stdout).unwrap();
        assert_eq!(json["categories"]["session"]["total_tokens"].as_u64(), usage.map(|(input, output)| input + output));
        assert_eq!(json["categories"]["session"]["prompt_tokens"].as_u64(), usage.map(|(input, _)| input));
        assert_eq!(json["categories"]["session"]["completion_tokens"].as_u64(), usage.map(|(_, output)| output));
        let text = fixture.cli(&["usage", &id]);
        println!("{}", text.all());
        match usage {
            Some((input, output)) => assert!(text.all().contains(&format!("Total tokens: {}", input + output))),
            None => {
                for line in ["Prompt tokens", "Completion tokens", "Total tokens"] {
                    assert!(
                        text.all().contains(&format!("{line}: not reported")),
                        "`{line}` reads as a count for a turn the provider said nothing about:\n{}",
                        text.all()
                    );
                }
            }
        }
        let reading = resolute::session::reading::of_session(&Layout::at(fixture.home()), &id).unwrap();
        let chronicle = resolute::chronicle::turns::assemble_run(&id, &reading.events, 0, resolute::chronicle::turns::Window::whole());
        let view = resolute::chronicle::turns::to_json(&chronicle);
        assert_eq!(view["turns"][0]["tokens_in"]["value"].as_u64(), usage.map(|(input, _)| input));
        if usage.is_none() {
            assert_eq!(view["turns"][0]["tokens_in"]["provenance"], "absent");
            assert!(view["turns"][0]["estimated_tokens_in"].is_number());
        }
    }
}
#[test]
fn the_usage_object_the_provider_sent_is_stored_on_the_turn_as_it_was_written() {
    let reported = serde_json::json!({
        "prompt_tokens": 9,
        "completion_tokens": 3,
        "total_tokens": 12,
        "cost": 0.000321,
        "is_byok": false,
        "prompt_tokens_details": {"cached_tokens": 0, "audio_tokens": 0},
        "cost_details": {"upstream_inference_cost": 0.0003, "upstream_inference_prompt_cost": 0.0001}
    });
    let fixture = common::Fixture::new("usage-object");
    let id = serve(&fixture, common::Reply::TextUsageObject { content: "Complete.".into(), usage: reported.clone() });
    let event = model_event(&fixture, &id);
    assert_eq!(
        event["payload"].get("usage"),
        Some(&reported),
        "the turn does not hold the usage object the provider sent:\n{event}"
    );
    let fixture = common::Fixture::new("usage-object-absent");
    let id = run(&fixture, None);
    let event = model_event(&fixture, &id);
    assert!(
        event["payload"].get("usage").is_none(),
        "a turn the provider sent no usage for holds one anyway:\n{event}"
    );
}
#[test]
fn mixed_reporting_does_not_turn_a_known_subtotal_into_a_total() {
    let fixture = common::Fixture::new("usage-mixed");
    run(&fixture, Some((9, 3)));
    run(&fixture, None);
    let result = fixture.cli(&["usage", "--all"]);
    println!("{}", result.all());
    assert!(result.ok, "{}", result.all());
    assert!(
        result.all().contains("Total tokens: 12 known (1 parts unknown)") && !result.all().contains("Total tokens: 12\n"),
        "a total over turns where one reported and one did not reads as a total:\n{}",
        result.all()
    );
    assert!(
        result.all().contains("Prompt tokens: 9 known (1 parts unknown)") && !result.all().contains("Prompt tokens: 9\n"),
        "a sum over a turn that reported and a turn that did not reads as a sum:\n{}",
        result.all()
    );
    let heading = result
        .stdout
        .lines()
        .find(|line| line.starts_with("SESSION"))
        .expect("the listing has a heading row");
    let ends = |line: &str| -> Vec<usize> {
        let mut out = Vec::new();
        let mut at = 0usize;
        for piece in line.split(' ') {
            at += piece.len();
            if !piece.is_empty() {
                out.push(at);
            }
            at += 1;
        }
        out
    };
    for line in result.stdout.lines().filter(|line| line.starts_with("s_")) {
        assert_eq!(
            ends(line).get(1),
            ends(heading).get(1),
            "the turn count does not end where its heading does, so every value after \
             the widest session name is read under the wrong heading:\n{heading}\n{line}"
        );
    }

}
