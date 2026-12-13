mod common;
#[path = "common/enforcement.rs"]
mod enforcement;

use common::{FakeProvider, Fixture, Reply};
use resolute::daemon::protocol::{ClientMessage, ServerMessage};
use std::time::{Duration, Instant};

fn ask(fixture: &Fixture, message: ClientMessage) -> Result<serde_json::Value, String> {
    let client = resolute::cli::client::Client::connect(&fixture.home().join("resolute.sock")).unwrap();
    client.request(&message, |frame| match frame {
        ServerMessage::Reply { data } => Some(Ok(data.clone())),
        ServerMessage::Error { message } => Some(Err(message.clone())),
        _ => None,
    })
}

fn live_on_the_board(fixture: &Fixture, folder: &std::path::Path) -> u64 {
    let board = ask(fixture, ClientMessage::ProjectBoard { project_path: folder.display().to_string(), args: Default::default() })
        .unwrap_or_else(|refused| panic!("the board for {} did not answer, so how many live sessions it shows was not measured: {refused}", folder.display()));
    board
        .pointer("/project/live_sessions")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or_else(|| panic!("the board for {} answered without a live session count: {board}", folder.display()))
}

#[test]
fn a_folder_that_took_a_deleted_projects_inode_does_not_inherit_its_live_session() {
    let provider = FakeProvider::start_holding(vec![Reply::text("This answer is held while the folder is replaced.")], 0, Duration::from_secs(30));
    let fixture = Fixture::new("reused-inode-board");
    fixture.write_config(&format!("sandbox = false\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n[dashboard]\nenabled = false\n[daemon]\nshutdown_grace_secs = 0\n", provider.base_url()));
    let _daemon = fixture.start_daemon();
    let room = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("reused-inode-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&room);
    std::fs::create_dir_all(&room).unwrap();
    let first = room.join("first-project");
    std::fs::create_dir_all(&first).unwrap();
    fixture.made_a_project(&first);
    let started = ask(&fixture, ClientMessage::SessionStart {
        project_path: first.display().to_string(), model: String::new(), detach: true,
        task: Some("count the samples".to_string()), asked: Default::default(), resume: None,
    });
    assert!(started.is_ok(), "the control failed: no session started in the first project: {started:?}");
    let asked = Instant::now() + Duration::from_secs(60);
    while provider.requests().is_empty() {
        assert!(Instant::now() < asked, "the control failed: the session never asked the model");
        std::thread::sleep(Duration::from_millis(50));
    }
    let control = ask(&fixture, ClientMessage::ProjectBoard { project_path: first.display().to_string(), args: Default::default() });
    assert_eq!(live_on_the_board(&fixture, &first), 1, "the control failed: the first project's board does not show its running session: {control:?}");
    let held = std::os::unix::fs::MetadataExt::ino(&std::fs::metadata(&first).unwrap());
    std::fs::remove_dir_all(&first).unwrap();
    let second = room.join("an-unrelated-project");
    std::fs::create_dir_all(&second).unwrap();
    let reused = std::os::unix::fs::MetadataExt::ino(&std::fs::metadata(&second).unwrap());
    if reused != held {
        let _ = std::fs::remove_dir_all(&room);
        enforcement::stood_down(
            "a folder made where a deleted project stood, with the same inode",
            Some(&format!("the filesystem under {} did not reuse the deleted folder's inode", room.display())),
            "this gate with CARGO_TARGET_TMPDIR on a filesystem that reuses inodes, such as ext4",
        );
        return;
    }
    fixture.made_a_project(&second);
    let shown = live_on_the_board(&fixture, &second);
    let _ = std::fs::remove_dir_all(&room);
    assert_eq!(shown, 0, "a new folder that took the inode of a deleted project shows that project's running session on its board");
}
