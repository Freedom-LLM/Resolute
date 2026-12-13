mod common;

use common::{FakeProvider, Fixture, Reply};
#[path = "common/reads.rs"]
mod reads;

fn spawn_results(fixture: &Fixture) -> Vec<serde_json::Value> {
    reads::absent_or_list(&fixture.home().join("sessions"))
        .into_iter()
        .flat_map(|entry| {
            reads::absent_or_read(&entry.path().join("events.jsonl"))
                .lines()
                .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
                .filter(|e| e["type"] == "tool_result" && e["payload"]["tool"] == "Spawn")
                .collect::<Vec<_>>()
        })
        .collect()
}

fn parent_spawning_a_child_that_sleeps(tag: &str, seconds: u32, args: &[&str]) -> (Fixture, std::time::Duration, String) {
    let fixture = Fixture::new(tag);
    let provider = FakeProvider::start(vec![
        Reply::tool("Spawn", "{\"goal\":\"take a long look\",\"timeout_sec\":600}"),
        Reply::tool("Bash", &format!("{{\"command\":\"sleep {seconds}\"}}")),
        Reply::text("REPORT: looked."),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [[grants]]\ntool = \"Spawn\"\nscope = \"neutral:**\"\n\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"evidence:./**\"\n\n\
         [bash_allowlist]\ncommands = [\"+sleep\"]\n",
        provider.base_url()
    ));
    let started = std::time::Instant::now();
    let mut argv = vec!["run", "--no-setup"];
    argv.extend_from_slice(args);
    argv.push("get a second opinion");
    let run = fixture.cli(&argv);
    (fixture, started.elapsed(), run.all())
}

#[test]
fn a_child_given_more_time_than_its_parent_has_left_stops_with_the_parent() {
    let (fixture, took, said) = parent_spawning_a_child_that_sleeps("child-parent-time", 20, &["--timeout", "3"]);
    assert!(
        took < std::time::Duration::from_secs(14),
        "a parent given 3 seconds waited {took:?} on a child given 600:\n{said}"
    );
    let results = spawn_results(&fixture);
    assert_eq!(results.len(), 1, "the Spawn call recorded no single result: {results:#?}\n{said}");
    assert_eq!(results[0]["payload"]["success"], false, "{:#}", results[0]);
    assert_eq!(results[0]["payload"]["result"]["failure_reason"], "timeout", "{:#}", results[0]);
    let told: String = said.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        told.contains("failed: the parent's turn ran out"),
        "the operator was not told the parent's time stopped the child:\n{said}"
    );
}

#[test]
fn control_a_child_that_answers_in_time_reports_to_its_parent() {
    let (fixture, _took, said) = parent_spawning_a_child_that_sleeps("child-parent-time-control", 1, &[]);
    let results = spawn_results(&fixture);
    assert_eq!(results.len(), 1, "the Spawn call recorded no single result: {results:#?}\n{said}");
    assert_eq!(results[0]["payload"]["success"], true, "the control failed: {:#}\n{said}", results[0]);
}
