#[path = "common/reads.rs"]
mod reads;

const CANVAS: &str = "dashboard/src/components/Canvas.tsx";
const ATTACHMENT: &str = "dashboard/src/attachment.ts";
const STEPS: &str = "crates/resolute/src/chronicle/steps.rs";
const REGISTRY: &str = "crates/resolute/src/daemon/registry.rs";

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

fn quoted_after(source: &str, opener: &str, what: &str) -> String {
    let at = source.find(opener).unwrap_or_else(|| panic!("{what} no longer holds `{opener}`, so the words the page matches cannot be checked"));
    let rest = &source[at + opener.len()..];
    let quote = rest.chars().next().unwrap_or_else(|| panic!("`{opener}` in {what} ends the file"));
    assert!(matches!(quote, '\'' | '"'), "`{opener}` in {what} is not followed by a quoted string: {}", &rest[..rest.len().min(60)]);
    let body = &rest[1..];
    let end = body.find(quote).unwrap_or_else(|| panic!("the string after `{opener}` in {what} never closes"));
    body[..end].to_string()
}

fn page_case(name: &str) {
    let output = std::process::Command::new("timeout")
        .args(["--kill-after=2", "60", "node", "dashboard/tests/observed-state.cjs", name])
        .current_dir(repository_root())
        .output()
        .expect("the page behavior harness starts");
    let said = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    assert!(output.status.success(), "{said}");
    assert!(said.contains(&format!("PASS {name}:")), "the harness passed without saying what it measured: {said}");
}

#[test]
fn the_words_the_page_reads_a_vanished_project_folder_by_are_in_the_daemons_refusal() {
    let canvas = read(CANVAS);
    let matched = quoted_after(&canvas, "const A_FOLDER_THAT_IS_GONE = ", CANVAS);
    assert!(matched.len() > 8, "the control failed: the page matches almost nothing: {matched:?}");
    assert!(canvas.contains("failed.includes(A_FOLDER_THAT_IS_GONE)"), "the control failed: the page no longer reads a failed replay by these words, so this row checks nothing");
    let steps = read(STEPS);
    let refusing: Vec<&str> = steps.lines().filter(|line| line.contains(&matched)).collect();
    assert!(
        !refusing.is_empty(),
        "the page tells a vanished project folder apart from an unreadable log by the words {matched:?}, and {STEPS} no longer says them, so the page now says the log could not be read when the folder is gone"
    );
    assert!(
        refusing.iter().any(|line| line.contains("Refusal::")),
        "{STEPS} says {matched:?} only outside a refusal, so the words the page matches are not the ones the daemon refuses with: {refusing:?}"
    );
}

#[test]
fn the_words_the_page_reads_an_ended_session_by_are_every_one_the_daemon_refuses_with() {
    let attachment = read(ATTACHMENT);
    let matched = quoted_after(&attachment, "export const THE_DAEMON_SAYS_A_SESSION_HAS_ENDED = ", ATTACHMENT);
    assert!(attachment.contains("said.startsWith('Session ') && said.endsWith(THE_DAEMON_SAYS_A_SESSION_HAS_ENDED)"), "the control failed: the page no longer reads the daemon's ended refusal by these words, so this row checks nothing");
    let registry = read(REGISTRY);
    let refusals: Vec<&str> = registry.lines().filter(|line| line.contains("has ended.") && line.contains("Session {")).collect();
    assert!(!refusals.is_empty(), "the control failed: {REGISTRY} refuses no ended session by name, so this row checks nothing");
    let drifted: Vec<&&str> = refusals
        .iter()
        .filter(|line| {
            let Some((_, after)) = line.split_once("Session {") else { return true };
            let Some((_, tail)) = after.split_once('}') else { return true };
            !tail.starts_with(&matched)
        })
        .collect();
    assert!(
        drifted.is_empty(),
        "the page tells an ended session apart by {matched:?} after `Session <id>`, and {REGISTRY} refuses an ended session in other words, so the page shows that refusal as a failure with a terminal command: {drifted:#?}"
    );
}

#[test]
fn a_session_the_daemon_says_has_ended_is_drawn_ended_without_a_terminal_command() {
    page_case("endedattach");
}

#[test]
fn the_splash_folds_the_replay_gaps_and_a_failed_grants_read_into_its_placeholder() {
    page_case("splashnotes");
}
