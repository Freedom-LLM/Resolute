#[path = "common/reads.rs"]
mod reads;

use std::path::PathBuf;
use std::process::{Command, Stdio};

const APP: &str = "dashboard/src/App.tsx";
const CANVAS: &str = "dashboard/src/components/Canvas.tsx";
const ATTACHMENT: &str = "dashboard/src/attachment.ts";

fn repository_root() -> PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate sits two directories below the repository root")
        .to_path_buf()
}

fn read(rel: &str) -> String {
    reads::must_read(&repository_root().join(rel))
}

fn node_runs(script: &str) -> String {
    let dir = resolute::storage::scratch::root().join(format!(
        "page-watches-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    let driver = dir.join("drive.mjs");
    std::fs::write(&driver, script).expect("a driver");
    let output = Command::new("timeout")
        .args(["--kill-after=3", "600", "node", "--experimental-strip-types", "--no-warnings"])
        .arg(&driver)
        .stdin(Stdio::null())
        .output()
        .unwrap_or_else(|err| {
            panic!("node is not on this host ({err}), so this gate cannot drive the page's logic and must not say it holds")
        });
    let _ = std::fs::remove_dir_all(&dir);
    let said = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "the driver did not run: {}\n{said}",
        String::from_utf8_lossy(&output.stderr)
    );
    said
}

fn driver(steps: &str) -> String {
    format!(
        "import {{ noteFrame, drivable, whyNot }} from '{}'\nlet held = {{}}\nlet attached = false\nconst say = (label) => console.log(label + ' ' + drivable(attached, held['s'] ?? null) + ' ' + JSON.stringify(whyNot(attached, held['s'] ?? null)))\n{steps}\n",
        repository_root().join(ATTACHMENT).display()
    )
}

fn verdicts(said: &str) -> Vec<(String, bool, String)> {
    said.lines()
        .filter(|line| !line.is_empty())
        .map(|line| {
            let mut parts = line.splitn(3, ' ');
            let label = parts.next().unwrap_or("").to_string();
            let can = parts.next().unwrap_or("") == "true";
            let why = parts.next().unwrap_or("").to_string();
            (label, can, why)
        })
        .collect()
}

#[test]
fn a_read_only_page_does_not_claim_someone_holds_free_control() {
    let said = node_runs(&driver(
        "held = noteFrame(held, { type: 'attached', session_id: 's', role: 'read_only', state: 'running' })\n\
         attached = true\n\
         say('read-only')\n\
         held = noteFrame(held, { type: 'attached', session_id: 's', role: 'interactive', state: 'running' })\n\
         say('promoted')\n",
    ));
    let seen = verdicts(&said);
    assert_eq!(seen.len(), 2);
    assert!(!seen[0].1 && !seen[0].2.contains("another client holds"), "a watch-only page claimed another client holds control even though its frame names no holder: {said}");
    assert_eq!(seen[0].2, "\"Watching.\"", "a watch-only page's composer says more than that it watches, which the take-control line beside it explains: {said}");
    assert!(seen[1].1 && seen[1].2 == "null", "the promotion frame did not restore the page's composer: {said}");
}

#[test]
fn a_read_only_attachment_never_lets_the_page_type_and_a_closed_frame_keeps_it_that_way() {
    let said = node_runs(&driver(
        "say('before')\n\
         held = noteFrame(held, { type: 'attached', session_id: 's', role: 'read_only', state: 'running' })\n\
         attached = true\n\
         say('attached-read-only')\n\
         held = noteFrame(held, { type: 'perm.request', session_id: 's', call_id: 'c1' })\n\
         say('permission-asked')\n\
         held = noteFrame(held, { type: 'closed', session_id: 's', state: 'done', reason: 'child ended' })\n\
         say('closed')\n",
    ));
    let seen = verdicts(&said);
    assert_eq!(seen.len(), 4, "{said}");
    for (label, can, why) in &seen {
        assert!(!can, "the page could type at {label}: {said}");
        if label == "attached-read-only" || label == "permission-asked" {
            assert_eq!(why, "\"Watching.\"", "{label} does not say the page only watches: {said}");
        }
    }
}

#[test]
fn control_an_interactive_attachment_can_type_until_the_session_closes_and_again_when_it_reattaches() {
    let said = node_runs(&driver(
        "held = noteFrame(held, { type: 'attached', session_id: 's', role: 'interactive', state: 'running' })\n\
         attached = true\n\
         say('interactive')\n\
         held = noteFrame(held, { type: 'closed', session_id: 's', state: 'detached', reason: 'no terminal was attached' })\n\
         say('detached')\n\
         held = noteFrame(held, { type: 'attached', session_id: 's', role: 'interactive', state: 'running' })\n\
         say('reattached')\n\
         held = noteFrame(held, { type: 'closed', session_id: 'other', state: 'done', reason: '' })\n\
         say('another-session-closed')\n\
         attached = false\n\
         say('stream-gone')\n",
    ));
    let seen = verdicts(&said);
    assert_eq!(seen.len(), 5, "{said}");
    let by = |label: &str| seen.iter().find(|(l, _, _)| l == label).unwrap_or_else(|| panic!("{label} missing: {said}"));
    assert!(by("interactive").1, "an interactive attachment cannot type: {said}");
    assert!(!by("detached").1 && by("detached").2.contains("no longer attached"), "{said}");
    assert!(by("reattached").1, "a page attached again after a detach still cannot type: {said}");
    assert!(by("another-session-closed").1, "a closed frame for another session took this one's composer: {said}");
    assert!(!by("stream-gone").1, "{said}");
}

#[test]
fn a_state_frame_that_says_the_session_died_closes_the_composer_even_when_no_closed_frame_follows() {
    let said = node_runs(&driver(
        "held = noteFrame(held, { type: 'attached', session_id: 's', role: 'interactive', state: 'running' })\n\
         attached = true\n\
         held = noteFrame(held, { type: 'state', session_id: 's', state: 'running' })\n\
         say('running')\n\
         held = noteFrame(held, { type: 'state', session_id: 's', state: 'waiting_permission' })\n\
         say('waiting-permission')\n\
         held = noteFrame(held, { type: 'state', session_id: 's', state: 'killed' })\n\
         say('killed')\n",
    ));
    let seen = verdicts(&said);
    assert_eq!(seen.len(), 3, "{said}");
    assert!(seen[0].1, "a running state frame took the composer: {said}");
    assert!(seen[1].1, "a waiting state frame took the composer: {said}");
    assert!(!seen[2].1, "a killed state frame with no closed frame after it left the composer live: {said}");
    let app = read(APP);
    assert!(
        app.contains("if (isTerminal(message)) {") && app.contains("if (!hearsItsQuestions(attachmentsRef.current[id])) return"),
        "App.tsx keeps showing a permission prompt for a session it was told is dead"
    );
}

#[test]
fn the_page_derives_what_it_can_do_from_the_frames_and_not_from_the_attach_call() {
    let app = read(APP);
    assert!(
        !app.contains("setDrivable(true)") && !app.contains("useState(true)"),
        "App.tsx sets drivable without an attachment frame declaring that the page may type"
    );
    assert!(
        app.contains("noteFrame(current, message)")
            && app.contains("message.type === 'attached' || isTerminal(message)"),
        "App.tsx does not note attached and closed frames, so the role the daemon gave this page is never read"
    );
    assert!(
        app.contains("canDrive(attached, attachment)") && app.contains("refused={notDrivable}"),
        "App.tsx does not derive drivable from the attachment, or does not tell the composer why it is dead"
    );
    let canvas = read(CANVAS);
    let ask_block = canvas
        .split("{ask === null ? null : (")
        .nth(1)
        .and_then(|tail| tail.split(")}").next())
        .expect("the permission prompt is rendered from `ask`");
    assert!(
        !ask_block.contains("drivable"),
        "the permission prompt is gated on drivable, so a read-only watcher cannot answer what it is watching for:\n{ask_block}"
    );
    let answer = canvas
        .split("function answerTheAsk(")
        .nth(1)
        .and_then(|tail| tail.split("\n  }\n").next())
        .expect("answerTheAsk is there");
    assert!(
        !answer.contains("drivable"),
        "answering a permission prompt is gated on drivable:\n{answer}"
    );
}

#[test]
fn a_session_that_ends_while_the_page_watches_it_says_it_ended_and_how() {
    let said = node_runs(&driver(
        "held = noteFrame(held, { type: 'attached', session_id: 's', role: 'interactive', state: 'running' })\n\
         attached = true\n\
         held = noteFrame(held, { type: 'state', session_id: 's', state: 'failed' })\n\
         say('failed')\n\
         held = noteFrame(held, { type: 'attached', session_id: 's', role: 'interactive', state: 'running' })\n\
         held = noteFrame(held, { type: 'closed', session_id: 's', state: 'killed', reason: 'stopped from the session list' })\n\
         say('killed')\n",
    ));
    let seen = verdicts(&said);
    assert_eq!(seen.len(), 2, "{said}");
    for (label, can, why) in &seen {
        assert!(!can, "the page could type into a session that ended at {label}: {said}");
        assert!(why.contains("has ended"), "a session that ended while the page watched it ({label}) disables the composer and says nothing about why: {said}");
    }
    assert!(seen[0].2.contains("failed") && seen[1].2.contains("stopped from the session list"), "the line does not say how the session ended: {said}");
}
