mod common;

use common::{FakeProvider, Fixture, Reply};

fn model_config(provider: &FakeProvider) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\
         \n[[grants]]\ntool = \"memory\"\nscope = \"write:**\"\n",
        provider.base_url()
    )
}

fn install_agent(fixture: &Fixture, name: &str) {
    install_agent_assigned(fixture, name, &fixture.project().display().to_string());
}

fn install_agent_assigned(fixture: &Fixture, name: &str, project: &str) {
    let dir = fixture.root.join(format!("pkg-{name}"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[agent]\nname = \"{name}\"\nversion = \"1.0.0\"\n\
             summary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
             [identity]\nrole = \"researcher\"\n\
             persona = \"{name} validates every source before surfacing a claim.\"\n\n\
             [runtime]\nmodel = \"test/model\"\n\n\
             [memory]\nscope = \"agent\"\n\n\
             [schedule]\ntype = \"event-driven\"\n\n\
             [access]\nprojects = [\"{project}\"]\n"
        ),
    )
    .unwrap();
    let installed = fixture.cli(&["agent", "install", dir.to_str().unwrap()]);
    assert!(installed.ok, "agent install failed: {}", installed.all());
    let activated = fixture.cli(&["agent", "activate", name]);
    assert!(activated.ok, "agent activate failed: {}", activated.all());
}

const TOPIC: &str = "vermilion-assay";
const DESCRIPTION: &str = "How the assay house quotes a vermilion sample";
const CONTENT: &str = "The assay house quotes by the gram, not by the batch.";

fn index_line() -> String {
    format!("- [{TOPIC}]({TOPIC}.md): {DESCRIPTION}")
}

fn write_call() -> Reply {
    Reply::tool(
        "memory",
        &serde_json::json!({
            "action": "write",
            "topic": TOPIC,
            "description": DESCRIPTION,
            "content": CONTENT,
        })
        .to_string(),
    )
}

fn request_body(request: &serde_json::Value) -> String {
    request.to_string()
}

#[test]
fn what_an_agent_remembers_in_one_wake_is_in_its_preload_at_the_next() {
    let provider = FakeProvider::start(vec![
        write_call(),
        Reply::text("Recorded what the assay house quotes."),
        Reply::text("Yes — by the gram, as I noted."),
    ]);
    let fixture = Fixture::new("memory-partition-wake");
    fixture.made_a_project(&fixture.project());
    fixture.write_config(&model_config(&provider));
    install_agent(&fixture, "scout");

    let first = fixture.cli(&[
        "task",
        "assign",
        "scout",
        "Learn how the assay house quotes",
    ]);
    println!("{}", first.all());
    assert!(
        first.all().contains("woke and worked it"),
        "the agent was never woken: {}",
        first.all()
    );

    let agent_dir = fixture.home().join("memory").join("agent_scout");
    let topic =
        std::fs::read_to_string(agent_dir.join(format!("{TOPIC}.md"))).unwrap_or_else(|err| {
            panic!(
                "no topic in the agent partition ({err}). {}",
                listing(&fixture)
            )
        });
    assert!(topic.contains(CONTENT), "{topic}");
    let index = common::reads::absent_or_read(&agent_dir.join("MEMORY.md"));
    assert!(
        index.contains(&index_line()),
        "the agent's own index does not carry the topic: {index}"
    );

    let project_dir = resolute::memory::project_dir(&resolute::storage::Layout::at(fixture.home()), &fixture.project().display().to_string());
    assert!(
        !project_dir.join(format!("{TOPIC}.md")).exists(),
        "the agent's own memory was written into the project partition too: {}",
        listing(&fixture)
    );

    let before = provider.requests().len();
    let second = fixture.cli(&[
        "task",
        "assign",
        "scout",
        "Report what the assay house does",
    ]);
    println!("{}", second.all());
    assert!(
        second.all().contains("woke and worked it"),
        "{}",
        second.all()
    );

    let requests = provider.requests();
    assert!(
        requests.len() > before,
        "the second wake sent the model nothing: {requests:#?}"
    );
    let second_request = request_body(&requests[before]);
    assert!(
        second_request.contains(&index_line()),
        "the second wake's preload does not carry what the first wake remembered. \
         The request was:\n{second_request}"
    );

    let first_request = request_body(&requests[0]);
    assert!(
        !first_request.contains(&index_line()),
        "the first wake's preload already carried a topic written during it — \
         the preload is frozen at session start:\n{first_request}"
    );
}

#[test]
fn a_second_agent_on_the_same_project_does_not_inherit_the_first_agents_memory() {
    let provider = FakeProvider::start(vec![
        write_call(),
        Reply::text("Recorded."),
        Reply::text("I have nothing on that."),
    ]);
    let fixture = Fixture::new("memory-partition-isolation");
    fixture.made_a_project(&fixture.project());
    fixture.write_config(&model_config(&provider));
    install_agent(&fixture, "scout");
    install_agent(&fixture, "auditor");

    assert!(
        fixture
            .cli(&[
                "task",
                "assign",
                "scout",
                "Learn how the assay house quotes"
            ])
            .all()
            .contains("woke and worked it")
    );
    let before = provider.requests().len();
    let audit = fixture.cli(&[
        "task",
        "assign",
        "auditor",
        "Say what you know of the assay house",
    ]);
    println!("{}", audit.all());
    assert!(
        audit.all().contains("woke and worked it"),
        "{}",
        audit.all()
    );

    let requests = provider.requests();
    assert!(requests.len() > before, "the auditor's wake sent nothing");
    let auditors = request_body(&requests[before]);
    assert!(
        !auditors.contains(&index_line()),
        "the auditor was preloaded with scout's memory:\n{auditors}"
    );

    assert!(
        fixture
            .home()
            .join("memory")
            .join("agent_scout")
            .join(format!("{TOPIC}.md"))
            .exists(),
        "scout wrote nothing at all, so the isolation claim proves nothing: {}",
        listing(&fixture)
    );
}

fn listing(fixture: &Fixture) -> String {
    let root = fixture.home().join("memory");
    let mut out = format!("{} holds:", root.display());
    let entries = match std::fs::read_dir(&root) {
        Ok(entries) => entries,
        Err(err) => return format!("{out} nothing that can be listed: {err}"),
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(err) => {
                out.push_str(&format!("\n  an entry that cannot be read: {err}"));
                continue;
            }
        };
        out.push_str(&format!("\n  {}", entry.file_name().to_string_lossy()));
        match std::fs::read_dir(entry.path()) {
            Ok(inner) => {
                for file in inner {
                    match file {
                        Ok(file) => out.push_str(&format!(
                            "\n    {}",
                            file.file_name().to_string_lossy()
                        )),
                        Err(err) => out
                            .push_str(&format!("\n    an entry that cannot be read: {err}")),
                    }
                }
            }
            Err(err) => out.push_str(&format!("\n    nothing that can be listed: {err}")),
        }
    }
    out
}

#[test]
fn an_operator_revocation_stops_the_agent_reaching_the_project_it_lost() {
    let project_write = |topic: &str| {
        Reply::tool(
            "memory",
            &serde_json::json!({
                "action": "write",
                "partition": "project",
                "topic": topic,
                "description": "What the assay house charges",
                "content": CONTENT,
            })
            .to_string(),
        )
    };
    let provider = FakeProvider::start(vec![
        project_write("before-revocation"),
        Reply::text("Recorded against the project."),
        project_write("after-revocation"),
        Reply::text("Reported what happened."),
    ]);
    let fixture = Fixture::new("access-overlay-binds");
    fixture.made_a_project(&fixture.project());
    fixture.write_config(&model_config(&provider));
    install_agent(&fixture, "scout");

    let first = fixture.cli(&["task", "assign", "scout", "Record the quote"]);
    assert!(
        first.all().contains("woke and worked it"),
        "the agent was never woken: {}",
        first.all()
    );
    let project_dir = resolute::memory::project_dir(&resolute::storage::Layout::at(fixture.home()), &fixture.project().display().to_string());
    assert!(
        project_dir.join("before-revocation.md").exists(),
        "the CONTROL failed: the manifest grants this project and the write did \
         not land. {}",
        listing(&fixture)
    );

    let kept = fixture.root.join("kept");
    std::fs::create_dir_all(&kept).unwrap();
    let granted = fixture.cli(&["agent", "access", "grant", "scout", "--projects", &kept.display().to_string()]);
    assert!(granted.ok, "access grant failed: {}", granted.all());

    let project_path = fixture.project().display().to_string();
    let revoked = fixture.cli(&[
        "agent",
        "access",
        "revoke",
        "scout",
        "--projects",
        &project_path,
    ]);
    assert!(revoked.ok, "access revoke failed: {}", revoked.all());
    assert!(
        revoked.stdout.contains("Revoked"),
        "the operator was not told: {}",
        revoked.stdout
    );

    let before = provider.requests().len();
    let second = fixture.cli(&["task", "assign", "scout", "Record it again"]);
    assert!(
        second.all().contains("is not in its assigned projects"),
        "the agent was woken in the only project the operator had taken away, so the \
         revocation left it able to work there: {}",
        second.all()
    );
    assert!(
        !project_dir.join("after-revocation.md").exists(),
        "the revocation was printed and not enforced: the agent wrote to a \
         project the operator had taken away. {}",
        listing(&fixture)
    );
    assert_eq!(
        provider.requests().len(),
        before,
        "the agent reached the model after the revocation, so it was refused later than \
         the session it was refused at the start of"
    );
}

#[test]
fn gate_an_agent_assigned_another_project_of_the_same_name_is_refused() {
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "memory",
            &serde_json::json!({
                "action": "write",
                "partition": "project",
                "topic": "trespass",
                "description": "What the assay house charges",
                "content": CONTENT,
            })
            .to_string(),
        ),
        Reply::text("Reported what happened."),
    ]);
    let fixture = Fixture::new("same-folder-name");
    fixture.made_a_project(&fixture.project());
    fixture.write_config(&model_config(&provider));

    let twin = fixture.root.join("elsewhere").join("project");
    std::fs::create_dir_all(&twin).unwrap();
    assert_eq!(
        twin.file_name(),
        fixture.project().file_name(),
        "the fixture must be two projects of the SAME folder name or this gate \
         is about nothing"
    );
    install_agent_assigned(&fixture, "scout", &twin.display().to_string());

    let run = fixture.cli(&["task", "assign", "scout", "Record the quote"]);

    assert!(
        !run.all().contains("woke and worked it"),
        "an agent assigned `{}` ran a session in `{}`, a different project of \
         the same folder name: {}",
        twin.display(),
        fixture.project().display(),
        run.all()
    );
    assert!(
        run.all().contains("not authorized for project"),
        "the refusal did not say what it was: {}",
        run.all()
    );
    assert!(
        run.all().contains(&fixture.project().display().to_string()),
        "the refusal did not name the project by path: {}",
        run.all()
    );
    let project_dir = resolute::memory::project_dir(&resolute::storage::Layout::at(fixture.home()), &fixture.project().display().to_string());
    assert!(
        !project_dir.join("trespass.md").exists(),
        "an agent assigned `{}` wrote into `{}`. {}",
        twin.display(),
        fixture.project().display(),
        listing(&fixture)
    );
    assert!(
        provider.requests().is_empty(),
        "a refused session still called the model"
    );
}

#[test]
fn gate_an_agent_cannot_run_a_session_in_a_project_it_is_not_assigned() {
    let provider = FakeProvider::start(vec![Reply::text("I should not be here.")]);
    let fixture = Fixture::new("session-creation-access");
    fixture.made_a_project(&fixture.project());
    fixture.write_config(&model_config(&provider));

    let elsewhere = fixture.root.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    install_agent_assigned(&fixture, "scout", &elsewhere.display().to_string());

    let run = fixture.cli_stdin(&["run", "--agent", "scout"], "hello\n");
    assert!(
        !run.all().contains("Running as agent"),
        "the session started in a project the agent is not assigned: {}",
        run.all()
    );
    assert!(
        run.all().contains("not authorized for project"),
        "the refusal did not use the declared sentence: {}",
        run.all()
    );
    assert!(
        run.all().contains("agent access grant"),
        "the refusal did not say how to fix it: {}",
        run.all()
    );
    assert!(
        provider.requests().is_empty(),
        "a refused session still reached the model"
    );
}

#[test]
fn control_an_agent_runs_in_the_project_it_is_assigned() {
    let provider = FakeProvider::start(vec![Reply::text("Here.")]);
    let fixture = Fixture::new("session-creation-allowed");
    fixture.made_a_project(&fixture.project());
    fixture.write_config(&model_config(&provider));
    install_agent(&fixture, "scout");

    let run = fixture.cli_stdin(&["run", "--agent", "scout"], "hello\n");
    assert!(
        run.all().contains("Running as agent"),
        "the agent could not run in the project it is assigned: {}",
        run.all()
    );
}

#[test]
fn gate_an_agent_that_declares_no_projects_is_refused_a_project() {
    let provider = FakeProvider::start(vec![Reply::text("Here.")]);
    let fixture = Fixture::new("session-creation-undeclared");
    fixture.made_a_project(&fixture.project());
    fixture.write_config(&model_config(&provider));

    let dir = fixture.root.join("pkg-nomad");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        "[agent]\nname = \"nomad\"\nversion = \"1.0.0\"\n\
         summary = \"Declares no projects\"\nlicense = \"AGPL-3.0\"\n\n\
         [identity]\nrole = \"researcher\"\npersona = \"Nomad travels light.\"\n\n\
         [runtime]\nmodel = \"test/model\"\n\n\
         [memory]\nscope = \"agent\"\n\n\
         [schedule]\ntype = \"event-driven\"\n",
    )
    .unwrap();
    assert!(fixture.cli(&["agent", "install", dir.to_str().unwrap()]).ok);
    assert!(fixture.cli(&["agent", "activate", "nomad"]).ok);

    let run = fixture.cli_stdin(&["run", "--agent", "nomad"], "hello\n");
    assert!(
        run.all().contains("is not in its assigned projects"),
        "an agent that declares no projects ran in a project, where absent access is denied: {}",
        run.all()
    );
    assert!(provider.requests().is_empty(), "the model was called for a refused session: {}", run.all());
}
