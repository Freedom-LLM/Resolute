mod common;

use common::Fixture;

fn shipped_agent(fixture: &Fixture) -> String {
    let run = fixture.cli(&["agent", "list"]);
    assert!(
        run.ok,
        "`agent list` failed on a fresh home: {}{}",
        run.stdout, run.stderr
    );
    let name = run
        .stdout
        .lines()
        .filter_map(|line| line.strip_prefix("  "))
        .filter_map(|line| line.split_whitespace().next())
        .find(|word| !word.is_empty())
        .expect("a fresh install lists at least one agent")
        .to_string();
    assert!(
        !fixture.home().join("agents").join(&name).is_dir(),
        "`{name}` has a directory, so this gate is measuring an installed \
         agent and not the compiled-in one"
    );
    name
}

#[test]
fn the_shipped_agent_can_be_given_a_task() {
    let fixture = Fixture::new("shipped-agent-assign");
    let name = shipped_agent(&fixture);

    let run = fixture.cli(&["task", "assign", &name, "check the wiring"]);
    let said = format!("{}{}", run.stdout, run.stderr);
    assert!(
        !said.contains("is installed"),
        "the agent `agent list` had just printed was refused as not installed: {said}"
    );
    assert!(
        said.contains("Assigned"),
        "no task was assigned to the shipped agent: {said}"
    );

    let list = fixture.cli(&["task", "list"]);
    assert!(
        list.stdout.contains(&name),
        "the task list does not show the assignment: {}",
        list.stdout
    );
}

#[test]
fn the_shipped_agent_is_woken_rather_than_refused_for_a_missing_manifest() {
    let fixture = Fixture::new("shipped-agent-wake");
    let name = shipped_agent(&fixture);

    let armed = fixture.cli(&["agent", "activate", &name]);
    assert!(
        armed.ok,
        "the shipped agent could not be activated: {}{}",
        armed.stdout, armed.stderr
    );

    let run = fixture.cli(&["task", "assign", &name, "check the wiring"]);
    let said = format!("{}{}", run.stdout, run.stderr);
    assert!(
        !said.contains("cannot read"),
        "the wake read the data root for an agent that lives in the binary: {said}"
    );
    assert!(
        !said.contains("resolute.toml"),
        "the wake named a manifest file the shipped agent does not have: {said}"
    );
    assert!(
        said.contains("woke") || said.contains("model"),
        "the wake produced no recognizable outcome at all: {said}"
    );
}

#[test]
fn a_team_may_name_the_shipped_agent_as_a_member() {
    let fixture = Fixture::new("shipped-agent-team");
    let name = shipped_agent(&fixture);

    let dir = fixture.root.join("a-team");
    std::fs::create_dir_all(&dir).expect("the team directory");
    std::fs::write(
        dir.join("team.toml"),
        format!(
            "[team]\nname = \"probe\"\nsummary = \"A team with the shipped agent in it\"\n\n\
             [[member]]\nagent = \"{name}\"\nrole = \"worker\"\n"
        ),
    )
    .expect("the team manifest");

    let run = fixture.cli(&["team", "install", dir.to_str().expect("a utf-8 path")]);
    let said = format!("{}{}", run.stdout, run.stderr);
    assert!(
        !said.contains("not installed") && !said.contains("missing"),
        "a team naming the shipped agent was told the member is missing: {said}"
    );
}

#[test]
fn an_agent_that_is_not_here_is_still_refused() {
    let fixture = Fixture::new("shipped-agent-control");

    let run = fixture.cli(&["task", "assign", "no-such-agent", "check the wiring"]);
    let said = format!("{}{}", run.stdout, run.stderr);
    assert!(
        !run.ok,
        "assigning to an agent that does not exist succeeded: {said}"
    );
    assert!(
        said.contains("no-such-agent"),
        "the refusal did not name the agent: {said}"
    );

    let from = fixture.cli(&[
        "task",
        "assign",
        "no-such-agent",
        "check the wiring",
        "--from",
        "also-not-here",
    ]);
    assert!(
        !from.ok,
        "assigning FROM an agent that does not exist succeeded: {}{}",
        from.stdout, from.stderr
    );
}
