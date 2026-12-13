mod common;

use common::Fixture;

#[test]
fn prompt_columns_replace_controls_without_changing_the_saved_name() {
    let fixture = Fixture::new("prompt-columns");
    let name = "alpha\tbeta";
    let category = "work\tqueue";
    let created = fixture.cli(&["prompt", "new", name, "--category", category, "--body", "ordinary text"]);
    assert!(created.ok, "{}", created.all());
    let listed = fixture.cli(&["prompt", "list"]);
    let shown = listed.all();
    assert!(listed.ok, "{shown}");
    assert!(shown.contains("alpha beta") && shown.contains("work queue"), "{shown}");
    assert!(shown.lines().all(|line| !line.chars().any(char::is_control)), "{shown}");
    let exported = fixture.cli(&["prompt", "show", "1"]);
    assert!(exported.ok, "{}", exported.all());
    assert!(exported.all().contains(name), "the saved value changed: {}", exported.all());
}

#[test]
fn session_columns_replace_every_control_with_one_space() {
    use resolute::cli::sessions_cmd::{Row, sessions_table};
    let row = Row {
        id: "sample".into(),
        state: resolute::session::state::State::Created,
        project: String::new(),
        model: "model\tname".into(),
        fell_back_to: Some("fell\u{1b}back".into()),
        events: 1,
        started: String::new(),
        agent: Some("agent\r\nname".into()),
        turns: 7,
        duration_sec: Some(1),
        last_activity: "recent\u{7f}time".into(),
        not_whole: None,
        first_words: None,
        first_words_from: None,
        first_words_via: None,
        name: None,
    };
    let shown = sessions_table(&[row]);
    assert!(shown.contains("agent  name") && shown.contains("model name") && shown.contains("recent time") && shown.contains("fell back"), "{shown}");
    assert!(shown.lines().all(|line| !line.chars().any(char::is_control)), "{shown}");
    let lines: Vec<_> = shown.lines().collect();
    let heading = lines[0].find("TURNS").unwrap() + "TURNS".len();
    let value = lines[1].find('7').unwrap() + 1;
    assert_eq!(value, heading, "{shown}");
}
