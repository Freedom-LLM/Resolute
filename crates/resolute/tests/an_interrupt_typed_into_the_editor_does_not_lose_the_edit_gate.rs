mod common;

use common::Fixture;
use std::os::unix::process::CommandExt;

fn an_editor(fixture: &Fixture, interrupts: bool, survives_it: bool) -> std::path::PathBuf {
    let editor = fixture.root.join(match (interrupts, survives_it) {
        (false, _) => "quiet-editor",
        (true, true) => "interrupted-editor",
        (true, false) => "interruptible-editor",
    });
    let interrupt = if interrupts { "kill -INT 0\nsleep 1\n" } else { "" };
    let trap = if survives_it { "trap '' INT\n" } else { "" };
    std::fs::write(
        &editor,
        format!("#!/bin/sh\n{trap}{interrupt}printf 'the edited body' > \"$1\"\nexit 0\n"),
    )
    .unwrap();
    std::fs::set_permissions(&editor, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    editor
}

fn an_edit(tag: &str, interrupts: bool) -> (Option<i32>, String, String) {
    an_edit_with(tag, interrupts, true)
}

fn an_edit_with(tag: &str, interrupts: bool, survives_it: bool) -> (Option<i32>, String, String) {
    let fixture = Fixture::new(tag);
    let made = fixture.cli(&["prompt", "new", "ledger", "--category", "books", "--body", "the first body"]);
    assert_eq!(made.code(), 0, "the control failed: the prompt was not made:\n{}", made.all());
    let id = made
        .stdout
        .split_whitespace()
        .last()
        .map(|word| word.trim_end_matches('.').to_string())
        .unwrap_or_default();
    let editor = an_editor(&fixture, interrupts, survives_it);
    let mut command = std::process::Command::new(common::BIN);
    command
        .args(["prompt", "edit", &id])
        .current_dir(fixture.project())
        .env("RESOLUTE_HOME", fixture.home())
        .env("NO_COLOR", "1")
        .env("EDITOR", &editor)
        .stdin(std::process::Stdio::null())
        .process_group(0);
    // SAFETY: signal is async-signal-safe; it starts resolute with the default interrupt disposition an operator's terminal gives it.
    unsafe {
        command.pre_exec(|| {
            libc::signal(libc::SIGINT, libc::SIG_DFL);
            Ok(())
        });
    }
    let out = command.output().expect("the binary runs");
    let shown = fixture.cli(&["prompt", "show", &id]).all();
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    (out.status.code(), said, shown)
}

#[test]
fn an_interrupt_typed_into_an_editor_that_survives_it_does_not_end_the_edit() {
    let (code, said, shown) = an_edit("editor-quiet", false);
    assert_eq!(code, Some(0), "the control failed: an edit with no interrupt did not succeed:\n{said}");
    assert!(shown.contains("the edited body"), "the control failed: the edit was not saved:\n{shown}");

    let (code, said, shown) = an_edit("editor-interrupted", true);
    assert_eq!(
        code,
        Some(0),
        "an interrupt typed into the editor ended `resolute prompt edit` while the editor went on, so the edit it saved was never kept:\n{said}"
    );
    assert!(shown.contains("the edited body"), "the body the editor saved after an interrupt is not the prompt's:\n{shown}\n{said}");
}

#[test]
fn an_editor_that_stops_on_an_interrupt_is_still_stopped_by_it() {
    let (code, said, shown) = an_edit_with("editor-interruptible", true, false);
    assert_ne!(code, Some(0), "an editor that stops on an interrupt was not stopped by it, so the interrupt never reached it:\n{said}\n{shown}");
    assert!(said.contains("exited with an error. Nothing was saved."), "an editor stopped by an interrupt is not said to have exited with nothing saved:\n{said}");
    assert!(shown.contains("the first body") && !shown.contains("the edited body"), "an edit whose editor was stopped by an interrupt was saved anyway:\n{shown}\n{said}");
}
