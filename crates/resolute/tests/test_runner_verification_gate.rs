mod common;

use common::{FakeProvider, Fixture, Reply};

fn classes_in_order(tag: &str) -> Vec<(String, String)> {
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", "{\"command\":\"pytest -q\"}"),
        Reply::tool("Bash", "{\"command\":\"echo hello > notes.txt\"}"),
        Reply::tool("Bash", "{\"command\":\"pytest -q\"}"),
        Reply::tool("Bash", "{\"command\":\"whoami\"}"),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\
         [bash_allowlist]\ncommands = [\"+pytest\"]\n\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"evidence:./**\"\n",
        provider.base_url(),
    ));

    use std::os::unix::fs::PermissionsExt;
    let bin = fixture.project().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("pytest"), "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(bin.join("pytest"), std::fs::Permissions::from_mode(0o755)).unwrap();
    fixture.cli_stdin_with_bash_path(&[
        "run",
        "--mode",
        "deep-reasoning",
        "test, then write, then test again",
    ], "", &bin);

    let mut command = String::new();
    fixture.events().into_iter().filter_map(|event| {
        if event["type"] == "tool_call" {
            command = event["payload"]["args"]["command"].as_str().unwrap_or_default().to_string();
            None
        } else if event["type"] == "tool_result" {
            Some((command.clone(), event["action_class"].as_str()?.to_string()))
        } else {
            None
        }
    }).collect()
}

#[test]
fn gate_a_test_runner_after_a_write_to_the_project_is_verification() {
    let classes = classes_in_order("testrunclass");
    assert_eq!(
        classes.len(),
        4,
        "the session did not classify four bash calls: {classes:?}"
    );

    assert_eq!(
        classes[0],
        ("pytest -q".to_string(), "verification".to_string()),
        "an executed successful check was not recorded as verification: {classes:?}"
    );

    assert_eq!(
        classes[1].1, "write",
        "the redirect was not classified write, so there is no write to be \
         preceded by: {classes:?}"
    );

    assert_eq!(
        classes[2],
        ("pytest -q".to_string(), "verification".to_string()),
        "a test runner preceded by a write to the same project is \
         verification: {classes:?}"
    );

    assert_eq!(
        classes[3],
        ("whoami".to_string(), "evidence".to_string()),
        "a pathless command that is not a test runner was promoted by the \
         write: {classes:?}"
    );
}

#[test]
fn an_executed_check_is_verified_without_weakening_execution_approval() {
    use std::os::unix::fs::PermissionsExt;
    for allowed in [false, true] {
        let fixture = Fixture::new(if allowed { "check-approved" } else { "check-denied" });
        let bin = fixture.project().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("pytest"), "#!/bin/sh\nprintf ran > check-ran\n").unwrap();
        std::fs::set_permissions(bin.join("pytest"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let provider = FakeProvider::start(vec![Reply::tool("Write", "{\"path\":\"source.txt\",\"content\":\"changed\"}"), Reply::tool("Bash", "{\"command\":\"pytest -q\"}"), Reply::text("write"), Reply::text("Done.")]);
        let bash = if allowed { "[bash_allowlist]\ncommands=['+pytest']\n[[grants]]\ntool='Bash'\nscope='write:./**'\n" } else { "" };
        fixture.write_config(&format!("[model]\nbackend='custom'\nid='test/model'\nbase_url='{}'\napi_key='fixture-token'\n[[grants]]\ntool='Write'\nscope='write:./**'\n{bash}", provider.base_url()));
        let run = fixture.cli_stdin_with_bash_path(&["run", "perform the check"], "", &bin);
        assert_eq!(fixture.project().join("check-ran").exists(), allowed, "{}", run.all());
        let events = fixture.events();
        let result = events.iter().find(|event| event["type"] == "tool_result" && event["payload"]["tool"] == "Bash").unwrap();
        assert_eq!(result["action_class"], if allowed { "verification" } else { "write" }, "{}", run.all());
        assert_eq!(events.iter().any(|event| event["type"] == "perm_request" && event["payload"]["tool"] == "Bash"), !allowed);
    }
}

#[test]
fn a_failing_test_run_is_a_check_and_not_another_unverified_write() {
    use std::os::unix::fs::PermissionsExt;
    for fourth_is_a_test_run in [true, false] {
        let fixture = Fixture::new(if fourth_is_a_test_run { "failing-check" } else { "fourth-write" });
        let bin = fixture.project().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("pytest"), "#!/bin/sh\nexit 1\n").unwrap();
        std::fs::set_permissions(bin.join("pytest"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let fourth = if fourth_is_a_test_run {
            Reply::tool("Bash", "{\"command\":\"pytest -q\"}")
        } else {
            Reply::tool("Write", "{\"path\":\"d.txt\",\"content\":\"d\"}")
        };
        let provider = FakeProvider::start(vec![
            Reply::tool("Write", "{\"path\":\"a.txt\",\"content\":\"a\"}"),
            Reply::tool("Write", "{\"path\":\"b.txt\",\"content\":\"b\"}"),
            Reply::tool("Write", "{\"path\":\"c.txt\",\"content\":\"c\"}"),
            fourth,
            Reply::text("write"),
            Reply::text("Done."),
        ]);
        fixture.write_config(&format!(
            "[model]\nbackend='custom'\nid='test/model'\nbase_url='{}'\napi_key='fixture-token'\n\
             [[grants]]\ntool='Write'\nscope='write:./**'\n[[grants]]\ntool='Bash'\nscope='write:./**'\n",
            provider.base_url()
        ));
        let run = fixture.cli_stdin_with_bash_path(&["run", "--mode", "deep-reasoning", "write three files, then one more step"], "", &bin);
        let events = fixture.events();
        let results: Vec<String> = events
            .iter()
            .filter(|event| event["type"] == "tool_result")
            .map(|event| event["payload"]["tool"].as_str().unwrap_or_default().to_string())
            .collect();
        let expected = if fourth_is_a_test_run { ["Write", "Write", "Write", "Bash"] } else { ["Write"; 4] };
        assert_eq!(results, expected, "the four calls did not all run: {}", run.all());
        let nudged = events
            .iter()
            .any(|event| event["type"] == "fragment_fired" && event["payload"]["trigger"] == "writes_without_verification");
        assert_eq!(
            nudged,
            !fourth_is_a_test_run,
            "{}: {}",
            if fourth_is_a_test_run {
                "a test run that failed was counted as a fourth write without verification"
            } else {
                "four writes in a row did not draw the verification nudge, so the absence above measures nothing"
            },
            run.all()
        );
    }
}
