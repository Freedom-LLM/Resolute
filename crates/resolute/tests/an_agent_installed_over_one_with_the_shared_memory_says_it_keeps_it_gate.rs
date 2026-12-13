mod common;

use common::Fixture;

fn a_package(fixture: &Fixture, folder: &str, summary: &str) -> String {
    let pkg = fixture.home().join("..").join(folder);
    std::fs::create_dir_all(&pkg).expect("a package folder");
    std::fs::write(
        pkg.join("resolute.toml"),
        format!(
            "[agent]\nname = \"scout\"\nversion = \"1.0.0\"\nsummary = \"{summary}\"\nlicense = \"AGPL-3.0\"\n\n\
             [identity]\nrole = \"researcher\"\npersona = \"Checks sources.\"\n\n\
             [memory]\nscope = \"agent\"\n\n[schedule]\ntype = \"event-driven\"\n"
        ),
    )
    .expect("a package manifest");
    pkg.display().to_string()
}

fn installed_over(tag: &str, granted: bool) -> String {
    let fixture = Fixture::new(tag);
    let first = a_package(&fixture, "pkg-first", "Reads sources");
    let first_install = fixture.cli(&["agent", "install", &first]);
    assert!(first_install.ok, "the control failed: the first package did not install:\n{}", first_install.all());
    if granted {
        let grant = fixture.cli(&["agent", "access", "grant", "scout", "--shared-memory"]);
        assert!(grant.ok, "the control failed: the shared-memory grant was refused:\n{}", grant.all());
    }
    let other = a_package(&fixture, "pkg-other", "A different package under the same name");
    let second = fixture.cli(&["agent", "install", &other]);
    assert!(second.ok, "the control failed: the second package did not install over the first:\n{}", second.all());
    second.all()
}

#[test]
fn a_package_installed_over_an_agent_with_the_shared_memory_says_it_keeps_it_and_how_to_turn_it_off() {
    let said = installed_over("keepsharedsaid", true);
    assert!(
        said.contains("keeps the shared-memory grant") && said.contains("resolute agent access revoke scout --shared-memory"),
        "a different package installed under the name of an agent that reads the operator's shared memory took that grant over without a word:\n{said}"
    );
}

#[test]
fn control_a_package_installed_over_an_agent_without_the_grant_says_nothing_about_it() {
    let said = installed_over("keepsharedquiet", false);
    assert!(!said.contains("shared-memory grant"), "an install over an agent that never had the grant says it keeps one, so the gate above would pass for any install:\n{said}");
}
