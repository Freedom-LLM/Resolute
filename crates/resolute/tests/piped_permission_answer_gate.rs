mod common;

use common::{FakeProvider, Fixture, Reply};

fn write_through_a_piped_run(tag: &str, stdin: &str) -> (bool, String) {
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Write",
            &serde_json::json!({"path": "granted.txt", "content": "written"}).to_string(),
        ),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
    let screen = fixture.cli_stdin(&["run", "write the file"], stdin).all();
    (fixture.project().join("granted.txt").exists(), screen)
}

#[test]
fn a_letter_inside_piped_prose_does_not_grant_a_write() {
    let (written, screen) = write_through_a_piped_run("piped-prose", "report it again\n");
    assert!(
        screen.contains("PERMISSION REQUIRED"),
        "no permission prompt was shown, so nothing below says anything:\n{screen}"
    );
    assert!(
        !written,
        "the `a` in `again` answered the permission prompt and the write ran:\n{screen}"
    );
}

#[test]
fn control_a_piped_answer_on_its_own_line_grants_the_write() {
    let (written, screen) = write_through_a_piped_run("piped-answer", "y\n");
    assert!(written, "an explicit piped `y` line did not grant the write:\n{screen}");
}
