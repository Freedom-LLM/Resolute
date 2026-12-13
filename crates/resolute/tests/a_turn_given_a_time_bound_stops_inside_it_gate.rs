mod common;

use common::{FakeProvider, Fixture, Reply};
use std::time::{Duration, Instant};

fn a_provider_that_does_not_answer() -> FakeProvider {
    FakeProvider::start_concurrent(vec![Reply::text("Done.")], Duration::from_secs(60))
}

fn unwrapped(said: &str) -> String {
    said.replace('|', " ").split_whitespace().collect::<Vec<_>>().join(" ")
}

fn config_for(provider: &FakeProvider) -> String {
    format!(
        "model_max_retries = 0\nmodel_timeout_sec = 45\n\n\
         [model]\nbackend = \"custom\"\nid = \"probe/model\"\nbase_url = \"{}\"\n\
         api_key = \"synthetic-test-key\"\n",
        provider.base_url()
    )
}

#[test]
fn a_turn_no_agent_named_still_takes_the_bound_the_operator_typed() {
    let provider = a_provider_that_does_not_answer();
    let fixture = Fixture::new("timeboundflag");
    fixture.write_config(&config_for(&provider));

    let started = Instant::now();
    let run = fixture.cli(&["run", "--no-setup", "--timeout", "3", "go"]);
    let took = started.elapsed();

    assert!(
        !provider.requests().is_empty(),
        "the turn never reached the provider, so nothing was waiting on it:\n{}",
        run.all()
    );
    assert!(
        took < Duration::from_secs(20),
        "a turn given three seconds ran for {took:?}, so the bound reached nothing \
         and only the provider's own read timeout stopped it:\n{}",
        run.all()
    );
    assert_eq!(run.code, Some(1), "{}", run.all());
    assert!(
        unwrapped(&run.all()).contains("This turn reached the time it was given."),
        "the turn stopped on the operator's own bound and named another cause:\n{}",
        run.all()
    );
}

#[test]
fn a_bound_reached_between_tool_cycles_stops_the_turn_and_says_so() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", "{\"command\": \"sleep 4\"}"),
        Reply::tool("Bash", "{\"command\": \"sleep 4\"}"),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new("timeboundcycles");
    fixture.write_config(&format!(
        "[bash_allowlist]\ncommands = [\"+sleep\"]\n\n[[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"evidence:./**\"\n\n\
         [model]\nbackend = \"custom\"\nid = \"probe/model\"\nbase_url = \"{}\"\n\
         api_key = \"synthetic-test-key\"\n",
        provider.base_url()
    ));

    let run = fixture.cli(&["run", "--no-setup", "--timeout", "3", "go"]);
    let said = unwrapped(&run.all());
    let asked_for_a_reply = provider
        .requests()
        .iter()
        .filter(|request| !request.to_string().contains("command classifier"))
        .count();
    assert_eq!(
        asked_for_a_reply, 1,
        "the turn asked the provider for another reply after its time was up:\n{}",
        run.all()
    );
    assert!(
        said.contains("This turn reached the time it was given."),
        "a turn whose time ran out between tool cycles stopped without saying why:\n{said}"
    );
    assert!(
        !said.contains("The last thing the provider said was"),
        "the turn stopped between cycles, where the provider had said nothing to \
         carry, and carried some anyway:\n{said}"
    );
    let events = fixture.events();
    assert!(
        common::events_of(&events, "error")
            .iter()
            .any(|event| event["payload"]["message"].as_str().unwrap_or_default().contains("reached the time it was given")),
        "a turn whose time ran out between cycles recorded no error saying why:\n{}",
        events.iter().map(|e| e["type"].as_str().unwrap_or_default()).collect::<Vec<_>>().join(", ")
    );
}

#[test]
fn a_bound_of_zero_leaves_the_turn_as_long_as_it_needs() {
    let provider = FakeProvider::start(vec![Reply::text("Done.")]);
    let fixture = Fixture::new("timeboundzero");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"probe/model\"\nbase_url = \"{}\"\n\
         api_key = \"synthetic-test-key\"\n",
        provider.base_url()
    ));

    let run = fixture.cli(&["run", "--no-setup", "--timeout", "0", "go"]);
    assert!(run.ok, "a zero bound stopped the turn:\n{}", run.all());
    assert!(run.all().contains("Done."), "{}", run.all());
}

#[test]
fn the_flag_says_what_a_zero_does_for_both_caps() {
    let fixture = Fixture::new("timeboundhelp");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"probe/model\"\n");
    let help = fixture.cli(&["help", "run"]);
    assert!(help.ok, "{}", help.all());
    for (flag, what_zero_does) in [
        ("--timeout", "as long as it needs"),
        ("--max-turns", "as many as it takes"),
    ] {
        let line = help
            .all()
            .lines()
            .find(|line| line.contains(flag))
            .unwrap_or_else(|| panic!("`{flag}` is in no help line:\n{}", help.all()))
            .to_string();
        assert!(
            line.contains(what_zero_does),
            "`{flag}` takes a number an operator can type as zero and its help does \
             not say what that zero does:\n{line}"
        );
    }
}
