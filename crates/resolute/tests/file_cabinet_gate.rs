mod common;

use std::os::unix::fs::MetadataExt;

use common::{FakeProvider, Fixture, Reply, events_of};

fn model_config(provider: &FakeProvider) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url()
    )
}

fn document() -> String {
    let mut body = String::new();
    for n in 0..300 {
        body.push_str(&format!(
            "line {n}: the same quarterly report both sessions read\n"
        ));
    }
    assert!(body.len() > 4096);
    body
}

fn session_reading(fixture: &Fixture, name: &str) -> (String, String) {
    let path = fixture.project().join(name);
    std::fs::write(&path, document()).unwrap();

    let provider = FakeProvider::start(vec![
        Reply::tool("Read", &format!("{{\"path\":\"{}\"}}", path.display())),
        Reply::text("Read it."),
    ]);
    fixture.write_config(&model_config(&provider));

    let run = fixture.cli(&["run", "read the report"]);
    assert!(
        run.all().contains("Read it."),
        "the turn did not finish: {}",
        run.all()
    );

    let events = fixture.events();
    let result = events_of(&events, "tool_result")
        .into_iter()
        .find(|r| r["payload"]["tool"].as_str() == Some("Read"))
        .expect("the read is in the log");
    assert_eq!(
        result["payload"]["storage"].as_str(),
        Some("spilled"),
        "the fixture is not oversized, so nothing was filed: {:#?}",
        result["payload"]
    );
    let hash = result["payload"]["blob_hash"]
        .as_str()
        .expect("a spilled result names its document")
        .to_string();
    let session = result["session"].as_str().expect("session id").to_string();
    (session, hash)
}

fn session_blob(fixture: &Fixture, session: &str, hash: &str) -> std::path::PathBuf {
    fixture
        .home()
        .join("sessions")
        .join(session)
        .join("cache")
        .join(hash)
}

fn cabinet_copy(fixture: &Fixture, hash: &str) -> std::path::PathBuf {
    let drawer = resolute::context::cabinet::drawer_for(&fixture.project().display().to_string());
    fixture
        .home()
        .join("cabinet")
        .join("projects")
        .join(drawer)
        .join(hash)
}

#[test]
fn gate_clearing_one_session_does_not_gut_another_holding_the_same_document() {
    let fixture = Fixture::new("cabshare");

    let (first, hash) = session_reading(&fixture, "report-a.txt");
    let (second, hash_two) = session_reading(&fixture, "report-b.txt");
    assert_ne!(first, second, "both reads landed in one session");
    assert_eq!(
        hash, hash_two,
        "identical documents were given different names, so nothing can be shared"
    );

    let filed = cabinet_copy(&fixture, &hash);
    assert!(
        filed.exists(),
        "an oversized tool result did not reach the {}: {filed:?}",
        resolute::context::cabinet::USER_TERM
    );

    let links = std::fs::metadata(&filed).unwrap().nlink();
    assert_eq!(
        links, 3,
        "expected the cabinet's copy plus one per session; a count of 1 means \
         the sessions have their own copies and nothing is shared, and anything \
         else means the counting is wrong"
    );

    std::fs::remove_dir_all(fixture.home().join("sessions").join(&first)).unwrap();

    let survivor = session_blob(&fixture, &second, &hash);
    assert!(
        survivor.exists(),
        "clearing one session gutted another that never asked for it — the exact \
         failure content-addressed storage makes possible"
    );
    assert!(
        std::fs::read_to_string(&survivor)
            .unwrap()
            .contains("line 42"),
        "the surviving session's document is not the document"
    );
    assert!(
        filed.exists(),
        "the cabinet's own copy went with the session"
    );
    assert_eq!(
        std::fs::metadata(&filed).unwrap().nlink(),
        2,
        "the reference count did not follow the deletion"
    );
}

#[test]
fn control_a_small_result_is_not_filed() {
    let fixture = Fixture::new("cabsmall");
    let path = fixture.project().join("small.txt");
    std::fs::write(&path, "alpha\nbeta\n").unwrap();

    let provider = FakeProvider::start(vec![
        Reply::tool("Read", &format!("{{\"path\":\"{}\"}}", path.display())),
        Reply::text("Read it."),
    ]);
    fixture.write_config(&model_config(&provider));
    let run = fixture.cli(&["run", "read the small one"]);
    assert!(run.all().contains("Read it."), "{}", run.all());

    let events = fixture.events();
    let result = events_of(&events, "tool_result")
        .into_iter()
        .find(|r| r["payload"]["tool"].as_str() == Some("Read"))
        .expect("the read is in the log");
    assert_eq!(result["payload"]["storage"].as_str(), Some("inline"));

    let cabinet = fixture.home().join("cabinet");
    let filed_count = documents_under(&cabinet);
    assert_eq!(
        filed_count, 0,
        "a small result was filed, so every trivial tool call becomes a \
         permanent record the user is asked to review"
    );
}

#[test]
fn control_the_cabinet_is_not_readable_by_another_local_account() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = Fixture::new("cabperms");
    let (_, hash) = session_reading(&fixture, "report.txt");
    let dir = cabinet_copy(&fixture, &hash)
        .parent()
        .unwrap()
        .to_path_buf();

    let mode = std::fs::metadata(&dir).unwrap().permissions().mode();
    assert_eq!(
        mode & 0o077,
        0,
        "a permanent record of everything an agent has read is readable by other \
         local accounts: {mode:o}"
    );
}

fn documents_under(dir: &std::path::Path) -> usize {
    let mut count = 0;
    for entry in common::reads::absent_or_list(dir) {
        let path = entry.path();
        if path.is_dir() {
            count += documents_under(&path);
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.len() == 64 && name.chars().all(|c| c.is_ascii_hexdigit()) {
            count += 1;
        }
    }
    count
}
