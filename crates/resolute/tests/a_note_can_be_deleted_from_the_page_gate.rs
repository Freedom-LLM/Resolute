#[path = "common/reads.rs"]
mod reads;

const NOTES: &str = "dashboard/src/components/Notes.tsx";
const CONFIRM: &str = "dashboard/src/components/Confirm.tsx";
const STORES: &str = "crates/resolute/src/daemon/stores.rs";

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

#[test]
fn the_page_asks_the_store_to_delete_a_note() {
    let notes = read(NOTES);
    assert!(
        notes.contains("store('notes', 'delete'"),
        "the page never asks the store to delete a note, so an operator who wants one \
         gone has to reach past the page to the files"
    );

    let daemon = read(STORES);
    let allowed = daemon
        .split("Store::Notes => &[")
        .nth(1)
        .and_then(|tail| tail.split_once(']'))
        .map(|(body, _)| body.to_string())
        .expect("the daemon lists what a notes call may ask for");
    assert!(
        allowed.contains("\"delete\""),
        "the page asks for an action the daemon does not allow, so the button is \
         refused every time it is pressed: {allowed}"
    );
}

#[test]
fn deleting_a_note_is_asked_about_first() {
    let notes = read(NOTES);
    assert!(
        notes.contains("onClick={() => setRemoving(true)}"),
        "the delete control does something other than open the question, so a press \
         removes a note with nothing asked"
    );
    let dialog = notes
        .split("title=\"Delete this note\"")
        .nth(1)
        .and_then(|tail| tail.split_once("/>"))
        .map(|(body, _)| body.to_string())
        .expect("the page carries a question about deleting a note");
    assert!(
        dialog.contains("onConfirm={onceRemove(remove)}"),
        "the answer to the question is wired to something other than the delete, or \
         it is wired without the latch that keeps one press to one delete: {dialog}"
    );
    assert!(
        dialog.contains("cannot be undone"),
        "the question does not say the note is not coming back: {dialog}"
    );
    assert!(
        dialog.contains("fileNameFor(stored.title)"),
        "the question does not name the file it is about to remove, so an operator \
         with two notes open cannot tell which one they are answering for: {dialog}"
    );
}

#[test]
fn only_a_note_the_store_holds_offers_to_be_deleted() {
    let notes = read(NOTES);
    assert!(
        notes.contains("{stored === null ? null : ("),
        "a note that was never saved offers a delete, which asks the store to remove \
         a file it does not have"
    );
}

#[test]
fn a_question_carries_its_own_heading_words_and_answer() {
    let confirm = read(CONFIRM);
    assert!(
        confirm.contains("body: string"),
        "the words a question shows are not the caller's, so a question about \
         deleting something inherits the words of a question about leaving"
    );
    assert!(
        confirm.contains("title?: string") && confirm.contains("confirmLabel?: string"),
        "a question cannot be given its own heading or its own answer, so every one \
         shows the same heading and the same answer whatever it asks"
    );
}
