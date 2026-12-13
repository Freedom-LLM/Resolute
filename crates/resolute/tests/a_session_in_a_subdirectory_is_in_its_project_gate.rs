mod common;

use common::{FakeProvider, Fixture, Reply, processes};

fn read_the_project_config_at(said: &str, project: &std::path::Path) -> bool {
    said.contains(&format!("project configuration at {}", project.join(".resolute/config.toml").display()))
}

fn run_in(fixture: &Fixture, dir: &std::path::Path) -> common::Run {
    let out = processes::Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(["run", "say hello"])
            .current_dir(dir)
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the run starts"),
    )
    .typed_output("/end\n")
    .expect("the run finishes");
    common::Run {
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        ok: out.status.success(),
        code: out.status.code(),
    }
}

fn configured(fixture: &Fixture, provider: &FakeProvider) {
    fixture.write_config(&format!(
        "[dashboard]\nenabled = false\n\n[model]\nbackend = \"custom\"\nid = \"test/user-model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
}

fn project_at(fixture: &Fixture, dir: &std::path::Path, model: &str) {
    std::fs::create_dir_all(dir.join(".resolute")).unwrap();
    std::fs::write(dir.join(".resolute/config.toml"), format!("[model]\nid = \"{model}\"\n")).unwrap();
    fixture.made_a_project(dir);
}

#[test]
fn gate_a_session_started_in_a_subdirectory_runs_under_its_projects_configuration_and_says_where() {
    let provider = FakeProvider::start(vec![Reply::text("Hello.")]);
    let fixture = Fixture::new("project-from-subdir");
    configured(&fixture, &provider);
    let project = fixture.project();
    project_at(&fixture, &project, "test/project-model");
    let below = project.join("src/deep");
    std::fs::create_dir_all(&below).unwrap();

    let ran = run_in(&fixture, &below);
    let session_project = fixture.events()[0]["payload"]["project_path"].as_str().unwrap_or_default().to_string();
    println!("{}\n{session_project}", ran.all());

    assert!(!provider.requests().is_empty(), "the fixture: no turn reached the model: {}", ran.all());
    assert!(
        read_the_project_config_at(&ran.all(), &project),
        "a session started in a subdirectory ran without reading its project's configuration: {}",
        ran.all()
    );
    assert_eq!(
        std::fs::canonicalize(&session_project).ok(),
        std::fs::canonicalize(&project).ok(),
        "the session's project is the subdirectory, so its memory and cabinet are not the project's"
    );
    assert!(
        ran.all().contains(&format!("Project root: {}", project.display())),
        "the run does not say which project root it chose: {}",
        ran.all()
    );
}

#[test]
fn gate_in_nested_projects_the_nearest_one_is_the_project() {
    let provider = FakeProvider::start(vec![Reply::text("Hello.")]);
    let fixture = Fixture::new("project-nested");
    configured(&fixture, &provider);
    let outer = fixture.project();
    project_at(&fixture, &outer, "test/outer-model");
    let inner = outer.join("libs/inner");
    project_at(&fixture, &inner, "test/inner-model");
    let below = inner.join("src");
    std::fs::create_dir_all(&below).unwrap();

    let ran = run_in(&fixture, &below);
    println!("{}", ran.all());
    assert!(!provider.requests().is_empty(), "the fixture: no turn reached the model: {}", ran.all());
    assert!(
        read_the_project_config_at(&ran.all(), &inner) && !read_the_project_config_at(&ran.all(), &outer),
        "the nearest project's configuration was not the one read: {}",
        ran.all()
    );
}

#[test]
fn control_a_directory_with_no_project_above_it_is_its_own_project_and_says_nothing() {
    let provider = FakeProvider::start(vec![Reply::text("Hello.")]);
    let fixture = Fixture::new("project-none");
    configured(&fixture, &provider);
    let ran = run_in(&fixture, &fixture.project());
    assert!(!provider.requests().is_empty(), "{}", ran.all());
    assert!(!ran.all().contains("Project root") && !ran.all().contains("project configuration at"), "{}", ran.all());
}

#[test]
fn gate_a_command_run_in_a_subdirectory_reads_its_projects_configuration() {
    let fixture = Fixture::new("project-config-from-subdir");
    fixture.write_config("max_turns = 7\n");
    let project = fixture.project();
    std::fs::create_dir_all(project.join(".resolute")).unwrap();
    std::fs::write(project.join(".resolute/config.toml"), "max_turns = 3\n").unwrap();
    fixture.made_a_project(&project);
    let below = project.join("src");
    std::fs::create_dir_all(&below).unwrap();

    let out = processes::Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(["config", "get", "max_turns"])
            .current_dir(&below)
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the command starts"),
    )
    .output()
    .expect("the command runs");
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert_eq!(
        said.trim(),
        "3",
        "a command run in a subdirectory of a project that tightened `max_turns` read the operator's value: {said}"
    );
}
