#[path = "common/reads.rs"]
mod reads;

const APP: &str = "dashboard/src/App.tsx";

const ASKED: &str = "asked.current = id";
const STALE: &str = "if (asked.current !== id";

fn repository_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate sits two directories below the repository root")
        .to_path_buf()
}

fn app() -> String {
    reads::must_read(&repository_root().join(APP))
}

fn body_after(source: &str, opener: &str) -> String {
    let at = source
        .find(opener)
        .unwrap_or_else(|| panic!("`{APP}` carries no `{opener}`"));
    let tail = &source[at..];
    let mut depth = 0i32;
    for (index, ch) in tail.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return tail[..=index].to_string();
                }
            }
            _ => {}
        }
    }
    panic!("`{opener}` in `{APP}` never closes")
}

#[test]
fn an_attach_records_which_session_the_operator_asked_for() {
    let attach = body_after(&app(), "function attach(id: string) {");
    let recorded = attach
        .find(ASKED)
        .expect("the page does not record which session the operator asked for");
    let sent = attach
        .find("session.attach")
        .expect("the page asks the daemon for no session at all");
    assert!(
        recorded < sent,
        "the page records what it asked for after it has asked, so two presses in \
         flight race and the slower answer wins:\n{attach}"
    );
}

#[test]
fn an_answer_about_a_session_nobody_is_waiting_for_changes_nothing() {
    let attach = body_after(&app(), "function attach(id: string) {");

    let shown = attach
        .find("setSession(id)")
        .expect("the page never shows the session it attached to");
    let before_shown = attach[..shown].rfind(STALE).expect(
        "an attach that answers shows its session whether or not the \
                 operator has since asked for another one",
    );
    assert!(
        before_shown > attach.find(ASKED).unwrap_or(0),
        "the page reads what it asked for before it has recorded it"
    );

    let refused = attach
        .find("setAttachFailed(err")
        .expect("the page never says an attach was refused");
    let before_refused = attach[..refused].rfind(STALE).unwrap_or(0);
    assert!(
        before_refused > shown,
        "an attach refused about a session the operator has moved on from empties \
         the page and puts its message up over the session they did ask for:\n{attach}"
    );

    assert_eq!(
        attach.matches(STALE).count(),
        2,
        "one of the two answers an attach can give is acted on without asking \
         whether it is still the one the operator is waiting for"
    );
}

#[test]
fn control_a_page_that_acts_on_every_answer_is_seen() {
    let loose = "function attach(id: string) {\n  ok({}).then(() => setSession(id))\n}";
    assert!(
        !loose.contains(STALE),
        "the control reads a page that already guards, so it proves nothing"
    );
    let guarded = body_after(&app(), "function attach(id: string) {");
    assert!(
        guarded.contains(STALE),
        "the walk cannot see the guard it is looking for"
    );
}
