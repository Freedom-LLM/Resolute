#[path = "common/reads.rs"]
mod reads;

const COMPONENTS: &str = "dashboard/src/components";

const CARRIERS: &[&str] = &["Library.tsx", "Automations.tsx", "Schedule.tsx"];

const EDITORS: &[(&str, &[&str])] = &[
    ("Library.tsx", &["setView({ mode: 'browse' })"]),
    ("Automations.tsx", &["setView({ mode: 'list' })"]),
    ("DayPanel.tsx", &["closeDraft()"]),
];

const REACHES_THE_DAEMON: &[&str] = &["carry(", "onSave(", "onDelete(", "store("];

const LOOKBACK: usize = 220;

fn repository_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate sits two directories below the repository root")
        .to_path_buf()
}

fn read(file: &str) -> String {
    reads::must_read(&repository_root().join(COMPONENTS).join(file))
}

fn closes_on_a_daemon_call(source: &str, token: &str) -> Vec<String> {
    let mut unguarded = Vec::new();
    let mut from = 0;
    while let Some(found) = source[from..].find(token) {
        let at = from + found;
        let mut back = at.saturating_sub(LOOKBACK);
        while !source.is_char_boundary(back) {
            back -= 1;
        }
        let window = &source[back..at];
        if REACHES_THE_DAEMON.iter().any(|call| window.contains(call)) && !window.contains("kept") {
            unguarded.push(window.trim().to_string());
        }
        from = at + token.len();
    }
    unguarded
}

#[test]
fn what_carries_an_edit_to_the_daemon_reports_whether_it_landed() {
    for file in CARRIERS {
        let source = read(file);
        let carry = source
            .split("const carry = useCallback(")
            .nth(1)
            .and_then(|tail| tail.split_once("[reload],"))
            .map(|(body, _)| body.to_string())
            .unwrap_or_else(|| panic!("{file} carries nothing to the daemon"));
        assert!(
            carry.contains("Promise<boolean>") && carry.contains("carried("),
            "{file} carries an edit to the daemon other than through carried(), which \
             says whether it landed, so nothing downstream can wait for the answer"
        );
    }
    let shared = reads::must_read(&repository_root().join("dashboard/src/carry.ts"));
    assert!(
        shared.contains("Promise<boolean>") && shared.contains("return true") && shared.contains("return false"),
        "carried() carries an edit to the daemon and does not say whether it landed"
    );
}

#[test]
fn an_editor_stays_open_until_the_daemon_has_taken_what_it_holds() {
    let mut checked = 0;
    for (file, closes) in EDITORS {
        let source = read(file);
        for token in *closes {
            assert!(
                source.contains(token),
                "this walk is aimed at `{token}`, which `{file}` does not do"
            );
            checked += 1;
            let unguarded = closes_on_a_daemon_call(&source, token);
            assert!(
                unguarded.is_empty(),
                "`{file}` closes its editor on a save the daemon has not answered, so \
                 a refused save takes the operator's typing with it:\n{}",
                unguarded.join("\n---\n")
            );
        }
    }
    assert!(checked >= 3, "the walk read no editor at all");
}

const SHOWS_THE_REFUSAL: &[(&str, &str, &str)] = &[
    ("PromptEditor.tsx", "editor__foot", "onceSubmit(submit)"),
    ("AutomationEditor.tsx", "editor__foot", "onceSubmit(submit)"),
    ("DayPanel.tsx", "day__foot", "onceSave("),
];

const REFUSAL: &str = "{refused ? <p className=\"hint\" role=\"alert\">{refused}</p> : null}";

#[test]
fn an_editor_shows_the_refusal_where_the_operator_is_looking() {
    for file in ["Library.tsx", "Automations.tsx", "Schedule.tsx"] {
        let source = read(file);
        assert!(
            source.contains("refused={failed}"),
            "`{file}` keeps its editor open on a refused save and says why somewhere \
             the operator is not looking"
        );
    }
    for (file, foot, submits) in SHOWS_THE_REFUSAL {
        let source = read(file);
        let opener = format!("<div className=\"{foot}\">");
        let feet: Vec<&str> = source.split(opener.as_str()).skip(1).collect();
        assert!(!feet.is_empty(), "`{file}` has no `{foot}` to read");
        let pressed: Vec<&&str> = feet.iter().filter(|foot| foot.contains(submits)).collect();
        assert_eq!(
            pressed.len(),
            1,
            "`{file}` submits from {} of its `{foot}` blocks, so this walk cannot \
             tell which one the operator is looking at",
            pressed.len()
        );
        assert!(
            pressed[0].contains(REFUSAL),
            "`{file}` shows the refusal somewhere other than beside the control the \
             operator pressed, so an editor that stayed open says nothing in front \
             of them"
        );
    }
}

#[test]
fn what_an_editor_submits_is_something_a_latch_can_hold() {
    for (file, _, _) in SHOWS_THE_REFUSAL {
        let source = read(file);
        if !source.contains("function submit()") {
            continue;
        }
        assert!(
            source.contains("    return onSave({"),
            "`{file}` submits and hands back nothing, so the latch that stops a \
             second press releases before the first press has landed"
        );
    }
    for file in ["Library.tsx", "Automations.tsx"] {
        let source = read(file);
        assert!(
            source.contains("    return carry("),
            "`{file}` carries the save and hands back nothing, so the editor above \
             it cannot wait and its latch releases at once"
        );
    }
}

#[test]
fn control_a_close_that_no_daemon_call_reaches_is_left_alone() {
    let cancel = "<button onClick={closeDraft}>Cancel</button>";
    assert!(
        closes_on_a_daemon_call(cancel, "closeDraft()").is_empty(),
        "the walk refuses a cancel, which closes because the operator said so"
    );
    let bad = "void carry(store('x', 'y'))\n    closeDraft()";
    assert!(
        !closes_on_a_daemon_call(bad, "closeDraft()").is_empty(),
        "the walk cannot see a close that follows a call to the daemon"
    );
}

#[test]
fn a_wide_character_where_the_window_starts_does_not_stop_the_scan() {
    let comment = format!("// é{}\n", "x".repeat(204));
    let wide = format!("{comment}carry(value); closeDraft();");
    let narrow = wide.replacen('é', "e", 1);
    assert_eq!(closes_on_a_daemon_call(&narrow, "closeDraft(").len(), 1, "the control failed");
    assert_eq!(closes_on_a_daemon_call(&wide, "closeDraft(").len(), 1);
}
