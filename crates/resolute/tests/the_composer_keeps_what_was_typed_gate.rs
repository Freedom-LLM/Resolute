#[path = "common/reads.rs"]
mod reads;

const CANVAS: &str = "dashboard/src/components/Canvas.tsx";
const OPENER: &str = "function send() {";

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
        .unwrap_or_else(|| panic!("`{CANVAS}` carries no `{opener}`"));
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
    panic!("`{opener}` in `{CANVAS}` never closes")
}

fn taken_by_the_daemon(send: &str) -> String {
    body_of(send, ".then((answered) => {")
}

fn started_by_the_daemon(send: &str) -> String {
    body_of(send, ".then((refused) => {")
}

fn after_a_refusal_returns(block: &str, what: &str) -> bool {
    let refused = block.find("if (refused !== null) {").or_else(|| block.find("if (refused) {"));
    let returned = refused.and_then(|at| block[at..].find("return").map(|back| at + back));
    let done = block.find(what);
    matches!((returned, done), (Some(returned), Some(done)) if returned < done)
}

#[test]
fn the_composer_clears_only_once_the_daemon_has_taken_the_message() {
    let body = body_of(&reads::must_read(&repository_root().join(CANVAS)), OPENER);

    assert_eq!(
        body.matches("setText('')").count(),
        2,
        "the composer empties itself somewhere other than after the daemon took the message \
         into a session or started one with it:\n{body}"
    );
    assert!(
        after_a_refusal_returns(&taken_by_the_daemon(&body), "setText('')"),
        "the composer empties itself outside the answer the daemon gave, so a \
         message that goes nowhere takes what was typed with it:\n{body}"
    );
    assert!(
        after_a_refusal_returns(&started_by_the_daemon(&body), "setText('')"),
        "the composer empties itself before the daemon started the session it was \
         typed for, so a refused start takes what was typed with it:\n{body}"
    );
    assert!(
        body.contains(".catch("),
        "the composer does not report a send that failed outright:\n{body}"
    );
}

#[test]
fn nothing_is_sent_to_a_session_that_is_not_there() {
    let body = body_of(&reads::must_read(&repository_root().join(CANVAS)), OPENER);

    assert!(
        body.contains("session_id: session,"),
        "the composer works a session id out of what it has rather than sending the \
         one it holds, so the daemon can be asked to deliver a message to a session \
         that does not exist:\n{body}"
    );
    let no_session = body_of(&body, "if (session === null) {");
    assert!(
        no_session.contains("return onStartWith(body, taken)"),
        "a message typed with no session open does not start one:\n{body}"
    );
    assert!(
        !no_session.contains("type: 'input'"),
        "the composer sends the message as input from inside the branch that found no \
         session:\n{body}"
    );
}

#[test]
fn the_screen_moves_on_only_for_a_message_that_landed() {
    let canvas = reads::must_read(&repository_root().join(CANVAS));
    let body = body_of(&canvas, OPENER);
    let moved = body_of(&canvas, "function sent() {");

    assert_eq!(
        canvas.matches("setHeroOut(true)").count(),
        1,
        "the screen is moved on from more than one place, so one of them can run \
         without the daemon having taken the message:\n{canvas}"
    );
    assert!(moved.contains("setHeroOut(true)"), "the control failed: the screen does not move on in sent()");
    assert_eq!(body.matches("sent()").count(), 2, "the screen is moved on from somewhere else in send():\n{body}");
    assert!(
        after_a_refusal_returns(&taken_by_the_daemon(&body), "sent()")
            && after_a_refusal_returns(&started_by_the_daemon(&body), "sent()"),
        "the screen leaves its opening state outside the answer the daemon gave, so \
         a refused message still looks like the start of a session:\n{body}"
    );
}
