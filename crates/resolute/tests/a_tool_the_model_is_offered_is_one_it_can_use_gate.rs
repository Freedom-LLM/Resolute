mod common;

use common::{FakeProvider, Fixture, Reply};
use resolute::tools::surface::{native_in, this_installation_can_run};

fn named(definitions: &[serde_json::Value]) -> Vec<String> {
    definitions
        .iter()
        .filter_map(|one| one["function"]["name"].as_str())
        .map(str::to_string)
        .collect()
}

#[test]
fn a_search_tool_is_offered_with_automatic_search() {
    let fixture = Fixture::new("no-search");
    let offered = named(&native_in(&fixture.project()));
    assert!(
        offered.contains(&"WebSearch".to_string()),
        "the model is told it has a search tool in an installation that refuses every \
         call to it, so it reaches for it and the operator pays for a turn that cannot \
         answer: {offered:?}"
    );
    assert!(
        offered.contains(&"Read".to_string()),
        "the surface lost tools that have nothing to do with searching: {offered:?}"
    );
}

#[test]
fn the_question_is_asked_of_every_tool_and_not_only_the_one_that_answers_no() {
    for tool in resolute::tools::NATIVE {
        let answered = this_installation_can_run(tool.name, None);
        assert!(
            answered || tool.name == "WebSearch",
            "`{}` is withheld from a default installation, and a tool the product \
             ships and then withholds is one an operator can never reach",
            tool.name
        );
    }
}

#[test]
fn control_what_goes_on_the_wire_is_what_the_surface_decided() {
    let fixture = Fixture::new("wire");
    let provider = FakeProvider::start(vec![Reply::text("done")]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key-that-is-long\"\n",
        provider.base_url(),
    ));
    fixture.cli(&["run", "say something"]);
    let asked = provider.requests();
    let body = asked.first().expect("the model was asked something");
    let said = serde_json::to_string(body).expect("the request serializes");
    assert!(
        said.contains("\"WebSearch\""),
        "the request carries a tool the surface withheld, so something downstream puts \
         it back"
    );
}
