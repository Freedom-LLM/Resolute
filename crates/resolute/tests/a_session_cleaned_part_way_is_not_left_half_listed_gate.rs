mod common;

#[path = "common/enforcement.rs"]
mod enforcement;

use common::{FakeProvider, Fixture, Reply};
use std::os::unix::fs::PermissionsExt;

#[test]
fn gate_a_session_whose_files_could_not_all_be_deleted_is_gone_from_the_list_and_finished_next_time() {
    let provider = FakeProvider::start(vec![Reply::text("Hello.")]);
    let fixture = Fixture::new("sessions-clean-part-way");
    fixture.write_config(&format!(
        "[dashboard]\nenabled = false\n\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
    let ran = fixture.cli_stdin(&["run", "say hello"], "/end\n");
    let id = fixture.events()[0]["session"].as_str().unwrap_or_default().to_string();
    let session = fixture.home().join("sessions").join(&id);
    assert!(session.is_dir(), "the fixture has no finished session: {}", ran.all());
    let sealed = session.join("held");
    std::fs::create_dir_all(&sealed).unwrap();
    std::fs::write(sealed.join("kept.txt"), "x").unwrap();
    std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o555)).unwrap();
    let removable_anyway = std::fs::remove_file(sealed.join("kept.txt")).is_ok();
    if removable_anyway {
        std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o755)).unwrap();
        enforcement::stood_down(
            "a session file this account may not delete",
            Some("this account deleted a file in a mode-555 directory, so it bypasses file permissions"),
            "a run as an ordinary account",
        );
        return;
    }

    let first = fixture.cli_stdin(&["sessions", "clean", "--older-than", "0s"], "y\n");
    let listed = fixture.cli(&["sessions"]);
    let still_there = session.exists();
    let leftovers: Vec<std::path::PathBuf> = std::fs::read_dir(fixture.home())
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.file_name().is_some_and(|name| name.to_string_lossy().contains(&id)))
        .collect();
    for path in &leftovers {
        let _ = std::fs::set_permissions(path.join("held"), std::fs::Permissions::from_mode(0o755));
    }
    let _ = std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o755));
    let second = fixture.cli_stdin(&["sessions", "clean", "--older-than", "0s"], "y\n");
    let reaped = leftovers.iter().all(|path| !path.exists());
    println!("{}\n{}\n{}", first.all(), listed.all(), second.all());

    assert!(!still_there, "a session whose removal stopped part way is still in the sessions directory, half removed: {}", first.all());
    assert!(!listed.all().contains(&id), "a half-removed session is listed: {}", listed.all());
    assert!(
        leftovers.iter().all(|path| first.all().contains(&path.display().to_string())),
        "the operator is not told where what could not be deleted is: {}",
        first.all()
    );
    assert!(reaped, "the next clean did not finish deleting what the first one left: {}", second.all());
}
