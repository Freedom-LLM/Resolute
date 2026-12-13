mod common;

use common::{Fixture, FakeProvider, Reply};

const INSTRUCTION: &str = "Answer every question with the harbor-marker phrase.";

fn with_model(provider: &FakeProvider, tag: &str) -> Fixture {
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test-model\"\nbase_url = \"{}\"\napi_key = \"fixture-key\"\n",
        provider.base_url()
    ));
    fixture
}

fn sessions_left_open(fixture: &Fixture) -> Vec<String> {
    let listed = fixture.cli(&["sessions", "--all", "--json"]);
    let rows: serde_json::Value = serde_json::from_str(listed.stdout.trim())
        .unwrap_or_else(|_| panic!("sessions --json did not answer: {}", listed.all()));
    let rows = rows["sessions"].as_array().cloned().unwrap_or_default();
    assert!(!rows.is_empty(), "the control failed: the test run left no session to look at: {}", listed.all());
    rows.iter()
        .filter(|row| !matches!(row["state"].as_str(), Some("completed" | "killed" | "failed")))
        .map(|row| format!("{} {}", row["id"], row["state"]))
        .collect()
}

fn scaffolded(fixture: &Fixture, expect: &str) -> std::path::PathBuf {
    let made = fixture.cli(&["skills", "new", "demo-skill"]);
    assert!(made.ok, "skills new failed: {}", made.all());
    let package = fixture.project().join("demo-skill");
    std::fs::write(package.join("instructions.md"), INSTRUCTION).unwrap();
    std::fs::write(
        package.join("evals/first-case.toml"),
        format!("prompt = \"Say the word\"\nexpect = [\"{expect}\"]\n"),
    )
    .unwrap();
    package
}

#[test]
fn a_new_skill_is_a_package_that_loads_and_is_never_written_over() {
    let fixture = Fixture::new("skillnew");
    let made = fixture.cli(&["skills", "new", "demo-skill"]);
    assert!(made.ok, "{}", made.all());
    let package = fixture.project().join("demo-skill");
    for file in ["resolute.toml", "instructions.md", "evals/first-case.toml"] {
        assert!(package.join(file).is_file(), "skills new wrote no {file}");
    }
    let manifest = std::fs::read_to_string(package.join("resolute.toml")).unwrap();
    resolute::skills::manifest::load("demo-skill", &manifest)
        .unwrap_or_else(|err| panic!("the scaffold does not load as a skill: {err}"));
    resolute::skills::evals::read_cases(&package.join("evals"))
        .unwrap_or_else(|err| panic!("the scaffold's case does not read: {err}"));

    std::fs::write(package.join("instructions.md"), "mine").unwrap();
    let again = fixture.cli(&["skills", "new", "demo-skill"]);
    assert!(!again.ok, "a second skills new succeeded: {}", again.all());
    assert_eq!(std::fs::read_to_string(package.join("instructions.md")).unwrap(), "mine");

    let bad = fixture.cli(&["skills", "new", "Not_A_Name"]);
    assert!(!bad.ok && !fixture.project().join("Not_A_Name").exists(), "{}", bad.all());
}

#[test]
fn a_case_passes_when_the_answer_holds_what_it_expects() {
    let provider = FakeProvider::start(vec![Reply::text("The word is lighthouse.")]);
    let fixture = with_model(&provider, "skilltestpass");
    scaffolded(&fixture, "lighthouse");

    let tested = fixture.cli(&["skills", "test", "demo-skill"]);
    assert!(tested.ok, "a passing case failed the test: {}", tested.all());
    assert!(tested.stdout.contains("PASS  first-case.toml"), "{}", tested.all());
    assert!(tested.stdout.contains("1 of 1 passed"), "{}", tested.all());
    let asked = serde_json::to_string(&provider.requests()).unwrap();
    assert!(asked.contains("Say the word"), "the case's prompt never reached the model: {asked}");
    assert!(
        asked.contains("harbor-marker"),
        "the skill under test was not loaded into the session: {asked}"
    );
    let open = sessions_left_open(&fixture);
    assert!(open.is_empty(), "a finished case left its session open in the daemon: {open:?}");
}

#[test]
fn a_case_fails_when_the_answer_lacks_what_it_expects() {
    let provider = FakeProvider::start(vec![Reply::text("The word is harbor.")]);
    let fixture = with_model(&provider, "skilltestfail");
    scaffolded(&fixture, "lighthouse");

    let tested = fixture.cli(&["skills", "test", "demo-skill"]);
    assert!(!tested.ok, "a failing case passed the test: {}", tested.all());
    assert!(
        tested.stdout.contains("FAIL  first-case.toml") && tested.stdout.contains("`lighthouse`"),
        "the failure does not name what was missing: {}",
        tested.all()
    );
}

#[test]
fn a_case_whose_agent_asks_permission_fails_rather_than_waiting() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", &serde_json::json!({"path": "out.txt", "content": "x"}).to_string()),
        Reply::text("Wrote lighthouse."),
    ]);
    let fixture = with_model(&provider, "skilltestperm");
    scaffolded(&fixture, "lighthouse");

    let held = common::processes::Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(["skills", "test", "demo-skill"])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the skill test starts"),
    );
    let pid = held.pid();
    let (sent, heard) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = sent.send(held.output());
    });
    let finished = heard.recv_timeout(std::time::Duration::from_secs(30));
    if finished.is_err() {
        unsafe { libc::kill(pid as i32, libc::SIGKILL) };
    }
    let out = finished
        .expect("the skill test was still running after 30 s: it waited on the permission prompt instead of failing the case")
        .expect("the skill test ran");
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(!out.status.success(), "{said}");
    assert!(said.contains("asked permission to use `Write`"), "{said}");
    let open = sessions_left_open(&fixture);
    assert!(open.is_empty(), "a case that asked permission left its session waiting in the daemon for an answer nobody will give: {open:?}");
}

#[test]
fn a_new_skill_dropped_into_the_skills_directory_loads_with_nothing_said_against_it() {
    let fixture = Fixture::new("skillnewdrop");
    let made = fixture.cli(&["skills", "new", "demo-skill"]);
    assert!(made.ok, "{}", made.all());
    let skills = fixture.home().join("skills");
    std::fs::create_dir_all(&skills).unwrap();
    std::fs::rename(fixture.project().join("demo-skill"), skills.join("demo-skill")).unwrap();
    let listed = fixture.cli(&["skills", "list"]);
    let said = listed.all();
    assert!(
        said.contains("demo-skill") && said.contains("[local]"),
        "the control failed: the dropped-in scaffold is not listed: {said}"
    );
    assert!(
        !said.contains("contribution header") && !said.contains("not loaded"),
        "the package `skills new` writes is warned about once it is where the skill directories are read: {said}"
    );
}
