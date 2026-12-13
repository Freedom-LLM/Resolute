mod common;

use common::Fixture;

#[test]
fn the_listing_places_a_shipped_skill_by_its_tier_and_adds_no_marker() {
    let fixture = Fixture::new("shipped-skill-tier");
    let run = fixture.cli(&["skills"]);
    let screen = run.all();
    assert!(run.ok, "`resolute skills` did not run:\n{screen}");

    assert!(
        screen.contains("[built-in]"),
        "the listing names no tier, so the assertions below are about an empty \
         screen:\n{screen}"
    );
    assert!(
        screen.contains("skill(s) installed"),
        "the listing did not list anything:\n{screen}"
    );
    assert!(
        !screen.contains(" by fl"),
        "the listing labels a skill the product ships with the marker its manifest \
         carries, which an operator has no way to expand and which the tier already \
         says:\n{screen}"
    );
}

#[test]
fn control_a_skill_somebody_else_wrote_is_named_by_that_name() {
    let fixture = Fixture::new("shipped-skill-author");
    let dir = fixture.home().join("skills").join("borrowed");
    std::fs::create_dir_all(&dir).expect("a skill directory");
    std::fs::write(
        dir.join("resolute.toml"),
        "[contribution]\ntype = \"skill\"\nname = \"borrowed\"\nversion = \"1.0.0\"\n\
         summary = \"A skill from somewhere else\"\nlicense = \"MIT\"\n\
         requires = \">=0.1\"\n\n\
         [skill]\nname = \"borrowed\"\nversion = \"1.0.0\"\n\
         summary = \"A skill from somewhere else\"\nlicense = \"MIT\"\n\
         created_by = \"a-publisher\"\n\
         when_to_use = \"When a skill comes from somewhere else.\"\n",
    )
    .expect("the manifest writes");

    let screen = fixture.cli(&["skills"]).all();
    assert!(
        screen.contains("borrowed"),
        "the probe skill is not on the listing, so nothing below is measured:\n{screen}"
    );
    assert!(
        screen.contains("by a-publisher"),
        "a skill somebody else wrote is not named by that name, so the assertion \
         that a shipped one carries no name holds for everything:\n{screen}"
    );
}
