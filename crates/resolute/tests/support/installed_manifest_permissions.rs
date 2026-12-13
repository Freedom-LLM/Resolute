use std::process::ExitCode;
use crate::permission_files::{layout, private_replacement};

#[test]
fn installed_agent_and_team_manifests_are_private() {
    let layout = layout("manifests");
    let source = layout.root().join("source");
    std::fs::create_dir_all(&source).unwrap();
    let agent = source.join("resolute.toml");
    std::fs::write(&agent, "[agent]\nname = \"test-agent\"\nversion = \"test\"\nsummary = \"Account helper\"\nlicense = \"MIT\"\n[identity]\nrole = \"helper\"\npersona = \"Keep operator records\"\n[memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n".replace("version = \"test\"", &format!("version = {:?}", env!("CARGO_PKG_VERSION")))).unwrap();
    let target = crate::agents::identity::install_dir(&layout, "test-agent").unwrap();
    assert_eq!(crate::cli::team_cmd::agent(&["install", agent.to_str().unwrap()], layout.root().to_path_buf()), ExitCode::SUCCESS);
    private_replacement(&target.join(crate::agents::identity::MANIFEST_FILE), || {
        assert_eq!(crate::cli::team_cmd::agent(&["install", agent.to_str().unwrap()], layout.root().to_path_buf()), ExitCode::SUCCESS);
    });
    let team = source.join("team.toml");
    std::fs::write(&team, "[team]\nname = \"test-team\"\nsummary = \"Account team\"\n[[member]]\nagent = \"test-agent\"\nrole = \"helper\"\n").unwrap();
    private_replacement(&crate::agents::orchestration::team_manifest(&layout, "test-team"), || {
        assert_eq!(crate::cli::team_cmd::team(&["install", team.to_str().unwrap()], layout.root().to_path_buf()), ExitCode::SUCCESS);
    });
    std::fs::remove_dir_all(layout.root()).unwrap();
}
