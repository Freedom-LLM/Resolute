mod common;

use common::{FakeProvider, Fixture, Reply};

const PROJECT: &str = "[project]\nname = \"ledger\"\nsummary = \"A ledger to keep\"\n\n\
     [[role]]\nagent = \"bookkeeper\"\nrole = \"Bookkeeper\"\n\n\
     [[metric]]\nname = \"ledger_lines\"\nreporter = \"bookkeeper\"\n\
     type = \"number\"\nsummary = \"the ledger lines\"\n\n";

fn write_project(root: &std::path::Path) {
    let dir = root.join(".resolute");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("project.toml"), PROJECT).unwrap();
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

fn is_usage_wall(text: &str) -> bool {
    text.contains("usage: resolute scoreboard")
}

#[test]
fn every_declared_scoreboard_command_is_one_the_binary_answers() {
    let fixture = Fixture::new("scoreboard-surface");
    fixture.made_a_project(&fixture.project());
    write_project(&fixture.project());
    let path = fixture.project().display().to_string();

    let forms: Vec<Vec<String>> = vec![
        vec!["project".into(), "list".into()],
        vec!["project".into(), "show".into(), path.clone()],
        vec!["scoreboard".into()],
        vec!["scoreboard".into(), path.clone()],
        vec!["scoreboard".into(), "ledger_lines".into()],
        vec!["scoreboard".into(), "ledger_lines".into(), path.clone()],
        vec!["scoreboard".into(), "--stale".into()],
        vec!["scoreboard".into(), "--stale".into(), path.clone()],
        vec!["scoreboard".into(), "--all".into()],
        vec!["scoreboard".into(), "history".into(), "ledger_lines".into()],
        vec![
            "scoreboard".into(),
            "history".into(),
            "ledger_lines".into(),
            path.clone(),
        ],
        vec![
            "scoreboard".into(),
            "history".into(),
            "ledger_lines".into(),
            "--limit".into(),
            "3".into(),
        ],
    ];

    let mut refused: Vec<String> = Vec::new();
    for form in &forms {
        let args: Vec<&str> = form.iter().map(String::as_str).collect();
        let run = fixture.cli(&args);
        let shown = run.all();
        if run.code() != 0 || is_usage_wall(&shown) {
            refused.push(format!(
                "`resolute {}` exited {} :: {}",
                form.join(" "),
                run.code(),
                shown.lines().next().unwrap_or_default()
            ));
        }
    }
    assert!(
        refused.is_empty(),
        "these commands are declared and the binary does not answer them:\n  {}",
        refused.join("\n  ")
    );
}

#[test]
fn control_the_usage_wall_and_the_unknown_metric_refusal_both_still_fire() {
    let fixture = Fixture::new("scoreboard-surface-control");
    write_project(&fixture.project());

    let junk = fixture.cli(&["scoreboard", "one", "two", "three", "four"]);
    assert!(
        is_usage_wall(&junk.all()),
        "the usage wall never fires, so the assertion above reads nothing:\n{}",
        junk.all()
    );

    let unknown = fixture.cli(&["scoreboard", "not_a_metric"]);
    assert_eq!(
        unknown.code(),
        5,
        "a metric the project does not declare must exit not-found:\n{}",
        unknown.all()
    );

    let as_path = fixture.cli(&["scoreboard", &fixture.project().display().to_string()]);
    assert!(
        as_path.all().contains("Project: ledger") && !as_path.all().contains("Metric:"),
        "a directory argument did not read as the `[path]` form:\n{}",
        as_path.all()
    );
    let as_metric = fixture.cli(&["scoreboard", "ledger_lines"]);
    assert!(
        as_metric.all().contains("Metric:"),
        "a metric argument did not read as the `<metric>` form:\n{}",
        as_metric.all()
    );
}

#[test]
fn gate_all_finds_a_project_through_the_session_metadata_and_not_the_cwd() {
    let fixture = Fixture::new("scoreboard-all");
    fixture.made_a_project(&fixture.project());
    install_agent(&fixture);
    write_project(&fixture.project());

    let before = fixture.cli(&["scoreboard", "--all"]);
    assert!(
        before.all().contains("No projects yet"),
        "`--all` named a project before any session had been run in one, so it \
         is not reading the session metadata:\n{}",
        before.all()
    );

    let provider = FakeProvider::start(vec![
        Reply::tool("Report", "{\"metric\": \"ledger_lines\", \"value\": 12}"),
        Reply::text("Reported."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{url}\"\n\
         api_key = \"tk-gate-all-0001\"\n\n\
         [[grants]]\ntool = \"Report\"\nscope = \"write:**\"\n",
        url = provider.base_url(),
    ));
    let session = fixture.cli_stdin(&["run", "--agent", "bookkeeper", "count it"], "");

    let elsewhere = fixture.root.join("not-a-project");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let run = std::process::Command::new(env!("CARGO_BIN_EXE_resolute"))
        .args(["scoreboard", "--all"])
        .current_dir(&elsewhere)
        .env("RESOLUTE_HOME", fixture.home())
        .env("NO_COLOR", "1")
        .stdin(std::process::Stdio::null())
        .output()
        .expect("the binary did not run");
    let shown = format!(
        "{}{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(
        shown.contains("ledger"),
        "`--all` did not find the project a session was run in:\n{shown}\n\
         --- the session that should have registered it:\n{}",
        session.all()
    );
    assert!(
        shown.lines().any(|line| {
            let cells: Vec<&str> = line.split_whitespace().collect();
            cells.first() == Some(&"ledger_lines") && cells.get(2) == Some(&"12")
        }),
        "`--all` found the project and not its reported value:\n{shown}"
    );
}

#[test]
fn every_scoreboard_form_answers_json_when_asked() {
    let fixture = Fixture::new("scoreboard-json");
    write_project(&fixture.project());
    let parsed = |args: &[&str]| -> serde_json::Value {
        let run = fixture.cli(args);
        assert_eq!(run.code(), 0, "`resolute {}` failed: {}", args.join(" "), run.all());
        serde_json::from_str(run.stdout.trim()).unwrap_or_else(|e| {
            panic!("`resolute {}` printed something that is not JSON ({e}):\n{}", args.join(" "), run.stdout)
        })
    };

    for args in [&["--json", "scoreboard"][..], &["scoreboard", "--json"][..]] {
        let board = parsed(args);
        assert_eq!(board["project"], "ledger", "{board}");
        assert_eq!(board["metrics"]["ledger_lines"]["value"], serde_json::Value::Null, "{board}");
    }

    let detail = parsed(&["scoreboard", "ledger_lines", "--json"]);
    assert_eq!(detail["metric"], "ledger_lines", "{detail}");
    assert_eq!(detail["reporter"], "bookkeeper", "{detail}");
    assert_eq!(detail["reports"], 0, "{detail}");

    let history = parsed(&["scoreboard", "history", "ledger_lines", "--json"]);
    assert_eq!(history["metric"], "ledger_lines", "{history}");
    assert_eq!(history["reports"], serde_json::json!([]), "{history}");

    let across = parsed(&["scoreboard", "--all", "--json"]);
    assert!(across.is_array(), "{across}");
}

#[test]
fn a_scoreboard_short_a_project_it_names_does_not_exit_as_a_success() {
    for (tag, manifest, whole) in [
        ("scoreboard-short", "[project\nname = ", false),
        ("scoreboard-whole", PROJECT, true),
    ] {
        let fixture = Fixture::new(tag);
        fixture.made_a_project(&fixture.project());
        install_agent(&fixture);
        let dir = fixture.project().join(".resolute");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("project.toml"), manifest).unwrap();
        let provider = FakeProvider::start(vec![Reply::text("Done.")]);
        fixture.write_config(&format!(
            "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
             api_key = \"tk-gate-short-0001\"\n",
            provider.base_url(),
        ));
        let ran = fixture.cli_stdin(&["run", "say something"], "");
        let board = fixture.cli(&["scoreboard", "--all"]);
        let shown = board.all();
        assert_eq!(
            board.ok, whole,
            "{tag}: `scoreboard --all` {} while it {} a project out:\n{shown}\n--- the session:\n{}",
            if board.ok { "exited as a success" } else { "failed" },
            if whole { "left no" } else { "left" },
            ran.all()
        );
        if !whole {
            assert!(shown.contains("left out"), "{tag}: the report did not say which project it left out:\n{shown}");
        }
    }
}

#[test]
fn a_history_cut_at_its_limit_says_how_many_reports_there_are() {
    let fixture = Fixture::new("scoreboard-history-cut");
    write_project(&fixture.project());
    let lines: String = (0..60)
        .map(|seq| {
            let entry = resolute::reporting::history::HistoryEntry {
                metric: "ledger_lines".into(),
                value: serde_json::json!(seq),
                reporter: "bookkeeper".into(),
                project: "ledger".into(),
                session: "s_ledger".into(),
                seq,
                ts: resolute::events::clock::iso8601(1_000_000_000 + seq as i64 * 60),
                task_id: None,
            };
            entry.to_line() + "\n"
        })
        .collect();
    std::fs::write(fixture.project().join(".resolute").join(resolute::reporting::history::HISTORY_FILE), lines).unwrap();

    let shown = fixture.cli(&["scoreboard", "history", "ledger_lines"]);
    assert_eq!(shown.code(), 0, "{}", shown.all());
    assert_eq!(shown.stdout.lines().filter(|line| line.starts_with("  ")).count(), 50, "the control failed: the history did not stop at its default limit: {}", shown.stdout);
    assert!(shown.stdout.contains("50 of 60"), "a history of 60 reports cut at 50 does not say there are 60: {}", shown.stdout);
    assert!(shown.stdout.contains("--limit 60"), "a history cut at its limit does not say how to see all of it: {}", shown.stdout);

    let whole = fixture.cli(&["scoreboard", "history", "ledger_lines", "--limit", "60"]);
    assert!(whole.stdout.contains("60 report(s)") && !whole.stdout.contains(" of 60"), "a history shown whole is said to be cut: {}", whole.stdout);

    let json = fixture.cli(&["scoreboard", "history", "ledger_lines", "--json"]);
    let said: serde_json::Value = serde_json::from_str(json.stdout.trim()).unwrap_or_else(|e| panic!("not JSON ({e}): {}", json.stdout));
    assert_eq!(said["reports"].as_array().map(Vec::len), Some(50), "{said}");
    assert_eq!(said["total"], 60, "the JSON history does not carry the number of reports there are: {said}");
}

fn scoreboard_text_is_inert(source: &str) {
    let fixture = Fixture::new(&format!("scoreboard-inert-{source}"));
    let hostile = "seen \u{1b}]52;c;eA==\u{7}copied \u{1b}[2J";
    let escaped = "seen \\u001b]52;c;eA==\\u0007copied \\u001b[2J";
    let mut project = PROJECT.replace("type = \"number\"", "type = \"text\"");
    if source == "summary" { project = project.replace("summary = \"the ledger lines\"", &format!("summary = \"{escaped}\"")); }
    if source == "reporter" { project = project.replace("reporter = \"bookkeeper\"", &format!("reporter = \"{escaped}\"")); }
    let directory = fixture.project().join(".resolute");
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("project.toml"), project).unwrap();
    let value = if source == "value" { hostile } else { "ordinary metric" };
    let entry = resolute::reporting::history::HistoryEntry {
        metric: "ledger_lines".into(), value: serde_json::json!(value),
        reporter: if source == "reporter" { hostile.into() } else { "bookkeeper".into() },
        project: "ledger".into(), session: "s_ledger".into(), seq: 1,
        ts: resolute::events::clock::now_iso8601(), task_id: None,
    };
    std::fs::write(directory.join(resolute::reporting::history::HISTORY_FILE), entry.to_line() + "\n").unwrap();
    let forms = if source == "summary" { vec![vec!["scoreboard", "ledger_lines"]] }
        else { vec![vec!["scoreboard"], vec!["scoreboard", "ledger_lines"], vec!["scoreboard", "history", "ledger_lines"]] };
    for args in forms {
        let shown = fixture.cli(&args);
        assert!(shown.ok, "the control failed: {}", shown.all());
        assert!(!shown.all().as_bytes().contains(&0x1b), "{source} reached the operator as a terminal command in {args:?}: {:?}", shown.all());
        if source != "ordinary" {
            assert!(shown.stdout.contains("seen") && shown.stdout.contains("copied"), "the hostile {source} was hidden altogether: {:?}", shown.stdout);
        } else {
            assert!(shown.stdout.contains("ordinary metric") && shown.stdout.contains("bookkeeper"), "ordinary scoreboard text was changed: {:?}", shown.stdout);
        }
    }
    let json = fixture.cli(&["scoreboard", "ledger_lines", "--json"]);
    assert!(json.ok, "{}", json.all());
    let data: serde_json::Value = serde_json::from_str(&json.stdout).unwrap();
    let field = if source == "summary" { "summary" } else if source == "reporter" { "reporter" } else { "value" };
    let expected = if source == "ordinary" { value } else { hostile };
    assert_eq!(data[field], expected, "display cleaning changed the data: {data}");
}

#[test]
fn a_scoreboard_text_value_reaches_the_terminal_inert() { scoreboard_text_is_inert("value"); }

#[test]
fn a_scoreboard_summary_from_the_project_file_reaches_the_terminal_inert() { scoreboard_text_is_inert("summary"); }

#[test]
fn a_scoreboard_reporter_from_the_project_file_reaches_the_terminal_inert() { scoreboard_text_is_inert("reporter"); }

#[test]
fn ordinary_scoreboard_text_and_json_values_stay_whole() { scoreboard_text_is_inert("ordinary"); }

#[test]
fn every_project_scoreboard_recovers_a_report_missing_from_a_valid_history_copy() {
    let fixture = Fixture::new("short-history");
    write_project(&fixture.project());
    let layout = resolute::storage::Layout::at(fixture.home());
    let id = "reported";
    std::fs::create_dir_all(layout.session(id)).unwrap();
    let meta = resolute::session::Meta {
        session_id: id.into(), state: resolute::session::State::Created,
        project_path: std::fs::canonicalize(fixture.project()).unwrap().to_string_lossy().into_owned(),
        model_id: "test/model".into(), parent_session: None, last_seq: 0,
        log_version: resolute::session::SESSION_LOG_VERSION, min_reader: resolute::session::SESSION_LOG_VERSION,
    };
    std::fs::write(layout.session_meta(id), meta.to_json()).unwrap();
    let start = resolute::events::Event::new(0, resolute::events::clock::iso8601(1), id, "session_start", serde_json::json!({"project_path":fixture.project()}).as_object().unwrap().clone());
    let report = |seq, value| resolute::events::Event::new(seq, resolute::events::clock::iso8601(seq as i64 + 1), id, "metric_reported", serde_json::json!({"metric":"ledger_lines","value":value,"reporter":"bookkeeper","project":"ledger"}).as_object().unwrap().clone());
    let first = report(1, 12);
    let second = report(2, 24);
    std::fs::write(layout.session_events(id), format!("{}\n{}\n{}\n", start.to_json(), first.to_json(), second.to_json())).unwrap();
    let history = resolute::reporting::history_file(&fixture.project());
    let short = format!("{}\n", resolute::reporting::history::entry_of(&first).unwrap().to_json());
    std::fs::write(&history, &short).unwrap();
    let all = fixture.cli(&["scoreboard", "--all", "--json"]);
    assert!(all.ok, "--all refused its control: {}", all.all());
    let shown: serde_json::Value = serde_json::from_str(all.stdout.trim()).unwrap();
    assert_eq!(shown[0]["scoreboard"]["metrics"]["ledger_lines"]["value"], 24, "--all ignored the report the session log still holds: {shown}");
    assert_eq!(std::fs::read_to_string(&history).unwrap(), short, "the read-only --all road rewrote history");
    let here = fixture.cli(&["scoreboard", "--json"]);
    let local: serde_json::Value = serde_json::from_str(here.stdout.trim()).unwrap();
    assert_eq!(local["metrics"]["ledger_lines"]["value"], 24);
    assert_eq!(resolute::reporting::history::parse(&std::fs::read_to_string(&history).unwrap()).len(), 2, "the local repair did not persist exactly two reports");
    let again = fixture.cli(&["scoreboard", "--all", "--json"]);
    assert_eq!(serde_json::from_str::<serde_json::Value>(again.stdout.trim()).unwrap()[0]["scoreboard"]["metrics"], shown[0]["scoreboard"]["metrics"], "repair changed the merged view");
    std::fs::write(layout.session_events(id), format!("{}\n{}\n{}\nnot an event\n", start.to_json(), first.to_json(), second.to_json())).unwrap();
    let partial = fixture.cli(&["scoreboard", "--all", "--json"]);
    assert_eq!(serde_json::from_str::<serde_json::Value>(partial.stdout.trim()).unwrap()[0]["scoreboard"]["metrics"]["ledger_lines"]["value"], 24);
    assert!(partial.stderr.contains("could not be read whole"), "the merged view hid its incomplete source: {}", partial.all());
    assert!(!partial.stderr.contains("are not counted here"), "the merged view says the readable reports it included were not counted: {}", partial.all());
}

#[test]
fn a_project_with_no_metrics_yet_says_so_and_is_not_listed_as_stale() {
    let fixture = Fixture::new("scoreboard-no-metrics");
    fixture.made_a_project(&fixture.project());
    let dir = fixture.project().join(".resolute");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("project.toml"), "[project]\nname = \"fresh\"\nsummary = \"A project made a moment ago\"\n").unwrap();
    let provider = FakeProvider::start(vec![Reply::text("Hello.")]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{url}\"\napi_key = \"tk-no-metrics-0001\"\n",
        url = provider.base_url(),
    ));
    let session = fixture.cli_stdin(&["run", "hello"], "");
    let path = fixture.project().file_name().expect("the project folder has a name").to_string_lossy().to_string();
    let all = fixture.cli(&["scoreboard", "--all"]);
    assert!(all.all().contains(&path), "control: `--all` does not list the project a session ran in:\n{}\n--- the session:\n{}", all.all(), session.all());
    assert!(
        all.all().contains("No metrics declared yet") && all.all().contains("under \"The project definition\""),
        "a project with no metric is shown as an empty table instead of saying how to declare one:\n{}",
        all.all()
    );
    let stale = fixture.cli(&["scoreboard", "--all", "--stale"]);
    let listed_at = fixture.project().display().to_string();
    assert!(stale.ok && !stale.all().contains(&listed_at), "`--stale` lists a project that has no metric to be stale:\n{}", stale.all());
    assert!(
        !stale.all().contains("No projects yet") && stale.all().contains("None of the 1 project(s) declares a metric yet"),
        "`--stale` over projects that carry a definition says none carries one:\n{}",
        stale.all()
    );
    let here = fixture.cli(&["scoreboard"]);
    assert!(here.ok && here.all().contains("No metrics declared yet"), "the scoreboard of a project with no metric does not say so:\n{}", here.all());
}

#[test]
fn a_project_removed_from_resolute_leaves_the_scoreboard_of_every_project() {
    let fixture = Fixture::new("scoreboard-removed");
    write_project(&fixture.project());
    let parent = fixture.project().parent().unwrap().to_path_buf();
    let made = resolute::projects::create_project(&fixture.home(), &parent, None, Some(&fixture.project().display().to_string()), resolute::projects::Template::Plain);
    assert!(made.is_ok(), "the folder could not be made a project with New project: {made:?}");
    let provider = FakeProvider::start(vec![Reply::text("Hello.")]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{url}\"\napi_key = \"tk-removed-0001\"\n",
        url = provider.base_url(),
    ));
    let session = fixture.cli_stdin(&["run", "hello"], "");
    let before = fixture.cli(&["scoreboard", "--all"]);
    assert!(before.all().contains("ledger"), "control: `--all` does not show the project a session ran in:\n{}\n--- the session:\n{}", before.all(), session.all());
    let path = fixture.project().canonicalize().unwrap().display().to_string();
    let ran = session.all();
    let id = ran.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').find(|word| word.starts_with("s_") && word.len() > 10).unwrap_or_else(|| panic!("the session named no id:\n{ran}")).to_string();
    let ended = fixture.cli(&["end", &id]);
    assert!(ended.ok, "the session a project removal must wait for could not be ended:\n{}", ended.all());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let removed = loop {
        let removed = fixture.cli(&["project", "remove", &path]);
        if removed.ok || std::time::Instant::now() > deadline || !removed.all().contains("session(s) open") {
            break removed;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    };
    assert!(removed.ok, "{}", removed.all());
    let after = fixture.cli(&["scoreboard", "--all"]);
    assert!(!after.all().contains("ledger"), "a project removed from Resolute is still on the scoreboard of every project:\n{}", after.all());
}
