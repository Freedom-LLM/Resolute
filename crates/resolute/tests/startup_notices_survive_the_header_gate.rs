mod common;

use common::Fixture;

const NOT_INSTALLED: &str = "nobody-installed";

fn a_project_naming_an_agent_that_is_not_installed(fixture: &Fixture) {
    let project = fixture.project().join(".resolute");
    std::fs::create_dir_all(&project).expect("a project directory");
    std::fs::write(
        project.join("project.toml"),
        format!(
            "[project]\nname = \"ledger\"\nsummary = \"A ledger to keep\"\n\n\
             [[role]]\nagent = \"{NOT_INSTALLED}\"\nrole = \"Bookkeeper\"\n\n\
             [[metric]]\nname = \"ledger_lines\"\nreporter = \"{NOT_INSTALLED}\"\n\
             type = \"number\"\nsummary = \"the ledger lines\"\n"
        ),
    )
    .expect("a project that names an agent nothing has installed");
    fixture.made_a_project(&fixture.project());
}

fn every_line_parses(stream: &str) {
    for line in stream.lines().filter(|line| !line.trim().is_empty()) {
        serde_json::from_str::<serde_json::Value>(line).unwrap_or_else(|err| {
            panic!("a line of the event stream does not parse as JSON ({err}): {line}")
        });
    }
}

#[test]
fn a_startup_notice_is_written_after_the_header_that_clears_the_screen() {
    let fixture = Fixture::new("startup-notice-order");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\n");

    a_project_naming_an_agent_that_is_not_installed(&fixture);

    let run = fixture.cli(&["run", "say the thing"]);
    let said = run.stdout.clone();

    let header = said
        .find(resolute::cli::ui::header::BORN)
        .unwrap_or_else(|| panic!("the header was never drawn, so order proves nothing:\n{said}"));
    let notice = said.find(NOT_INSTALLED).unwrap_or_else(|| {
        panic!("the notice about an agent a project names was never written:\n{said}")
    });

    assert!(
        notice > header,
        "a startup notice is written before the header, and the header clears the \
         screen on a real terminal, so an operator never sees it"
    );
}

#[test]
fn a_startup_notice_reaches_an_operator_who_asked_for_the_event_stream() {
    let fixture = Fixture::new("startup-notice-json");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\n");
    a_project_naming_an_agent_that_is_not_installed(&fixture);

    let run = fixture.cli(&["run", "--json", "say the thing"]);

    assert!(
        run.stderr.contains(NOT_INSTALLED),
        "a project names an agent this machine does not have and the only channel \
         that said so is the screen, which nobody is reading:\nstdout:\n{}\n\
         stderr:\n{}",
        run.stdout,
        run.stderr
    );
    every_line_parses(&run.stdout);
    let carrying: Vec<serde_json::Value> = run
        .stdout
        .lines()
        .filter(|line| line.contains(NOT_INSTALLED))
        .map(|line| serde_json::from_str(line).expect("a line of the event stream parses"))
        .collect();
    assert_eq!(
        carrying.len(),
        1,
        "the event stream does not carry the start-up notice exactly once, so whatever reads the \
         stream misses it or reads it twice:\n{}",
        run.stdout
    );
    assert!(
        carrying[0]["type"] == "call_notice" && carrying[0]["payload"]["kind"] == "startup",
        "the notice reached the event stream as something other than the start-up call_notice \
         event, so whatever reads the stream has to cope with a line that is not an event: {}",
        carrying[0]
    );
}

#[test]
fn control_the_same_notice_is_drawn_on_a_screen_somebody_is_reading() {
    let fixture = Fixture::new("startup-notice-screen");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\n");
    a_project_naming_an_agent_that_is_not_installed(&fixture);

    let run = fixture.cli(&["run", "say the thing"]);

    assert!(
        run.stdout.contains(NOT_INSTALLED),
        "the notice left the screen altogether, so the gate above would pass \
         over a product that never wrote it:\nstdout:\n{}\nstderr:\n{}",
        run.stdout,
        run.stderr
    );
    assert_eq!(
        run.all().matches(NOT_INSTALLED).count(),
        1,
        "the notice about an agent the project names is written more than once, \
         so a terminal reads it twice:\nstdout:\n{}\nstderr:\n{}",
        run.stdout,
        run.stderr
    );
}

const NOWHERE: &str = "model_max_retries = 0\nmodel_timeout_sec = 2\n\n\
     [model]\nbackend = \"custom\"\nid = \"test/model\"\n\
     base_url = \"http://127.0.0.1:1/v1\"\n";

#[test]
fn a_refusal_reaches_an_operator_who_asked_for_the_event_stream() {
    let fixture = Fixture::new("refusal-json");
    fixture.write_config(NOWHERE);

    let run = fixture.cli(&["run", "--json", "say the thing"]);

    assert!(
        !run.stdout.contains("Error:"),
        "the refusal went into the event stream, where it is not an event and \
         whatever reads the stream has to cope with it:\n{}",
        run.stdout
    );
    assert!(
        run.stderr.contains("Error:"),
        "the turn was refused and the only channel that said so is the screen, \
         which nobody is reading:\nstdout:\n{}\nstderr:\n{}",
        run.stdout,
        run.stderr
    );
    every_line_parses(&run.stdout);
}

#[test]
fn control_the_same_refusal_is_drawn_on_a_screen_somebody_is_reading() {
    let fixture = Fixture::new("refusal-screen");
    fixture.write_config(NOWHERE);

    let run = fixture.cli(&["run", "say the thing"]);

    assert!(
        run.stdout.contains("Error:"),
        "the refusal left the screen altogether, so the gate above would pass \
         over a product that never drew it:\nstdout:\n{}\nstderr:\n{}",
        run.stdout,
        run.stderr
    );
    assert!(
        !run.stderr.contains("Error:"),
        "the refusal is drawn on both, so a terminal reads it twice:\n{}",
        run.stderr
    );
}
