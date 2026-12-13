#[path = "common/reads.rs"]
mod reads;

const APP: &str = "dashboard/src/App.tsx";
const CANVAS: &str = "dashboard/src/components/Canvas.tsx";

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

fn block(source: &str, opener: &str, what: &str) -> String {
    let at = source
        .find(opener)
        .unwrap_or_else(|| panic!("`{what}` carries no `{opener}`"));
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
    panic!("`{opener}` in `{what}` never closes")
}

#[test]
fn a_session_the_daemon_will_not_attach_to_is_still_the_one_on_screen() {
    let root = repository_root();
    let output = std::process::Command::new("timeout")
        .args(["--kill-after=2", "60", "node", "dashboard/tests/observed-state.cjs", "attachrefused"])
        .current_dir(&root).output().expect("the page behavior harness starts");
    assert!(output.status.success(), "{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    let source = read(APP);
    let attach = block(&source, "function attach(id: string) {", APP);
    let refused = attach
        .split_once(".catch((err: unknown) => {")
        .map(|(_, tail)| tail.to_string())
        .expect("nothing in the page answers an attach the daemon refused");
    assert!(
        refused.contains("setSession(id)"),
        "an attach the daemon refused leaves the page on no session at all, so what \
         the operator clicked shows nothing and what it did is unreadable:\n{refused}"
    );
    assert!(
        refused.contains("setAttached(false)"),
        "an attach the daemon refused leaves the page believing it can send into \
         that session:\n{refused}"
    );
    let taken = attach
        .split_once(".then(() => {")
        .and_then(|(_, tail)| tail.split_once(".catch("))
        .map(|(body, _)| body.to_string())
        .expect("nothing in the page answers an attach the daemon took");
    assert!(
        taken.contains("setAttached(true)"),
        "an attach the daemon took leaves the page believing it cannot send into \
         that session:\n{taken}"
    );
}

fn disabled_of(source: &str, element: &str) -> String {
    let at = source
        .find(&format!("<{element}"))
        .unwrap_or_else(|| panic!("the page has no `{element}` for an operator to use"));
    source[at..]
        .split_once("disabled={")
        .and_then(|(_, tail)| tail.split_once("}\n"))
        .map(|(expression, _)| expression.to_string())
        .unwrap_or_else(|| panic!("the `{element}` is never disabled for any reason"))
}

#[test]
fn nothing_is_typed_into_a_session_that_is_over() {
    let source = read(CANVAS);
    assert!(
        disabled_of(&source, "PageActionTextarea").contains("session !== null && !drivable"),
        "the box an operator types into is live over a session nothing can be sent \
         to, so what they type goes nowhere and says nothing"
    );
    let send = block(&source, "function send() {", CANVAS);
    let stopped = send
        .find("if (!drivable) {")
        .expect("a send into a session that is over reaches the daemon");
    let called = send
        .find("return call(")
        .expect("a send never reaches the daemon at all");
    assert!(
        stopped < called,
        "a send into a session that is over is answered only after it has been \
         sent:\n{send}"
    );
}

#[test]
fn a_session_that_is_over_says_so_where_the_operator_is_typing() {
    let source = read(CANVAS);
    let said = source
        .split_once("const SESSION_IS_OVER =")
        .and_then(|(_, tail)| tail.split_once("\n\n"))
        .map(|(copy, _)| copy.to_string())
        .expect("nothing says why a session cannot be typed into");
    assert!(
        said.contains("ended") && said.contains("read"),
        "what the operator is told about a session that is over does not say it is \
         over, or does not say its record is still there to read: {said}"
    );
    let invitation = source
        .split_once("placeholder={")
        .and_then(|(_, tail)| tail.split_once("\n            }"))
        .map(|(expression, _)| expression.to_string())
        .expect("the box an operator types into says nothing at all");
    assert!(
        invitation.contains("SESSION_IS_OVER")
            && invitation.contains("!drivable")
            && invitation.contains("What needs doing?"),
        "the box an operator types into invites a prompt it cannot take: {invitation}"
    );
}

const WRITES_INTO_A_SESSION: &[(&str, &str)] = &[
    ("Canvas.tsx", "session !== null && !drivable"),
    (
        "ModeSelect.tsx",
        "disabled={session !== null && (!drivable || waiting)}",
    ),
    (
        "DeployMenu.tsx",
        "disabled={!target.configured || session === null || !(drivable || watching)}",
    ),
    ("Canvas.tsx", "watching={refused === READ_ONLY}"),
];

#[test]
fn every_control_that_writes_into_a_session_is_closed_over_one_that_is_over() {
    let root = repository_root().join("dashboard/src/components");
    for (file, closed) in WRITES_INTO_A_SESSION {
        let source = reads::must_read(&root.join(file));
        assert!(
            source.contains(closed),
            "the control in `{file}` writes into whatever session is on screen, so \
             an operator can still change a session that is over"
        );
    }
    let canvas = read(CANVAS);
    let attaching = block(&canvas, "function attach(file: File) {", CANVAS);
    assert!(
        attaching.contains("if (!drivable) {"),
        "a file dropped on a session that is over is sent to the daemon \
         anyway:\n{attaching}"
    );
}

#[test]
fn control_a_walk_over_an_attach_without_the_step_finds_nothing() {
    let without = "function attach(id: string) {\n  return\n}\n";
    let found = block(without, "function attach(id: string) {", "a page");
    assert_eq!(found, "function attach(id: string) {\n  return\n}");
    assert!(
        !found.contains("setAttached"),
        "the walk reports a step that is not there"
    );
}
