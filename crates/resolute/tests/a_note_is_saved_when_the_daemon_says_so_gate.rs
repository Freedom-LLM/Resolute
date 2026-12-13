#[path = "common/reads.rs"]
mod reads;

const NOTES: &str = "dashboard/src/components/Notes.tsx";
const FOOTER_WORD: &str = "', saved'";
const OPENER: &str = "function save() {";

fn repository_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate sits two directories below the repository root")
        .to_path_buf()
}

fn body_of(text: &str, opener: &str) -> String {
    let start = text
        .find(opener)
        .unwrap_or_else(|| panic!("`{NOTES}` carries no `{opener}`"));
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut walk = start + opener.len() - 1;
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
    panic!("`{opener}` in `{NOTES}` never closes")
}

#[test]
fn the_page_says_a_note_is_saved_only_once_the_daemon_has_taken_it() {
    let source = reads::must_read(&repository_root().join(NOTES));
    assert!(
        source.contains(FOOTER_WORD),
        "`{NOTES}` does not carry {FOOTER_WORD}, so this walk is aimed at a word \
         the footer does not print"
    );

    let body = body_of(&source, OPENER);
    assert_eq!(
        body.matches("setSaved(").count(),
        1,
        "the save marks the note clean in more than one place, so one of them can \
         run without the daemon having taken the note:\n{body}"
    );

    let marked = body
        .find("setSaved(")
        .expect("the save marks the note clean somewhere");
    let resolved = body
        .find(".then(")
        .expect("the save waits on the daemon somewhere");
    assert!(
        resolved < marked,
        "the save marks the note clean before the daemon has answered, so a save \
         the daemon refuses still reads as saved, the Save button goes quiet, and \
         the next new note discards the text with no warning:\n{body}"
    );
    assert!(
        body.contains(".catch("),
        "the save does not report a refusal, so a note the daemon would not take \
         fails silently:\n{body}"
    );
}

#[test]
fn renaming_a_note_moves_it_rather_than_writing_a_second_one() {
    let source = reads::must_read(&repository_root().join(NOTES));
    let body = body_of(&source, OPENER);

    assert!(
        body.contains("'move'") && body.contains("to_title"),
        "the save never asks the store to move a note, so changing a title or a \
         folder writes a second file and leaves the first one behind:\n{body}"
    );

    let compared = body
        .find("held.title !== named")
        .expect("the save compares the title it is writing against the one on disk");
    let moved = body.find("'move'").expect("the save can move a note");
    assert!(
        compared < moved,
        "the save moves without first asking whether anything about the note's \
         identity changed, so an ordinary save renames a file that did not move:\n{body}"
    );

    assert!(
        body.contains("held.folder !== folder"),
        "the save decides a note has been renamed from its title alone, so moving \
         a note between folders still leaves a copy behind:\n{body}"
    );
}

#[test]
fn the_note_the_page_is_editing_is_the_one_it_opened() {
    let source = reads::must_read(&repository_root().join(NOTES));
    let opened = body_of(&source, "function open(note: NoteFile) {");
    let stored = opened
        .split_once("setStored({")
        .map(|(_, rest)| rest.split_once("})").map(|(held, _)| held).unwrap_or(rest))
        .unwrap_or_default();
    assert!(
        stored.contains("folder: note.folder") && stored.contains("title: note.title"),
        "opening a note does not record which note it is, so the page has no \
         identity to compare a renamed one against:\n{opened}"
    );
    for opener in [
        "function load(note: NoteFile | 'new') {",
        "function revert() {",
    ] {
        let body = body_of(&source, opener);
        assert!(
            body.contains("setStored(null)"),
            "`{opener}` leaves the editor holding the last note's identity, so the \
             next save would rename that note to whatever is typed next:\n{body}"
        );
    }
}
