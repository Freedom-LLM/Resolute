#[path = "common/reads.rs"]
mod reads;

const DAEMON: &str = "dashboard/src/daemon.ts";

fn repository_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate sits two directories below the repository root")
        .to_path_buf()
}

fn daemon() -> String {
    reads::must_read(&repository_root().join(DAEMON))
}

fn body_after(source: &str, opener: &str) -> String {
    let at = source
        .find(opener)
        .unwrap_or_else(|| panic!("`{DAEMON}` carries no `{opener}`"));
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
    panic!("`{opener}` in `{DAEMON}` never closes")
}

#[test]
fn a_request_refused_for_its_token_is_sent_again_with_one_the_daemon_knows() {
    let source = daemon();
    let call = body_after(
        &source,
        "export async function call(message: ClientMessage)",
    );
    assert!(
        call.contains("if (answered.status === 401) {")
            && call.contains("await renew(held)")
            && call.matches("await put(message)").count() == 2,
        "a request the daemon refuses because it does not know the token is given \
         back to the caller as a refusal, and every request after it is refused the \
         same way, so the page is dead to the daemon until its stream happens to \
         drop:\n{call}"
    );
    let asked = call
        .find("await renew(held)")
        .expect("nothing asks for another token");
    let again = call
        .rfind("await put(message)")
        .expect("nothing sends the request at all");
    assert!(
        asked < again,
        "the request goes again before another token has been asked for, so it is \
         sent with the one the daemon has already refused:\n{call}"
    );
}

#[test]
fn what_sends_a_request_is_the_one_thing_that_holds_the_token() {
    let source = daemon();
    let put = body_after(&source, "async function put(message: ClientMessage)");
    assert!(
        put.contains("[TOKEN_HEADER]: token"),
        "what sends a request does not present the token this page holds"
    );
    assert!(
        put.contains("This browser has no token to send."),
        "a request sent with no token at all reaches the daemon and is refused \
         there rather than answered here"
    );
    assert_eq!(
        source.matches("'/api/call'").count(),
        1,
        "a request is sent from more than one place, so one of them can keep \
         presenting a token the daemon has refused"
    );
}

#[test]
fn two_requests_refused_at_once_ask_for_one_token_between_them() {
    let source = daemon();
    let call = body_after(
        &source,
        "export async function call(message: ClientMessage)",
    );
    assert!(
        call.contains("const held = token"),
        "a request does not note which token it presented, so it cannot tell a \
         refusal of its own token from one another request has already replaced"
    );
    assert!(
        call.contains("await renew(held)"),
        "a request asks for another token without saying which one it was refused \
         for"
    );
    let renewed = body_after(&source, "export function renew(held?: string | null)");
    assert!(
        renewed.contains("token !== held"),
        "every refused request asks for a token of its own, so two refused at once \
         each retire the other's and both go again with one the daemon has already \
         been told to forget:\n{renewed}"
    );
    let noticed = renewed
        .find("token !== held")
        .expect("the check is in the body");
    let exchanged = renewed.find("const pending = ").expect("nothing exchanges the old token");
    assert!(noticed < exchanged, "a request exchanges a token before noticing that another request replaced it: {renewed}");
}

#[test]
fn control_a_walk_over_a_call_without_the_step_finds_nothing() {
    let without = "export async function call(message: ClientMessage) {\n  return []\n}";
    let found = body_after(
        without,
        "export async function call(message: ClientMessage)",
    );
    assert_eq!(found, without);
    assert!(
        !found.contains("renew()"),
        "the walk reports a step that is not there"
    );
}
