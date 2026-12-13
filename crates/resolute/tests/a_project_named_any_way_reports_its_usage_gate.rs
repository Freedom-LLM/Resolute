mod common;

use common::{FakeProvider, Fixture, Reply};

#[test]
fn gate_usage_project_finds_the_sessions_whether_the_path_is_dot_slashed_relative_or_linked() {
    let provider = FakeProvider::start(vec![Reply::text("Hello.")]);
    let fixture = Fixture::new("usage-project-ways");
    fixture.write_config(&format!(
        "[dashboard]\nenabled = false\n\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
    let ran = fixture.cli_stdin(&["run", "say hello"], "/end\n");
    assert!(ran.ok, "the fixture: no session ran: {}", ran.all());
    let project = fixture.project();
    let link = fixture.root.join("linked-project");
    std::os::unix::fs::symlink(&project, &link).unwrap();
    let name = project.file_name().unwrap().to_string_lossy().to_string();

    let exact = fixture.cli(&["usage", "--project", project.to_str().unwrap()]);
    assert!(exact.stdout.contains("Sessions: 1"), "the fixture: the exact path finds nothing: {}", exact.all());
    for given in [
        ".".to_string(),
        format!("{}/", project.display()),
        link.display().to_string(),
        format!("../{name}"),
    ] {
        let asked = fixture.cli(&["usage", "--project", &given]);
        println!("{given}: {}", asked.all());
        assert!(
            asked.stdout.contains("Sessions: 1"),
            "`usage --project {given}` names the project the session ran in and reports none: {}",
            asked.all()
        );
    }
}
