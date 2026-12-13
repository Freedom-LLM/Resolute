#[path = "common/reads.rs"]
mod reads;

const SCHEDULE: &str = "dashboard/src/components/Schedule.tsx";
const PANEL: &str = "dashboard/src/components/DayPanel.tsx";

fn repository_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate sits two directories below the repository root")
        .to_path_buf()
}

fn read(rel: &str) -> String {
    reads::must_read(&repository_root().join(rel))
}

fn body_of(text: &str, opener: &str, what: &str) -> String {
    let start = text
        .find(opener)
        .unwrap_or_else(|| panic!("`{what}` carries no `{opener}`"));
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut walk = start
        + text[start..]
            .find('{')
            .unwrap_or_else(|| panic!("`{opener}` in `{what}` opens no body"));
    while walk < bytes.len() {
        match bytes[walk] {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return text[start..=walk].to_string();
                }
            }
            _ => {}
        }
        walk += 1;
    }
    panic!("`{opener}` in `{what}` never closes")
}

#[test]
fn a_typed_start_a_series_cannot_take_is_refused_before_the_write() {
    let source = read(SCHEDULE);
    let save = body_of(&source, "function saveEvent(", SCHEDULE);

    assert!(
        save.contains("if (value.isRepeat && typed !== held) {"),
        "the comparison between the start that was typed and the one this date \
         already had is not the whole of what decides, so a start the series cannot \
         take reaches the write anyway and the typing does nothing:\n{save}"
    );
    let refused = save
        .find("throw new Error(")
        .expect("the save refuses a start a series cannot take");
    let written = save
        .find("'update'")
        .expect("the save writes an event somewhere");
    assert!(
        refused < written,
        "the save writes before it refuses, so a date the operator tried to move is \
         saved anyway:\n{save}"
    );
}

#[test]
fn a_date_that_did_not_move_is_saved_like_any_other() {
    let source = read(SCHEDULE);
    let save = body_of(&source, "function saveEvent(", SCHEDULE);

    assert!(
        save.contains("Math.floor(Number(value.occurrenceAt ?? 0) / 60) * 60"),
        "the start a date already had is compared at a finer grain than the operator \
         can type, so an event whose start carries seconds is refused every time it \
         is saved, whatever was edited:\n{save}"
    );
    assert!(
        source.contains("occurrenceAt: Number(row.starts_at ?? 0)"),
        "nothing records which date of a series a form was opened on, so the save \
         has nothing to compare the typed start against"
    );
}

#[test]
fn the_refusal_names_the_date_that_can_be_moved() {
    let source = read(SCHEDULE);
    assert!(
        source.contains("Open the first date"),
        "the refusal tells the operator they cannot move this date and not where \
         they can, so the typing has nowhere to go"
    );
    assert!(
        source.contains("Nothing was saved."),
        "the refusal does not say whether the rest of the edit went through"
    );
}

#[test]
fn the_form_says_it_before_anything_is_typed() {
    let panel = read(PANEL);
    let at = panel
        .find("htmlFor=\"ev-start\"")
        .expect("the editor has a field for when an event starts");
    let window = &panel[at..(at + 600).min(panel.len())];
    assert!(
        window.contains("draft.isRepeat"),
        "the field an operator types a start into says nothing about a series, so \
         they find out only after saving:\n{window}"
    );
    assert!(
        window.contains("first date"),
        "the field says a series is involved without saying where its start is \
         set:\n{window}"
    );
}
