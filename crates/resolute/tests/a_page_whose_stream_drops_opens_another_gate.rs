#[path = "common/reads.rs"]
mod reads;

const APP: &str = "dashboard/src/App.tsx";
const DAEMON: &str = "dashboard/src/daemon.ts";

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

fn body_after(source: &str, opener: &str, what: &str) -> String {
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
fn a_page_can_ask_for_another_session_token() {
    let source = read(DAEMON);
    assert!(
        source.contains("onGone: (why: string | null, gone: Gone) => void"),
        "a page is told its stream went and not what kind of going it was, so it \
         either gives up on a hiccup or asks again for ever with a token nothing \
         will accept"
    );
    assert!(
        source.contains("let launch: string | null = null"),
        "the page throws away the launch link the moment it trades it in, so it has \
         nothing to trade for another session token when the one it holds dies"
    );
    let renewed = body_after(&source, "export function renew(", DAEMON);
    assert!(renewed.contains("launch?.length === 0 ? farewell().then(asking) : asking()"), "renewal does not replace the old page in one exchange: {renewed}");
    let exchange = body_after(&source, "async function exchange(", DAEMON);
    assert!(exchange.contains("{ launch, token }"), "renewal omits its old page token: {exchange}");
}

#[test]
fn a_dropped_stream_is_opened_again() {
    let source = read(APP);
    let again = body_after(&source, "const again = (why: string | null, openedWith: string | null) => {", APP);
    assert!(
        again.contains("setTimeout(() => open("),
        "nothing opens another stream after one drops, so a page stays dark until \
         somebody reloads it:\n{again}"
    );
    let gave_up = body_after(&source, "const giveUp = (why: string | null) => {", APP);
    let says = |body: &str| {
        body.split_once("setConnectionWhy(")
            .and_then(|(_, tail)| tail.split_once(")\n"))
            .map(|(said, _)| said.to_string())
            .unwrap_or_default()
    };
    assert!(
        !says(&again).is_empty() && says(&again) != says(&gave_up),
        "a page asking for another stream tells the operator what a page that has \
         given up tells them, so they cannot tell waiting from dead:\n{}\n{}",
        says(&again),
        says(&gave_up)
    );
    let gone = body_after(&source, "onGone: (why, gone) => {", APP);
    assert!(
        gone.contains("if (gone === 'retry') again(why, held)") && gone.contains("else giveUp(why)"),
        "what a page does when its stream goes does not turn on what kind of going \
         it was:\n{gone}"
    );
    assert!(
        source.contains("(afresh ? renew(openedWith) : authorize())"),
        "a page asking for another stream presents the session token whose stream \
         just ended, which the daemon holds one stream for and will not take again"
    );
    assert!(
        source.contains("window.setTimeout(() => open(true, openedWith), waitFor(refusedRuns))"),
        "the attempt a page makes after waiting presents the same token as the one \
         that failed"
    );
}

#[test]
fn a_page_the_daemon_will_not_take_back_stops_and_says_so() {
    let source = read(APP);
    let given_up = body_after(&source, "const giveUp = (why: string | null) => {", APP);
    assert!(
        !given_up.contains("setTimeout"),
        "a page whose token nothing will accept keeps asking anyway:\n{given_up}"
    );
    assert!(
        given_up.contains("why ?? ''"),
        "a page that has stopped trying does not show what it was told, so what is \
         on screen is a cause nobody observed:\n{given_up}"
    );
    assert!(
        given_up.contains("said.includes(THE_WAY_BACK)"),
        "a page says how to get back in twice when what the daemon told it already \
         says it:\n{given_up}"
    );
    let refused = body_after(&source, ".catch((err: unknown) => {", APP);
    assert!(
        refused.contains("if (err instanceof DaemonError && !err.again) giveUp(why)")
            && refused.contains("else again(why, held)"),
        "a daemon that could not be reached at all reads the same as one that \
         answered and refused, and a refusal the daemon will stop making reads the \
         same as one that will never change, so a page gives up on a \
         hiccup:\n{refused}"
    );
    let said = source
        .split("const OPEN_A_PAGE_THE_DAEMON_WILL_TAKE =")
        .nth(1)
        .and_then(|tail| tail.split_once("\n\n"))
        .map(|(copy, _)| copy.to_string())
        .expect("the page says nothing when it stops trying");
    assert!(
        said.contains("resolute dashboard"),
        "the page tells the operator it cannot go on and not what to do about it"
    );
}

#[test]
fn how_long_a_page_waits_before_asking_again_is_bounded() {
    let source = read(APP);
    let wait = body_after(&source, "function waitFor(attempt: number): number {", APP);
    let returned = wait
        .rsplit_once("return ")
        .map(|(_, tail)| tail.to_string())
        .expect("nothing says how long a page waits before asking again");
    assert!(
        returned.contains("LONGEST_WAIT_MS"),
        "how long a page waits before asking for another stream grows without \
         bound:\n{returned}"
    );
    assert!(
        source.contains("const LONGEST_WAIT_MS = 30000"),
        "the longest a page will wait before asking again is not written down as a \
         number anybody can read"
    );
    let opened = body_after(&source, "onOpen: () => {", APP);
    assert!(
        opened.contains("refusedRuns = 0"),
        "a page that gets its stream back still counts the drops before it, so the \
         next drop waits as though it were the tenth:\n{opened}"
    );
}

#[test]
fn control_a_walk_over_a_page_without_the_step_finds_nothing() {
    let without = "const again = (why: string | null, openedWith: string | null) => {\n  return\n}\n";
    let found = body_after(without, "const again = (why: string | null, openedWith: string | null) => {", "a page");
    assert_eq!(
        found,
        "const again = (why: string | null, openedWith: string | null) => {\n  return\n}"
    );
    assert!(
        !found.contains("setTimeout"),
        "the walk reports a step that is not there"
    );
}
