mod common;

use common::{FakeProvider, Fixture, Reply};

fn project_toml(metrics: &[&str]) -> String {
    let mut out = String::from(
        "[project]\nname = \"ledger\"\nsummary = \"A ledger to keep\"\n\n\
         [[role]]\nagent = \"bookkeeper\"\nrole = \"Bookkeeper\"\n\n",
    );
    for metric in metrics {
        out.push_str(&format!(
            "[[metric]]\nname = \"{metric}\"\nreporter = \"bookkeeper\"\n\
             type = \"number\"\nsummary = \"the {metric}\"\n\n"
        ));
    }
    out
}

fn write_project(fixture: &Fixture, metrics: &[&str]) {
    let dir = fixture.project().join(".resolute");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("project.toml"), project_toml(metrics)).unwrap();
    fixture.made_a_project(&fixture.project());
}

fn install_agent(fixture: &Fixture) {
    let dir = fixture.home().join("agents").join("bookkeeper");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[agent]\nname = \"bookkeeper\"\nversion = \"1.0.0\"\nlicense = \"MIT\"\n\
             summary = \"Keeps the ledger.\"\n\
             [identity]\nrole = \"keeps the ledger\"\npersona = \"You keep the ledger.\"\n\
             [memory]\nscope = \"agent\"\n\
             [schedule]\ntype = \"event-driven\"\n\
             [runtime]\n\
             [access]\nprojects = [{project:?}]\n",
            project = fixture.project().display().to_string(),
        ),
    )
    .unwrap();
}

fn config(fixture: &Fixture, provider: &FakeProvider) {
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{url}\"\n\
         api_key = \"tk-gate-noreload-0001\"\n\n\
         [providers.testprov]\nbase_url = \"{url}\"\napi_key = \"operator-key\"\n\n\
         [[grants]]\ntool = \"Report\"\nscope = \"write:**\"\n\n\
         [[grants]]\ntool = \"Write\"\nscope = \"write:**\"\n",
        url = provider.base_url(),
    ));
}

fn report_turn(metric: &str) -> Vec<Reply> {
    vec![
        Reply::tool(
            "Report",
            &format!("{{\"metric\": \"{metric}\", \"value\": 7}}"),
        ),
        Reply::text("Reported."),
    ]
}

#[test]
fn gate_a_metric_added_mid_session_is_not_visible_to_the_agent() {
    let fixture = Fixture::new("noreload-added");
    install_agent(&fixture);
    write_project(&fixture, &["ledger_lines"]);

    let added = project_toml(&["ledger_lines", "late_arrival"]);
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Write",
            &serde_json::json!({"path": ".resolute/project.toml", "content": added}).to_string(),
        ),
        Reply::tool("Report", "{\"metric\": \"late_arrival\", \"value\": 7}"),
        Reply::text("Done."),
    ]);
    config(&fixture, &provider);

    let run = fixture.cli_stdin(&["run", "--agent", "bookkeeper", "count the ledger"], "");
    let screen = run.all();

    let on_disk =
        std::fs::read_to_string(fixture.project().join(".resolute/project.toml")).unwrap();
    assert!(
        on_disk.contains("late_arrival"),
        "the Write never landed, so nothing was tested:\n{screen}"
    );

    assert!(
        screen.contains("late_arrival"),
        "the Report call is not visible on the screen at all, so this gate \
         cannot tell a refusal from a build that never ran the tool:\n{screen}"
    );
    let history =
        common::reads::absent_or_read(&fixture.project().join(".resolute/metrics.jsonl"));
    assert!(
        !history.contains("late_arrival"),
        "a metric added mid-session was accepted and recorded; an agent must \
         not see one until the next session starts:\n{history}"
    );
}

#[test]
fn control_the_same_metric_is_accepted_when_it_was_there_at_session_start() {
    let fixture = Fixture::new("noreload-present");
    install_agent(&fixture);
    write_project(&fixture, &["ledger_lines", "late_arrival"]);
    let provider = FakeProvider::start(report_turn("late_arrival"));
    config(&fixture, &provider);

    let screen = fixture
        .cli_stdin(&["run", "--agent", "bookkeeper", "count the ledger"], "")
        .all();

    assert!(
        !screen.contains("is not a declared metric"),
        "a metric declared before the session started was refused:\n{screen}"
    );
    let history =
        common::reads::absent_or_read(&fixture.project().join(".resolute/metrics.jsonl"));
    assert!(
        history.contains("late_arrival"),
        "the metric was not recorded, so the gate above is not measuring a \
         refusal:\nscreen:\n{screen}\nhistory:\n{history}"
    );
}

#[test]
fn the_project_directory_the_report_tool_creates_is_owner_only() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = Fixture::new("noreload-mode");
    install_agent(&fixture);
    write_project(&fixture, &["ledger_lines"]);
    let dir = fixture.project().join(".resolute");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
        0o755,
        "the control did not loosen the directory, so this proves nothing"
    );

    let provider = FakeProvider::start(report_turn("ledger_lines"));
    config(&fixture, &provider);
    let screen = fixture
        .cli_stdin(&["run", "--agent", "bookkeeper", "count the ledger"], "")
        .all();

    let history = common::reads::absent_or_read(&dir.join("metrics.jsonl"));
    assert!(
        history.contains("ledger_lines"),
        "no metric was recorded, so the directory was never written to:\n{screen}"
    );
    assert_eq!(
        std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
        0o700,
        "`{}` holds metrics.jsonl and scoreboard.json and anyone on the machine \
         can list it",
        dir.display()
    );
}

#[test]
fn gate_a_project_file_with_no_project_section_warns_at_session_start() {
    let provider = FakeProvider::start(vec![Reply::text("Noted.")]);
    let fixture = Fixture::new("projectnosection");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url()
    ));
    let dir = fixture.project().join(".resolute");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("project.toml"),
        "[[role]]\nagent = \"bookkeeper\"\nrole = \"Bookkeeper\"\n\n\
         [[metric]]\nname = \"ledger_lines\"\nreporter = \"bookkeeper\"\n\
         type = \"number\"\nsummary = \"lines\"\n",
    )
    .unwrap();

    let run = fixture.cli(&["run", "hello"]);
    assert!(run.ok, "the session did not run: {}", run.all());
    assert!(
        run.all().contains("no [project] section"),
        "a project.toml with no [project] section switched reporting off in \
         silence: {}",
        run.all()
    );
    assert!(
        run.all().contains("Reporting system inactive"),
        "the operator is not told what it cost them: {}",
        run.all()
    );
}

#[test]
fn control_a_well_formed_project_file_warns_about_nothing() {
    let provider = FakeProvider::start(vec![Reply::text("Noted.")]);
    let fixture = Fixture::new("projectwithsection");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url()
    ));
    write_project(&fixture, &["ledger_lines"]);

    let run = fixture.cli(&["run", "hello"]);
    assert!(run.ok, "{}", run.all());
    assert!(
        !run.all().contains("Reporting system inactive"),
        "a well-formed project file was reported as having no [project] section: {}",
        run.all()
    );
}
