#[path = "common/reads.rs"]
mod reads;

const COMPONENTS: &str = "dashboard/src/components";

const DESTROYS: &[(&str, &str)] = &[
    ("PromptEditor.tsx", "onDelete(prompt.id)"),
    ("AutomationEditor.tsx", "onDelete(automation.id)"),
    ("DayPanel.tsx", "onDelete(draft.id, draft.version)"),
    ("CategoryManager.tsx", "onDelete(row.name)"),
    ("SessionMenu.tsx", "type: 'session.forget'"),
];

const DESTROYS_BEHIND_A_NAME: &[(&str, &str, &str)] = &[(
    "Notes.tsx",
    "function remove()",
    "onConfirm={onceRemove(remove)}",
)];

const ASKS_FIRST: &[&str] = &["onConfirm=", "confirming ==="];

const LOOKBACK: usize = 520;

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

fn destroys_without_asking(source: &str, call: &str) -> Vec<String> {
    let mut unasked = Vec::new();
    let mut from = 0;
    while let Some(found) = source[from..].find(call) {
        let at = from + found;
        let back = at.saturating_sub(LOOKBACK);
        let window = &source[back..at];
        if !ASKS_FIRST.iter().any(|guard| window.contains(guard)) {
            unasked.push(window.trim().to_string());
        }
        from = at + call.len();
    }
    unasked
}

#[test]
fn nothing_the_page_destroys_goes_on_one_press() {
    let mut checked = 0;
    for (file, call) in DESTROYS {
        let source = read(file);
        assert!(
            source.contains(call),
            "this walk is aimed at `{call}`, which `{file}` does not do"
        );
        checked += 1;
        let unasked = destroys_without_asking(&source, call);
        assert!(
            unasked.is_empty(),
            "`{file}` destroys what the operator was looking at on a single press, \
             with nothing asked and nothing to undo it:\n{}",
            unasked.join("\n---\n")
        );
    }
    assert!(
        checked >= 5,
        "the walk reads fewer destructive controls than the page offers"
    );
}

#[test]
fn a_step_that_destroys_is_reached_from_the_question_and_nowhere_else() {
    for (file, declared, asked) in DESTROYS_BEHIND_A_NAME {
        let source = read(file);
        assert!(
            source.contains(declared),
            "this walk is aimed at `{declared}`, which `{file}` does not declare"
        );
        assert!(
            source.contains(asked),
            "`{file}` does not reach what destroys from the question it asks"
        );
        let name = declared
            .trim_start_matches("function ")
            .trim_end_matches("()");
        let elsewhere = source.replacen(declared, "", 1);
        let pressed = elsewhere.matches(&format!("{name})")).count()
            + elsewhere.matches(&format!("{name}()")).count();
        assert_eq!(
            pressed, 1,
            "`{file}` reaches `{name}` from somewhere other than the question, so \
             there is a press that destroys with nothing asked"
        );
    }
}

#[test]
fn the_question_names_what_goes() {
    for file in ["PromptEditor.tsx", "AutomationEditor.tsx", "DayPanel.tsx"] {
        let source = read(file);
        let asked = source
            .split("<ConfirmAction")
            .nth(1)
            .unwrap_or_else(|| panic!("`{file}` asks nothing before it destroys"));
        assert!(
            asked.contains("title={`Delete ${"),
            "the question in `{file}` does not name the thing it is about to destroy, \
             so an operator with two open cannot tell which one they are answering for"
        );
        assert!(
            asked.contains("It cannot be undone."),
            "the question in `{file}` does not say the answer is final"
        );
    }
}

#[test]
fn a_series_says_that_every_date_in_it_goes() {
    let source = read("DayPanel.tsx");
    assert!(
        source.contains("Every date in the series. It cannot be undone."),
        "deleting one date of a repeating event takes the whole series and the \
         question does not say so"
    );
    assert!(
        source.contains("draft.repeat !== 'never'"),
        "the question asks the same thing of a single date and of a series"
    );
}

#[test]
fn control_a_press_that_destroys_with_no_question_is_seen() {
    let bare = "<button onClick={() => onDelete(prompt.id)}>Delete</button>";
    assert!(
        !destroys_without_asking(bare, "onDelete(prompt.id)").is_empty(),
        "the walk cannot see a press that destroys with nothing asked"
    );
    let asked = "<ConfirmAction onConfirm={() => onDelete(prompt.id)} />";
    assert!(
        destroys_without_asking(asked, "onDelete(prompt.id)").is_empty(),
        "the walk refuses a press that does ask first"
    );
}
