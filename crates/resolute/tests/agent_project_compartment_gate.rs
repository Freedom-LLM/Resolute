mod common;

use common::{FakeProvider, Fixture, Reply};

fn install_agent(fixture: &Fixture, name: &str, projects: &[String]) {
    let dir = fixture.home().join("agents").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let declared = match projects.is_empty() {
        true => String::new(),
        false => format!(
            "[access]\nprojects = [{}]\n",
            projects
                .iter()
                .map(|p| format!("{p:?}"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[agent]\nname = \"{name}\"\nversion = \"1.0.0\"\nlicense = \"MIT\"\n\
             summary = \"Answers questions.\"\n\
             [identity]\nrole = \"answers questions\"\n\
             persona = \"You answer the question you are asked.\"\n\
             [memory]\nscope = \"agent\"\n\
             [schedule]\ntype = \"event-driven\"\n\
             [runtime]\nallowed_tools = [\"read\"]\n{declared}"
        ),
    )
    .unwrap();
}

fn ready(tag: &str, projects: &[String]) -> (Fixture, FakeProvider) {
    let fixture = Fixture::new(tag);
    install_agent(&fixture, "scout", projects);
    let provider = FakeProvider::start(vec![Reply::text("Answered.")]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url(),
    ));
    (fixture, provider)
}

fn run_in_project(fixture: &Fixture) -> String {
    fixture
        .cli(&["run", "--agent", "scout", "answer the question"])
        .all()
}

#[test]
fn gate_an_agent_whose_every_declared_project_is_revoked_is_refused() {
    let (fixture, provider) = ready("compartmentrevoked", &[]);
    let project = fixture.project().display().to_string();
    install_agent(&fixture, "scout", std::slice::from_ref(&project));

    let allowed = run_in_project(&fixture);
    assert_eq!(
        provider.requests().len(),
        1,
        "the agent did not reach the model inside the project it declares, so nothing \
         here is evidence that the compartment let it through: {allowed}"
    );

    let revoked = fixture.cli(&["agent", "access", "revoke", "scout", "--projects", &project]);
    assert!(revoked.ok, "the revocation did not take: {}", revoked.all());

    let after = run_in_project(&fixture);
    assert!(
        after.contains("is not in its assigned projects"),
        "an agent whose every declared project was revoked still ran in one of them, \
         so the revocation removed the compartment instead of emptying it: {after}"
    );

    let shown = fixture.cli(&["agent", "access", "show", "scout"]).all();
    assert!(
        shown.contains("until a project is granted"),
        "the access display does not say what the session refusal just did, so an \
         operator reading it would expect a different answer: {shown}"
    );
}

#[test]
fn gate_an_agent_that_declares_no_projects_runs_in_none() {
    let (fixture, provider) = ready("compartmentundeclared", &[]);

    let said = run_in_project(&fixture);
    assert!(
        said.contains("is not in its assigned projects"),
        "an agent that declares no projects ran in a project, where absent access is denied: {said}"
    );
    assert!(
        said.contains("agent access grant scout --projects"),
        "the refusal does not name the grant that would let it run: {said}"
    );
    assert!(provider.requests().is_empty(), "the model was called for a refused session: {said}");

    let shown = fixture.cli(&["agent", "access", "show", "scout"]).all();
    assert!(
        shown.contains("until a project is granted"),
        "the access display does not say what the session just did, so an operator \
         reading it would expect a different answer: {shown}"
    );
}

#[test]
fn gate_a_project_granted_to_an_agent_that_declares_none_confines_it_to_that_one() {
    let (fixture, provider) = ready("compartmentgranted", &[]);
    let elsewhere = fixture.root.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let granted = elsewhere.display().to_string();

    let allowed = fixture.cli(&["agent", "access", "grant", "scout", "--projects", &granted]);
    assert!(allowed.ok, "the grant did not take: {}", allowed.all());

    let said = run_in_project(&fixture);
    assert!(
        said.contains("is not in its assigned projects"),
        "an agent granted one project ran in another, so the grant named a project and \
         confined it to nothing: {said}"
    );
    assert_eq!(
        provider.requests().len(),
        0,
        "the agent reached the model from outside the only project it was granted"
    );

    let shown = fixture.cli(&["agent", "access", "show", "scout"]).all();
    assert!(
        shown.contains(&granted),
        "the access display does not name the granted project: {shown}"
    );
}

#[test]
fn gate_an_agent_is_refused_in_a_project_it_does_not_declare() {
    let (fixture, provider) = ready("compartmentelsewhere", &[]);
    let elsewhere = fixture.root.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    install_agent(&fixture, "scout", &[elsewhere.display().to_string()]);

    let said = run_in_project(&fixture);
    assert!(
        said.contains("is not in its assigned projects"),
        "an agent declaring one project ran in another: {said}"
    );
    assert_eq!(
        provider.requests().len(),
        0,
        "the agent reached the model from outside every project it declares"
    );
}

#[test]
fn gate_revoking_the_only_project_an_agent_was_granted_leaves_it_confined() {
    let (fixture, provider) = ready("compartmentgrantrevoked", &[]);
    let elsewhere = fixture.root.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let granted = elsewhere.display().to_string();

    let gave = fixture.cli(&["agent", "access", "grant", "scout", "--projects", &granted]);
    assert!(gave.ok, "the grant did not take: {}", gave.all());
    let took = fixture.cli(&["agent", "access", "revoke", "scout", "--projects", &granted]);
    assert!(took.ok, "the revocation did not take: {}", took.all());

    let said = run_in_project(&fixture);
    assert!(
        said.contains("is not in its assigned projects"),
        "an agent whose only granted project was revoked ran somewhere else, so the \
         revocation removed the compartment instead of emptying it: {said}"
    );
    assert_eq!(
        provider.requests().len(),
        0,
        "the agent reached the model after the only project it was given was revoked"
    );

    let shown = fixture.cli(&["agent", "access", "show", "scout"]).all();
    assert!(
        shown.contains("until a project is granted"),
        "the access display does not say what the session refusal just did: {shown}"
    );
}

#[test]
fn gate_revoking_a_project_an_agent_never_had_is_refused_rather_than_recorded() {
    let (fixture, provider) = ready("compartmentneverhad", &[]);
    let project = fixture.project().display().to_string();
    install_agent(&fixture, "scout", std::slice::from_ref(&project));
    let never = fixture.root.join("never-hers").display().to_string();

    let took = fixture.cli(&["agent", "access", "revoke", "scout", "--projects", &never]);
    assert!(
        !took.ok,
        "revoking a project the agent never had was reported as done: {}",
        took.all()
    );
    assert!(
        took.all().contains("has no project"),
        "the operator was not told the agent has no such project: {}",
        took.all()
    );

    let said = run_in_project(&fixture);
    assert_eq!(
        provider.requests().len(),
        1,
        "a revocation that took nothing away still changed the agent's projects, so a \
         mistyped path stops an agent in the project it was given: {said}"
    );
}

#[test]
fn gate_an_agent_runs_inside_the_project_it_was_granted() {
    let (fixture, provider) = ready("compartmentinside", &[]);
    let granted = fixture.project().display().to_string();

    let gave = fixture.cli(&["agent", "access", "grant", "scout", "--projects", &granted]);
    assert!(gave.ok, "the grant did not take: {}", gave.all());

    let said = run_in_project(&fixture);
    assert_eq!(
        provider.requests().len(),
        1,
        "an agent did not reach the model inside the project it was granted, so the \
         grant confines it without admitting it anywhere: {said}"
    );
}

#[test]
fn gate_the_grant_a_refusal_names_puts_the_agent_back_in_the_project() {
    let (fixture, provider) = ready("compartmentremedy", &[]);
    let project = fixture.project().display().to_string();
    install_agent(&fixture, "scout", std::slice::from_ref(&project));

    let took = fixture.cli(&["agent", "access", "revoke", "scout", "--projects", &project]);
    assert!(took.ok, "the revocation did not take: {}", took.all());
    let refused = run_in_project(&fixture);
    assert!(
        refused.contains(&format!("agent access grant scout --projects {project}")),
        "the refusal does not name the command that puts the agent back: {refused}"
    );

    let gave = fixture.cli(&["agent", "access", "grant", "scout", "--projects", &project]);
    assert!(
        gave.ok,
        "the grant the refusal names did not run: {}",
        gave.all()
    );
    let said = run_in_project(&fixture);
    assert_eq!(
        provider.requests().len(),
        1,
        "the agent did not run after the command its own refusal named, so the way out \
         the operator is told to take does not lead anywhere: {said}"
    );
}

#[test]
fn gate_a_session_is_refused_when_the_row_that_would_confine_it_cannot_be_read() {
    let (fixture, provider) = ready("compartmentunreadable", &[]);
    let index = fixture.home().join("agents").join("index.jsonl");
    std::fs::create_dir_all(index.parent().unwrap()).unwrap();
    std::fs::write(&index, "{not an agent row\n").unwrap();

    let said = run_in_project(&fixture);
    assert!(
        said.contains("cannot be read"),
        "a session started on an index carrying a row nobody could read, so a \
         revocation living in that row counted for nothing: {said}"
    );
    assert_eq!(
        provider.requests().len(),
        0,
        "the agent reached the model while what it may reach could not be read"
    );
}
