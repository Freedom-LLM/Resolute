mod common;

use common::{FakeProvider, Fixture, Reply};

const TAIL_MARKER: &str = "ZZ-TAIL-MARKER-4417";

const LINES: usize = 4_000;

#[test]
fn gate_the_tail_of_a_long_bash_output_reaches_the_event_log() {
    let fixture = Fixture::new("bashtail");
    let padding = "padding line ................................................\n";
    let mut body = padding.repeat(LINES);
    body.push_str(TAIL_MARKER);
    body.push('\n');
    std::fs::write(fixture.project().join("long.txt"), &body).unwrap();

    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", "{\"command\": \"cat long.txt\"}"),
        Reply::text("done"),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"evidence:./**\"\n",
        provider.base_url(),
    ));

    let said = fixture.cli(&["run", "run the command"]).all();
    println!("--- resolute run ---\n{said}");

    let events = fixture.events();
    let results: Vec<&serde_json::Value> = events
        .iter()
        .filter(|e| e["type"] == "tool_result")
        .collect();
    assert!(
        !results.is_empty(),
        "no tool_result was logged, so this gate proved nothing: {said}"
    );

    let logged = results
        .iter()
        .map(|e| e.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    let in_payload = logged.contains(TAIL_MARKER);
    let in_blob = blob_contains(&fixture, TAIL_MARKER);
    assert!(
        in_payload || in_blob,
        "the tail of the output never reached the log — it was cut inside the \
         tool, which is what ingestion stubbing exists to prevent.\n{logged}"
    );

    assert!(
        results
            .iter()
            .any(|e| e["payload"]["stubbed_at_ingestion"] == true),
        "the whole output reached the log and NOTHING stubbed it, so the model \
         is handed all of it:\n{logged}"
    );

    assert!(
        !events
            .iter()
            .any(|e| e["type"] == "tool_call" && e.to_string().contains(TAIL_MARKER)),
        "the marker is in the command text, so finding it proves nothing"
    );
    assert!(
        results.iter().any(|e| e["payload"]["success"] == true),
        "the Bash call did not succeed, so this gate proved nothing:\n{logged}"
    );
}

fn blob_contains(fixture: &Fixture, needle: &str) -> bool {
    fn walk(dir: &std::path::Path, needle: &str) -> bool {
        for entry in common::reads::absent_or_list(dir) {
            let path = entry.path();
            if path.is_dir() {
                if path.file_name().is_some_and(|n| n == "cache") {
                    if walk(&path, needle) {
                        return true;
                    }
                } else if walk(&path, needle) {
                    return true;
                }
            } else if path
                .parent()
                .is_some_and(|p| p.file_name().is_some_and(|n| n == "cache"))
                && common::reads::absent_or_read(&path).contains(needle)
            {
                return true;
            }
        }
        false
    }
    walk(&fixture.home().join("sessions"), needle)
}
