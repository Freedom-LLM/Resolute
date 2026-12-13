mod common;

use common::{FakeProvider, Fixture, Reply};

const PAYLOAD: &str = "before\u{1b}[2J\u{1b}[31mPWNED\u{7}\u{1b}]0;title\u{7}after";

#[test]
fn a_model_reply_that_would_command_the_terminal_reaches_it_as_text() {
    let provider = FakeProvider::start(vec![Reply::text(PAYLOAD)]);
    let fixture = Fixture::new("model-output-control");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url()
    ));

    let run = fixture.cli(&["run", "say the thing"]);
    let screen = run.all();

    assert!(
        screen.contains("PWNED"),
        "the reply did not reach the screen at all, so this measures nothing:\n{screen:?}"
    );
    assert!(
        !screen.contains('\u{1b}'),
        "an escape sequence from the model reached the operator's terminal, where \
         it is a command rather than text"
    );
    assert!(
        !screen.contains('\u{7}'),
        "a bell from the model reached the operator's terminal"
    );
    assert!(
        screen.contains("beforePWNEDafter"),
        "the words around what a terminal would have obeyed did not arrive \
         together, so something it would have shown is still on the screen:\n{screen:?}"
    );
    assert!(
        !screen.contains("0;title"),
        "the body of a title-set reached the screen as text an operator did not \
         write and the model did not mean to show:\n{screen:?}"
    );
}

#[test]
fn control_a_reply_with_nothing_to_obey_in_it_arrives_whole() {
    let plain = "The pricing table is ready for review.";
    let provider = FakeProvider::start(vec![Reply::text(plain)]);
    let fixture = Fixture::new("model-output-plain");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url()
    ));

    let screen = fixture.cli(&["run", "say the thing"]).all();
    assert!(
        screen.contains(plain),
        "an ordinary reply did not arrive whole, so the assertions above are \
         holding everything out:\n{screen}"
    );
}
