#[path = "common/pinned_grants.rs"]
mod pinned_grants;

mod common;

use common::{FakeProvider, Fixture, Reply, events_of};
use serde_json::Value;

fn config(provider: &FakeProvider) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"tk-gate-batchprompt-0001\"\n",
        provider.base_url()
    )
}

fn outside_files(fixture: &Fixture, tag: &str) -> Vec<std::path::PathBuf> {
    let dir = fixture
        .project()
        .parent()
        .unwrap()
        .join(format!("out-{tag}"));
    std::fs::create_dir_all(&dir).unwrap();
    ["auth.py", "config.py", "utils.py"]
        .iter()
        .map(|name| {
            let path = dir.join(name);
            std::fs::write(&path, format!("name = {name:?}\nvalue = 1\n")).unwrap();
            path
        })
        .collect()
}

fn read_args(path: &std::path::Path) -> String {
    format!("{{\"path\":\"{}\"}}", path.display())
}

#[test]
fn gate_three_parallel_reads_produce_one_prompt_and_three_perm_requests() {
    let fixture = Fixture::new("batchreads");
    let files = outside_files(&fixture, "batchreads");

    let provider = FakeProvider::start(vec![
        Reply::tools(&[
            ("Read", read_args(&files[0])),
            ("Read", read_args(&files[1])),
            ("Read", read_args(&files[2])),
        ]),
        Reply::text("Read all three."),
    ]);
    fixture.write_config(&config(&provider));

    let run = fixture.cli_stdin(&["run", "read the three files"], "y\n");
    let screen = run.all();

    assert!(
        screen.contains("PERMISSION REQUIRED (3 reads batched)"),
        "the batched heading never appeared:\n{screen}"
    );
    assert!(
        screen.contains("Allow all once"),
        "the batch answer keys are not the single-prompt ones:\n{screen}"
    );
    assert_eq!(
        screen.matches("PERMISSION REQUIRED").count(),
        1,
        "the operator was asked more than once:\n{screen}"
    );
    let dir = files[0].parent().unwrap().display().to_string();
    assert!(
        screen.contains(&format!("Sandbox: {dir}/**")),
        "the batch sandbox line does not name the scope:\n{screen}"
    );
    assert!(
        screen.contains(&format!("Allow all for this session (Read to {dir}/**)")),
        "the `s` line does not name the scope it would grant:\n{screen}"
    );
    for file in &files {
        let name = file.file_name().unwrap().to_string_lossy();
        assert!(
            screen.contains(&*name),
            "{name} was not listed on the prompt the operator answered:\n{screen}"
        );
    }

    let events: Vec<Value> = fixture.events();
    let requests = events_of(&events, "perm_request");
    assert_eq!(
        requests.len(),
        3,
        "there is one perm_request per call, and there are {}: {events:#?}",
        requests.len()
    );
    let grants = events_of(&events, "perm_grant");
    assert_eq!(grants.len(), 3, "one perm_grant per call: {grants:#?}");
    for grant in &grants {
        assert_eq!(grant["payload"]["decision"], "granted");
    }
    let mut ids: Vec<String> = requests
        .iter()
        .map(|e| e["payload"]["call_id"].as_str().unwrap_or_default().into())
        .collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 3, "the three requests share a call_id: {ids:?}");

    let results: Vec<_> = events
        .iter()
        .filter(|e| e["type"] == "tool_result" && e["payload"]["success"] == true)
        .collect();
    assert_eq!(
        results.len(),
        3,
        "not every approved read ran: {results:#?}"
    );
    assert!(
        screen.contains("Read all three."),
        "the turn did not finish"
    );
}

#[test]
fn gate_a_denied_batch_denies_every_read_in_it() {
    let fixture = Fixture::new("batchdeny");
    let files = outside_files(&fixture, "batchdeny");

    let provider = FakeProvider::start(vec![
        Reply::tools(&[
            ("Read", read_args(&files[0])),
            ("Read", read_args(&files[1])),
        ]),
        Reply::text("Denied then."),
    ]);
    fixture.write_config(&config(&provider));

    let run = fixture.cli_stdin(&["run", "read them"], "\n");
    let screen = run.all();
    assert!(
        screen.contains("PERMISSION REQUIRED (2 reads batched)"),
        "the batch prompt never fired, so the denial proves nothing:\n{screen}"
    );

    let events: Vec<Value> = fixture.events();
    let grants = events_of(&events, "perm_grant");
    assert_eq!(grants.len(), 2, "one perm_grant per call: {grants:#?}");
    for grant in &grants {
        assert_eq!(
            grant["payload"]["decision"], "denied",
            "one read escaped the group denial: {grant:#?}"
        );
    }
    assert!(
        !events
            .iter()
            .any(|e| e["type"] == "tool_result" && e["payload"]["success"] == true),
        "a denied read ran anyway: {events:#?}"
    );
}

#[test]
fn gate_parallel_writes_are_never_batched() {
    let fixture = Fixture::new("batchwrites");
    let a = fixture.project().join("a.txt");
    let b = fixture.project().join("b.txt");

    let provider = FakeProvider::start(vec![
        Reply::tools(&[
            (
                "Write",
                format!("{{\"path\":\"{}\",\"content\":\"a\"}}", a.display()),
            ),
            (
                "Write",
                format!("{{\"path\":\"{}\",\"content\":\"b\"}}", b.display()),
            ),
        ]),
        Reply::text("Wrote both."),
    ]);
    fixture.write_config(&config(&provider));

    let run = fixture.cli_stdin(&["run", "write both"], "y\ny\n");
    let screen = run.all();

    assert!(
        !screen.contains("reads batched"),
        "two writes were folded into one prompt, which batching must never \
         do:\n{screen}"
    );
    assert_eq!(
        screen.matches("PERMISSION REQUIRED").count(),
        2,
        "each write gets its own prompt:\n{screen}"
    );
}

#[test]
fn gate_reads_inside_the_project_still_never_prompt() {
    let fixture = Fixture::new("batchinside");
    let a = fixture.project().join("a.txt");
    let b = fixture.project().join("b.txt");
    std::fs::write(&a, "one\n").unwrap();
    std::fs::write(&b, "two\n").unwrap();

    let provider = FakeProvider::start(vec![
        Reply::tools(&[("Read", read_args(&a)), ("Read", read_args(&b))]),
        Reply::text("Read both."),
    ]);
    fixture.write_config(&config(&provider));

    let run = fixture.cli(&["run", "read both"]);
    let screen = run.all();
    assert!(
        !screen.contains("PERMISSION REQUIRED"),
        "an ordinary in-project read asked the operator:\n{screen}"
    );
    assert!(
        screen.contains("Read both."),
        "the turn did not finish:\n{screen}"
    );
    let events: Vec<Value> = fixture.events();
    assert!(
        !events.iter().any(|e| e["type"] == "perm_request"),
        "an in-project read logged a permission request: {events:#?}"
    );
}

#[test]
fn gate_a_standing_grant_admits_a_read_the_project_does_not_contain() {
    let fixture = Fixture::new("batchstanding");
    let files = outside_files(&fixture, "batchstanding");
    let dir = files[0].parent().unwrap().to_path_buf();

    let provider = FakeProvider::start(vec![
        Reply::tools(&[
            ("Read", read_args(&files[0])),
            ("Read", read_args(&files[1])),
        ]),
        Reply::text("Read them."),
    ]);
    fixture.write_config(&format!(
        "{}\n{}",
        config(&provider),
        pinned_grants::folder("Read", "evidence", &dir)
    ));

    let run = fixture.cli(&["run", "read them"]);
    let screen = run.all();

    assert!(
        !screen.contains("PERMISSION REQUIRED"),
        "the standing grant did not admit the reads:\n{screen}"
    );
    assert!(
        screen.contains("Standing grant matched for Read"),
        "the notice that says which grant admitted it never appeared:\n{screen}"
    );
    let events: Vec<Value> = fixture.events();
    let ran: Vec<_> = events
        .iter()
        .filter(|e| e["type"] == "tool_result" && e["payload"]["success"] == true)
        .collect();
    assert_eq!(ran.len(), 2, "the granted reads did not run: {events:#?}");
}

#[test]
fn gate_yes_fs_read_pre_grants_the_reads_it_names() {
    let fixture = Fixture::new("batchpregrant");
    let files = outside_files(&fixture, "batchpregrant");
    let dir = files[0].parent().unwrap().to_path_buf();

    let provider = FakeProvider::start(vec![
        Reply::tools(&[
            ("Read", read_args(&files[0])),
            ("Read", read_args(&files[1])),
        ]),
        Reply::text("Read them."),
    ]);
    fixture.write_config(&config(&provider));

    let glob = format!("{}/**", dir.display());
    let run = fixture.cli(&["run", "--yes-fs-read", &glob, "read them"]);
    let screen = run.all();

    assert!(
        !screen.contains("PERMISSION REQUIRED"),
        "--yes-fs-read did not admit the reads it named:\n{screen}"
    );
    let events: Vec<Value> = fixture.events();
    let ran: Vec<_> = events
        .iter()
        .filter(|e| e["type"] == "tool_result" && e["payload"]["success"] == true)
        .collect();
    assert_eq!(
        ran.len(),
        2,
        "the pre-granted reads did not run: {events:#?}"
    );
}

#[test]
fn control_yes_fs_read_does_not_admit_a_path_outside_its_glob() {
    let fixture = Fixture::new("batchpregrantnarrow");
    let files = outside_files(&fixture, "batchpregrantnarrow");

    let provider = FakeProvider::start(vec![
        Reply::tools(&[("Read", read_args(&files[0]))]),
        Reply::text("Could not read it."),
    ]);
    fixture.write_config(&config(&provider));

    let elsewhere = format!("{}/**", fixture.project().join("docs").display());
    let run = fixture.cli(&["run", "--yes-fs-read", &elsewhere, "read it"]);
    let screen = run.all();

    assert!(
        screen.contains("PERMISSION REQUIRED"),
        "a read outside the pre-granted glob was admitted anyway:\n{screen}"
    );
    let events: Vec<Value> = fixture.events();
    assert!(
        !events
            .iter()
            .any(|e| e["type"] == "tool_result" && e["payload"]["success"] == true),
        "the ungranted read ran: {events:#?}"
    );
    assert!(
        !run.ok && screen.contains("waiting for an answer"),
        "the ungranted read was neither refused nor left waiting for an answer:\n{screen}"
    );
}
