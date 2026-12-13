#[path = "common/reads.rs"]
mod reads;

mod common;

use common::Fixture;

fn manifest(name: &str) -> String {
    format!(
        "[agent]\nname = \"{name}\"\nversion = \"1.0.0\"\n\
         summary = \"a stand-in for a gate\"\nlicense = \"AGPL-3.0\"\n\n\
         [identity]\nrole = \"stand-in\"\npersona = \"a stand-in for a gate\"\n\n\
         [runtime]\nallowed_tools = [\"read\", \"write\", \"edit\", \"bash\"]\n\n\
         [memory]\nscope = \"agent\"\n\n\
         [schedule]\ntype = \"event-driven\"\n"
    )
}

fn package(fixture: &Fixture, name: &str) -> String {
    let dir = fixture.project().join(format!("pkg-{name}"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("resolute.toml"), manifest(name)).unwrap();
    dir.display().to_string()
}

fn shipped_name() -> &'static str {
    resolute::agents::builtin::BUILTINS
        .first()
        .expect("this build ships an agent")
        .name
}

fn daemon_log(fixture: &Fixture) -> String {
    reads::absent_or_read(&fixture.home().join("daemon.log"))
}

#[test]
fn taking_the_name_of_an_agent_the_product_ships_is_said_before_it_is_taken() {
    let fixture = Fixture::new("agentshadow");
    let shipped = shipped_name();
    let path = package(&fixture, shipped);
    let run = fixture.cli(&["agent", "install", &path]);
    let out = run.all();

    assert!(
        out.contains("Installed"),
        "the install did not happen, so nothing below is about what it said:\n{out}"
    );
    assert!(
        out.contains("Resolute ships"),
        "an agent the product ships was put aside and the operator was not \
         told it had happened:\n{out}"
    );
    assert!(
        out.contains("`bash`"),
        "the notice says a replacement happened and not what the replaced \
         agent refused that this one allows, which is the part that changes \
         what can run:\n{out}"
    );
    assert!(
        out.contains("another name"),
        "the operator is told what happened and not how to keep both:\n{out}"
    );
}

#[test]
fn control_an_agent_whose_name_collides_with_nothing_says_nothing() {
    let fixture = Fixture::new("agentownname");
    let path = package(&fixture, "stand-in");
    let run = fixture.cli(&["agent", "install", &path]);
    let out = run.all();

    assert!(out.contains("Installed"), "{out}");
    assert!(
        !out.contains("Resolute ships"),
        "an agent whose name collides with nothing is reported as replacing \
         something, so the gate above would fire for any install at all:\n{out}"
    );
}

#[test]
fn installing_and_removing_an_agent_are_written_down() {
    let fixture = Fixture::new("agentrecord");
    let path = package(&fixture, "stand-in");
    fixture.cli(&["agent", "install", &path]);
    let after_install = daemon_log(&fixture);
    fixture.cli(&["agent", "uninstall", "stand-in"]);
    let after_removal = daemon_log(&fixture);

    assert!(
        after_install.contains("`stand-in` was installed"),
        "an agent arrived on the machine and the only place it was said is a \
         line on a screen that has scrolled away:\n{after_install}"
    );
    assert!(
        after_removal.contains("`stand-in` was removed"),
        "an agent left the machine and nothing that outlives the terminal says \
         so:\n{after_removal}"
    );
}

#[test]
fn memory_already_filed_under_a_name_is_named_before_an_agent_takes_it() {
    let fixture = Fixture::new("agentinherits");
    let filed = fixture
        .home()
        .join("memory")
        .join("agent_stand-in")
        .join("handover.md");
    let dir = filed.parent().expect("a path under a partition");
    std::fs::create_dir_all(dir).expect("a partition directory");
    std::fs::write(&filed, "what the last holder of this name wrote\n").expect("a memory file");

    let path = package(&fixture, "stand-in");
    let out = fixture.cli(&["agent", "install", &path]).all();

    assert!(out.contains("Installed"), "{out}");
    assert!(
        out.contains("Memory is already filed under `stand-in`"),
        "an agent was installed under a name that already holds memory and the \
         operator was not told it will read it:\n{out}"
    );
    assert!(
        out.contains("memory clear stand-in"),
        "the operator is told the memory is there but not how to empty it \
         first:\n{out}"
    );
}

#[test]
fn control_a_name_holding_no_memory_draws_no_such_notice() {
    let fixture = Fixture::new("agentnomemory");
    let path = package(&fixture, "stand-in");
    let out = fixture.cli(&["agent", "install", &path]).all();

    assert!(out.contains("Installed"), "{out}");
    assert!(
        !out.contains("Memory is already filed"),
        "a name with nothing filed under it is reported as holding memory, so \
         the gate above would fire for any install at all:\n{out}"
    );
}
