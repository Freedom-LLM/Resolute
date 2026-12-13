#[path = "common/pinned_grants.rs"]
mod pinned_grants;

mod common;

#[path = "common/reads.rs"]
mod reads;

#[path = "common/source.rs"]
mod source;

use common::{FakeProvider, Fixture, Reply};

const TURN: &str = "crates/resolute/src/session/turn.rs";
const REACH: &str = "crates/resolute/src/sandbox/reach.rs";
const GRANTS: &str = "crates/resolute/src/sandbox/grants.rs";

fn repository_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate sits two directories below the repository root")
        .to_path_buf()
}

fn read(rel: &str) -> String {
    source::strip_test_blocks(&reads::must_read(&repository_root().join(rel)))
}

fn declaration_of(source: &str, variant: &str) -> String {
    let at = source
        .find(variant)
        .unwrap_or_else(|| panic!("`{variant}` is not declared anywhere"));
    let tail = &source[at..];
    let open = tail
        .find('{')
        .unwrap_or_else(|| panic!("`{variant}` declares no fields"));
    let close = tail[open..]
        .find('}')
        .unwrap_or_else(|| panic!("`{variant}` never closes"));
    tail[..open + close + 1].to_string()
}

fn ran_under_a_bash_grant(tag: &str, command: &str) -> Vec<serde_json::Value> {
    let fixture = Fixture::new(tag);
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Bash",
            &serde_json::json!({ "command": command }).to_string(),
        ),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key-that-is-long\"\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n",
        provider.base_url(),
    ));
    fixture.cli(&["run", "do it"]);
    fixture.events()
}

fn ran_under_a_standing_grant(tag: &str) -> Vec<serde_json::Value> {
    let fixture = Fixture::new(tag);
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Write",
            &serde_json::json!({"path": "made.txt", "content": "hello"}).to_string(),
        ),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key-that-is-long\"\n\
         [[grants]]\ntool = \"Write\"\nscope = \"write:./**\"\n",
        provider.base_url(),
    ));
    fixture.cli(&["run", "write the file"]);
    fixture.events()
}

#[test]
fn a_call_a_standing_grant_allowed_says_so_in_the_log() {
    let events = ran_under_a_standing_grant("standinggrantlogged");

    let wrote = events
        .iter()
        .find(|e| {
            e["type"].as_str() == Some("tool_result")
                && e["payload"]["tool"].as_str() == Some("Write")
        })
        .unwrap_or_else(|| panic!("the call never ran, so nothing is measured: {events:#?}"));
    assert_eq!(
        wrote["payload"]["success"].as_bool(),
        Some(true),
        "the write a standing grant covers did not happen: {wrote:#?}"
    );

    let granted = events
        .iter()
        .find(|e| e["type"].as_str() == Some("perm_grant"))
        .unwrap_or_else(|| {
            panic!(
                "a call ran because a grant already covered it and the log holds no \
                 record of the permission at all, so what happened cannot be told \
                 from a session where nothing was ever asked: {events:#?}"
            )
        });
    assert_eq!(
        granted["payload"]["decision"].as_str(),
        Some("granted_standing"),
        "the log does not say where the answer came from: {granted:#?}"
    );
    assert_eq!(
        granted["payload"]["scope"].as_str(),
        Some("write:./**"),
        "the log does not name the grant that covered the call, so an operator \
         reading it cannot tell which of their grants let it through: {granted:#?}"
    );
    assert_eq!(
        granted["payload"]["tool"].as_str(),
        Some("Write"),
        "the record does not name the tool it covered: {granted:#?}"
    );
    assert!(
        granted["seq"].as_u64() < wrote["seq"].as_u64(),
        "the permission is recorded after the call it allowed"
    );
}

#[test]
fn what_allowed_a_call_without_asking_is_carried_out_of_the_decision() {
    let grants = read(GRANTS);
    for (variant, carries) in [
        ("AllowedByStanding", ["covered_by: String", "granted_by: Option<String>"]),
        ("AllowedBySession", ["covered_by: String", "granted_by: Option<String>"]),
    ] {
        let declared = declaration_of(&grants, variant);
        for field in carries {
            assert!(
                declared.contains(field),
                "a decision that `{variant}` allowed a call does not carry `{field}`, \
                 so nothing downstream can record which grant it was or who gave \
                 it:\n{declared}"
            );
        }
    }
    assert!(
        grants.contains("fn covers_when_the_place_is_known(&self, class: &str, path: &str, placed: bool)"),
        "a scope cannot be asked whether it covers a call whose place nobody read"
    );
    assert_eq!(
        grants.matches("covered_by: held.scope.as_str().to_string()").count(),
        2,
        "a decision names something other than the scope of the grant that matched, \
         so the log can name a grant that did not cover the call"
    );
}

#[test]
fn both_ways_a_grant_can_already_cover_a_call_are_recorded() {
    let turn = read(TURN);
    for (branch, decision) in [
        ("Decision::AllowedByStanding {", "granted_standing"),
        ("Decision::AllowedBySession {", "granted_session_held"),
    ] {
        let at = turn
            .rfind(branch)
            .unwrap_or_else(|| panic!("nothing handles `{branch}`"));
        let tail = &turn[at..(at + 600).min(turn.len())];
        assert!(
            tail.contains("record_grant_already_given("),
            "a call allowed by `{branch}` is not recorded, so the log shows it as \
             though no permission was ever involved:\n{tail}"
        );
        assert!(
            tail.contains(&format!("\"{decision}\"")),
            "a call allowed by `{branch}` is not recorded as `{decision}`:\n{tail}"
        );
        assert!(
            tail.contains("granted_by.as_deref()"),
            "a call allowed by `{branch}` is recorded without the grant's own granter, \
             so the log names a decider nobody made:\n{tail}"
        );
    }
    let recorded = turn
        .split_once("fn record_grant_already_given(")
        .map(|(_, tail)| tail.to_string())
        .expect("nothing records a grant that already covered a call");
    assert!(
        recorded.contains("if covered_by.is_empty() {"),
        "a decision that names no grant is recorded anyway, so the log claims a \
         grant covered a call when the answer came from somewhere else"
    );
    assert!(
        recorded.contains("session.record(\"perm_grant\", payload)"),
        "what is written down is not the kind of event an operator reads permissions \
         out of"
    );
}

#[test]
fn a_grant_scoped_to_a_place_does_not_cover_a_write_whose_place_nobody_could_read() {
    let events = ran_under_a_bash_grant(
        "hiddentarget",
        "X=/etc/resolute_probe_target; echo written > \"$X\"",
    );
    let asked = events
        .iter()
        .find(|e| e["type"].as_str() == Some("perm_request"));
    assert!(
        asked.is_some(),
        "a grant written for one place covered a write the check could not place at \
         all, so a grant an operator reads as covering their own project let a \
         write go \
         anywhere their account can reach: {events:#?}"
    );
    let granted = events
        .iter()
        .find(|e| e["type"].as_str() == Some("perm_grant") && matches!(e["payload"]["decision"].as_str(), Some("granted_standing" | "granted_session_held")));
    assert!(
        granted.is_none(),
        "the log says a grant covered a call whose place nobody could read: \
         {granted:#?}"
    );
}

#[test]
fn a_command_the_reader_cannot_read_is_asked_about_under_a_standing_grant() {
    let events = ran_under_a_bash_grant("unreadablecommand", "true");
    assert!(
        events
            .iter()
            .any(|e| e["type"].as_str() == Some("perm_request")),
        "a command the reader could not read was let through by a grant written for a \
         place, so the grant covered a call nobody could say the reach of: {events:#?}"
    );
}

#[test]
fn control_a_command_the_reader_reads_as_writing_nothing_keeps_its_grant() {
    let events = ran_under_a_bash_grant("readcommand", "ls");
    assert!(
        events
            .iter()
            .all(|e| e["type"].as_str() != Some("perm_request")),
        "a command the reader reads as writing nothing was put to the operator, so the \
         rule above asks about everything and proves nothing: {events:#?}"
    );
}

#[test]
fn control_a_grant_scoped_to_a_place_still_covers_a_write_into_that_place() {
    let events = ran_under_a_bash_grant("readabletarget", "echo written > inside.txt");
    assert!(
        events
            .iter()
            .all(|e| e["type"].as_str() != Some("perm_request")),
        "a write the grant plainly covers was put to the operator anyway, so the rule \
         above refuses everything and proves nothing: {events:#?}"
    );
    let granted = events
        .iter()
        .find(|e| e["type"].as_str() == Some("perm_grant"))
        .unwrap_or_else(|| panic!("the grant that covered it is not recorded: {events:#?}"));
    assert_eq!(
        granted["payload"]["scope"].as_str(),
        Some("write:./**"),
        "the record does not name the grant that covered it: {granted:#?}"
    );
}

#[test]
fn what_decides_a_place_is_known_reads_the_targets_out_of_the_command() {
    let turn = read(TURN);
    let at = turn
        .find("fn where_it_writes_is_known(")
        .expect("nothing decides whether a command's target could be read");
    let asks = turn.get(at..(at + 700).min(turn.len())).unwrap_or(&turn[at..]);
    assert!(
        asks.contains("crate::sandbox::reach::shell_write_place_known(command, layer"),
        "where a write goes is no longer decided by the reader the shell gate measures:\n{asks}"
    );
    let reach = read(REACH);
    let at = reach
        .find("pub fn shell_write_place_known(")
        .expect("nothing decides whether a command's target could be read");
    assert!(reach[at..].contains("shell_place_known_with_isolation(command, layer, cwd, home"));
    let at = reach.find("pub fn shell_place_known_with_isolation(").expect("the isolation-aware target reader is missing");
    let held = reach.get(at..(at + 1400).min(reach.len())).unwrap_or(&reach[at..]);
    assert!(
        held.contains("classifier::literal_write_targets(command)")
            && held.contains("!targets.is_empty()"),
        "what decides whether a write has a place does not read the targets out of \
         the command:\n{held}"
    );
    assert!(
        held.contains("Some(Layer::Model | Layer::DefaultWrite) => return false"),
        "a command the reader could not read is taken to write somewhere known, so a \
         standing grant covers it:\n{held}"
    );
    assert!(
        turn.contains("where_it_writes_is_known(call, &path, pipeline_layer, cwd, grants.sandbox.confines())"),
        "the rule is written and nothing asks it"
    );
}

#[test]
fn a_grant_for_the_first_path_of_a_diff_does_not_read_its_second_outside_the_project() {
    let fixture = Fixture::new("diff-second-path");
    std::fs::create_dir_all(fixture.root.join("outside")).unwrap();
    let outside = fixture.root.join("outside").join("outside-secret.txt");
    std::fs::write(&outside, "kept outside the project\n").unwrap();
    std::fs::write(fixture.project().join("inside.txt"), "kept inside the project\n").unwrap();
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Diff",
            &serde_json::json!({"source": "inside.txt", "target": outside.display().to_string()}).to_string(),
        ),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key-that-is-long\"\n\
         [[grants]]\ntool = \"Diff\"\nscope = \"evidence:./**\"\n",
        provider.base_url(),
    ));
    let run = fixture.cli_stdin(&["run", "compare them"], "n\n");
    let events = fixture.events();
    let granted = events.iter().any(|e| e["type"] == "perm_grant" && e["payload"]["tool"] == "Diff" && e["payload"]["decision"] == "granted_standing");
    let asked = events.iter().any(|e| e["type"] == "perm_request" && e["payload"]["tool"] == "Diff");
    let leaked = serde_json::to_string(&provider.requests()).unwrap_or_default().contains("kept outside the project");
    assert!(!granted && asked, "a grant naming only the project let Diff read a file outside it unasked: granted {granted}, asked {asked}\n{}", run.all());
    assert!(!leaked, "the outside file's text reached the model without a question");
}

#[test]
fn a_diff_into_the_data_folder_is_refused_before_any_question() {
    let fixture = Fixture::new("diff-data-folder");
    let kept = fixture.home().join("kept-by-resolute.txt");
    std::fs::write(&kept, "kept by resolute\n").unwrap();
    std::fs::write(fixture.project().join("inside.txt"), "kept inside the project\n").unwrap();
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Diff",
            &serde_json::json!({"source": "inside.txt", "target": kept.display().to_string()}).to_string(),
        ),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key-that-is-long\"\n",
        provider.base_url(),
    ));
    let run = fixture.cli_stdin(&["run", "compare them"], "y\n");
    let events = fixture.events();
    let asked = events.iter().any(|e| e["type"] == "perm_request" && e["payload"]["tool"] == "Diff");
    let refused = events.iter().any(|e| e["type"] == "tool_result" && e["payload"]["refused"] == true && e["payload"]["error"].as_str().is_some_and(|why| why.contains("protected")));
    let leaked = serde_json::to_string(&provider.requests()).unwrap_or_default().contains("kept by resolute");
    assert!(refused && !asked, "a Diff into Resolute's own data folder was offered for approval or ran: refused {refused}, asked {asked}\n{}", run.all());
    assert!(!leaked, "the data folder's text reached the model");
}

#[test]
fn control_a_diff_of_two_project_files_runs_under_a_project_grant() {
    let fixture = Fixture::new("diff-both-inside");
    std::fs::write(fixture.project().join("one.txt"), "one\n").unwrap();
    std::fs::write(fixture.project().join("two.txt"), "two\n").unwrap();
    let provider = FakeProvider::start(vec![
        Reply::tool("Diff", &serde_json::json!({"source": "one.txt", "target": "two.txt"}).to_string()),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key-that-is-long\"\n\
         [[grants]]\ntool = \"Diff\"\nscope = \"evidence:./**\"\n",
        provider.base_url(),
    ));
    let run = fixture.cli_stdin(&["run", "compare them"], "n\n");
    let events = fixture.events();
    let ran = events.iter().any(|e| e["type"] == "tool_result" && e["payload"]["tool"] == "Diff" && e["payload"]["success"] == true);
    let asked = events.iter().any(|e| e["type"] == "perm_request" && e["payload"]["tool"] == "Diff");
    assert!(ran && !asked, "a Diff of two project files was asked about or did not run: ran {ran}, asked {asked}\n{}", run.all());
}

#[test]
fn control_a_grant_that_names_both_places_of_a_diff_covers_it() {
    let fixture = Fixture::new("diff-both-granted");
    let place = fixture.root.join("granted-place");
    std::fs::create_dir_all(&place).unwrap();
    std::fs::write(place.join("one.txt"), "one\n").unwrap();
    std::fs::write(place.join("two.txt"), "two\n").unwrap();
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Diff",
            &serde_json::json!({"source": place.join("one.txt").display().to_string(), "target": place.join("two.txt").display().to_string()}).to_string(),
        ),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key-that-is-long\"\n\
         {}",
        provider.base_url(),
        pinned_grants::folder("Diff", "evidence", &place),
    ));
    let run = fixture.cli_stdin(&["run", "compare them"], "n\n");
    let events = fixture.events();
    let granted = events.iter().any(|e| e["type"] == "perm_grant" && e["payload"]["tool"] == "Diff" && e["payload"]["decision"] == "granted_standing");
    let asked = events.iter().any(|e| e["type"] == "perm_request" && e["payload"]["tool"] == "Diff");
    assert!(granted && !asked, "a grant that names the place of both files did not cover the Diff: granted {granted}, asked {asked}\n{}", run.all());
}

#[test]
fn a_bash_grant_that_names_no_place_does_not_cover_a_read_outside_the_project() {
    let fixture = Fixture::new("bash-anywhere-read");
    let place = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("bash-anywhere-read-{}", std::process::id()));
    std::fs::create_dir_all(&place).unwrap();
    assert!(!resolute::sandbox::policy::declared_as_scratch(&place), "{} is declared scratch, so it is not outside the project", place.display());
    let outside = place.join("kept.txt");
    std::fs::write(&outside, "kept outside the project\n").unwrap();
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &serde_json::json!({"command": format!("cat '{}'", outside.display())}).to_string()),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key-that-is-long\"\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"evidence:**\"\n",
        provider.base_url(),
    ));
    let run = fixture.cli_stdin(&["run", "read it"], "n\n");
    let events = fixture.events();
    let granted = events.iter().any(|e| e["type"] == "perm_grant" && e["payload"]["tool"] == "Bash" && e["payload"]["decision"] == "granted_standing");
    let asked = events.iter().any(|e| e["type"] == "perm_request" && e["payload"]["tool"] == "Bash");
    let leaked = serde_json::to_string(&provider.requests()).unwrap_or_default().contains("kept outside the project");
    assert!(!granted && asked, "a Bash grant that names no place let a read outside the project run unasked: granted {granted}, asked {asked}\n{}", run.all());
    assert!(!leaked, "the outside file's text reached the model although the question was declined");
    let _ = std::fs::remove_dir_all(&place);
}
