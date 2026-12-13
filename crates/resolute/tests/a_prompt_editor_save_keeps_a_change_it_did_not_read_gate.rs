mod common;

use common::{BIN, Fixture};
use resolute::cli::{promptdrawer, settings::Ask};
use resolute::storage::{Layout, prompts::Library};
use std::process::{Command, Stdio};

fn editor(fixture: &Fixture, arguments: bool) -> String {
    let script = fixture.root.join(if arguments { "editor program" } else { "editor" });
    std::fs::write(&script, "#!/usr/bin/env python3\nimport os, sqlite3, sys\nif len(sys.argv) > 2: assert sys.argv[1] == '--flag'\nif os.environ.get('CHANGE_PROMPT'):\n    db = sqlite3.connect(os.environ['PROMPT_DATABASE'])\n    db.execute('UPDATE prompts SET body = ?, updated_at = updated_at + 1 WHERE id = ?', ('written elsewhere', int(os.environ['PROMPT_ID'])))\n    db.commit()\nwith open(sys.argv[-1], 'w') as draft:\n    draft.write('edited body')\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    if arguments { format!("'{}' --flag", script.display()) } else { script.display().to_string() }
}

fn retained_draft(layout: &Layout, notice: &str) {
    let held: Vec<_> = std::fs::read_dir(layout.root().join("drafts")).unwrap().filter_map(Result::ok).filter(|entry| entry.path().extension().is_some_and(|ext| ext == "txt")).collect();
    assert_eq!(held.len(), 1, "edited draft was discarded: {notice}");
    assert_eq!(std::fs::read_to_string(held[0].path()).unwrap(), "edited body");
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(held[0].path()).unwrap().permissions().mode() & 0o077, 0, "the retained prompt draft is readable by another account");
    assert!(notice.contains(&held[0].path().display().to_string()), "refusal did not print where the draft is: {notice}");
    resolute::storage::drafts::sweep(&layout.root().join("drafts")).unwrap();
    assert_eq!(std::fs::read_to_string(held[0].path()).unwrap(), "edited body", "next cleanup lost the retained draft");
}

#[test]
fn prompt_edit_refuses_a_change_made_while_the_editor_was_open() {
    let fixture = Fixture::new("prompt-edit-conflict");
    let layout = Layout::at(fixture.home());
    let library = Library::open(&layout, Default::default()).unwrap();
    let id = library.create_prompt("Shared", "", "original").unwrap();
    let run = Command::new(BIN).args(["prompt", "edit", &id.to_string()]).current_dir(fixture.project()).env("RESOLUTE_HOME", fixture.home()).env("EDITOR", editor(&fixture, true)).env("CHANGE_PROMPT", "1").env("PROMPT_DATABASE", layout.prompts_db()).env("PROMPT_ID", id.to_string()).stdin(Stdio::null()).output().unwrap();
    let notice = String::from_utf8_lossy(&run.stderr);
    assert!(!run.status.success(), "the stale body replaced a change made while the editor was open");
    assert!(notice.contains("changed somewhere else after it was read here"), "{notice}");
    assert_eq!(library.get_prompt(id).unwrap().body, "written elsewhere");
    retained_draft(&layout, &notice);
}

struct Drawer {
    choices: std::collections::VecDeque<usize>,
    notices: Vec<String>,
}

impl Ask for Drawer {
    fn choice(&mut self, _: &str, _: &[String]) -> std::io::Result<Option<usize>> { Ok(self.choices.pop_front()) }
    fn line(&mut self, _: &str, _: Option<&str>, _: bool) -> std::io::Result<Option<String>> { Ok(Some("Shared".into())) }
    fn say(&mut self, text: &str) -> std::io::Result<()> { self.notices.push(text.into()); Ok(()) }
}

fn drawer_case(conflict: bool) {
    let fixture = Fixture::new("prompt-drawer-editor");
    let layout = Layout::at(fixture.home());
    let library = Library::open(&layout, Default::default()).unwrap();
    let id = library.create_prompt("Shared", "", "original").unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap());
    child.args(["--exact", if conflict { "drawer_refuses_a_change_made_while_the_editor_was_open" } else { "drawer_uses_editor_arguments_to_edit_the_prompt_body" }, "--nocapture"])
        .env("DRAWER_EDITOR_CHILD", fixture.home()).env("RESOLUTE_HOME", fixture.home()).env("DRAWER_PROJECT", fixture.project()).env("EDITOR", editor(&fixture, !conflict)).env("PROMPT_DATABASE", layout.prompts_db()).env("PROMPT_ID", id.to_string());
    if conflict { child.env("CHANGE_PROMPT", "1"); } else { child.env_remove("CHANGE_PROMPT"); }
    let output = child.stdin(Stdio::null()).output().unwrap();
    assert!(output.status.success(), "{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    if conflict { assert_eq!(library.get_prompt(id).unwrap().body, "written elsewhere"); } else { assert_eq!(library.get_prompt(id).unwrap().body, "edited body"); }
}

fn in_drawer_child(conflict: bool) -> bool {
    let Some(home) = std::env::var_os("DRAWER_EDITOR_CHILD") else { return false; };
    let layout = Layout::at(std::path::PathBuf::from(home));
    let mut ask = Drawer { choices: [0, 0, 1].into(), notices: Vec::new() };
    let outcome = promptdrawer::open(&mut ask, &layout, &std::path::PathBuf::from(std::env::var_os("DRAWER_PROJECT").unwrap())).unwrap();
    let library = Library::open(&layout, Default::default()).unwrap();
    let id = std::env::var("PROMPT_ID").unwrap().parse().unwrap();
    if conflict {
        assert!(ask.notices.iter().any(|text| text.contains("changed somewhere else after it was read here")), "stale drawer save was accepted: {outcome:?}, {:?}", ask.notices);
        assert_eq!(library.get_prompt(id).unwrap().body, "written elsewhere");
        retained_draft(&layout, &ask.notices.join("\n"));
    } else {
        assert_eq!(library.get_prompt(id).unwrap().body, "edited body", "EDITOR arguments were treated as part of the program name");
        assert!(matches!(outcome, promptdrawer::Outcome::Changed(_)), "{outcome:?}");
    }
    true
}

#[test]
fn drawer_uses_editor_arguments_to_edit_the_prompt_body() {
    if !in_drawer_child(false) { drawer_case(false); }
}

#[test]
fn drawer_refuses_a_change_made_while_the_editor_was_open() {
    if !in_drawer_child(true) { drawer_case(true); }
}

#[test]
fn every_prompt_content_write_advances_the_stamp_used_by_an_open_editor() {
    let fixture = Fixture::new("prompt-read-stamp");
    let layout = Layout::at(fixture.home());
    let library = Library::open(&layout, Default::default()).unwrap();
    let id = library.create_prompt("Shared", "Group", "original").unwrap();
    let database = rusqlite::Connection::open(layout.prompts_db()).unwrap();
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64 + 60;
    database.execute("UPDATE prompts SET updated_at = ?1 WHERE id = ?2", rusqlite::params![stamp, id]).unwrap();
    let mut read = library.get_prompt(id).unwrap();
    library.update_prompt_since(id, library.get_prompt(id).unwrap().updated_at, None, Some("new body")).unwrap();
    for write in 0..4 {
        let now = library.get_prompt(id).unwrap();
        assert!(now.updated_at > read.updated_at, "a write reused or moved backwards the stamp held by an open editor");
        read = now;
        match write {
            0 => { library.update_prompt_since(id, library.get_prompt(id).unwrap().updated_at, Some("Renamed"), None).unwrap(); }
            1 => { library.set_favorite(id, true).unwrap(); }
            2 => { library.rename_category("Group", "Moved").unwrap(); }
            _ => { library.delete_category("Moved").unwrap(); }
        }
    }
    assert!(library.get_prompt(id).unwrap().updated_at > read.updated_at);
}
