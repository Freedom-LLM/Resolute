mod common;

use common::Fixture;

fn plant_faulted_agent(fixture: &Fixture, under: &str) {
    let dir = fixture.home().join("agents").join(under);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        "[agent]\nname = \"somebody-else\"\nversion = \"1.0.0\"\n\
         summary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
         [identity]\nrole = \"researcher\"\npersona = \"It checks.\"\n\n\
         [runtime]\nmodel = \"test/model\"\n\n\
         [memory]\nscope = \"agent\"\n\n\
         [schedule]\ntype = \"event-driven\"\n",
    )
    .unwrap();
}

#[test]
fn an_agent_that_will_not_load_is_reported_rather_than_read_as_absent() {
    let fixture = Fixture::new("unreadable-agent-doctor");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\n");
    plant_faulted_agent(&fixture, "atlas");

    let run = fixture.cli(&["doctor"]);
    let said = run.all();
    assert!(
        said.contains("Agents load"),
        "the report has no row for whether the installed agents load:\n{said}"
    );
    assert!(
        said.contains("atlas"),
        "an agent that will not load is not named in the report:\n{said}"
    );
    assert!(
        said.contains("not messaged") || said.contains("not scheduled"),
        "the report does not say what an agent that will not load misses out on:\n{said}"
    );
}

#[test]
fn an_agent_whose_manifest_cannot_be_read_is_reported_the_same_way() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = Fixture::new("sealed-agent-doctor");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\n");
    let dir = fixture.home().join("agents").join("atlas");
    std::fs::create_dir_all(&dir).unwrap();
    let manifest = dir.join("resolute.toml");
    std::fs::write(&manifest, "[agent]\nname = \"atlas\"\n").unwrap();
    std::fs::set_permissions(&manifest, std::fs::Permissions::from_mode(0o000)).unwrap();
    let sealed = std::fs::read_to_string(&manifest).is_err();
    assert!(
        sealed,
        "the manifest can still be read with no permission on it, which is what \
         happens when the suite runs as a user that mode bits do not stop. This \
         case cannot be measured from here, and it is a hard failure rather than \
         a skip so that nothing reads it as having passed."
    );

    let said = fixture.cli(&["doctor"]).all();
    let _ = std::fs::set_permissions(&manifest, std::fs::Permissions::from_mode(0o644));

    assert!(
        said.contains("atlas"),
        "an agent whose manifest cannot be read is not named in the report:\n{said}"
    );
    assert!(
        said.contains("cannot be read"),
        "the report does not say the manifest could not be read, so it reads as \
         an agent that is merely broken:\n{said}"
    );
}

#[test]
fn control_a_tree_whose_agents_all_load_reports_that_they_do() {
    let fixture = Fixture::new("readable-agent-doctor");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\n");
    std::fs::create_dir_all(fixture.home().join("agents")).unwrap();

    let said = fixture.cli(&["doctor"]).all();
    assert!(
        said.contains("Agents load"),
        "the report has no row for whether the installed agents load:\n{said}"
    );
    assert!(
        said.contains("every installed agent loads"),
        "a tree with nothing wrong in it does not say so:\n{said}"
    );
}
