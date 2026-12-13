#[path = "common/reads.rs"]
mod reads;

const SOURCE: &str = "dashboard/src";
const DAEMON_TS: &str = "dashboard/src/daemon.ts";
const DASHBOARD_RS: &str = "crates/resolute/src/daemon/dashboard.rs";

const BOUNDED: &str = "withinTheBound(";
const THROUGH_THE_BOUND: &str = "answering(";

const FETCHES_WITHOUT_A_BOUND: &[(&str, &str)] = &[(
    "fetch('/api/bye'",
    "a page hands its session token back as it goes away, and a page that is going \
     away has nowhere to put a refusal and no time to wait for one",
)];

const CLAIMS_OF_ABSENCE: &[(&str, &str, Option<&str>, &str)] = &[
    (
        "components/SettingsAgents.tsx",
        "No agent is installed here. `resolute agent install <path>` adds one.",
        None,
        "a module constant; the page shows it only under `rows !== null && rows.length === 0`, once the daemon's agents reply has been read; until then it says it is reading them, and a failed read says so",
    ),
    (
        "components/SettingsConfigurations.tsx",
        "No chat is listed, so the daemon does not connect the bot until you pair your own chat. Press Connect your own chat on the bot card below, or add a chat or channel ID.",
        None,
        "a module constant; the page shows it only inside a list drawn under `listsRead`, once readLists has the daemon's settings reply for the key; until then it says it is reading the lists, and a failed read says so",
    ),
    (
        "components/SettingsConfigurations.tsx",
        "No person is listed, so group chats are blocked. Listed private chats still answer.",
        None,
        "a module constant; the page shows it only inside a list drawn under `listsRead`, once readLists has the daemon's settings reply for the key; until then it says it is reading the lists, and a failed read says so",
    ),
    (
        "components/Projects.tsx",
        "No permission was given for the old place, so there is nothing to grant again.",
        Some("movedTo.regrant === null"),
        "said only from the re-ask list a finished move's reply carries; a reply without that list says the permissions were not carried instead",
    ),
    (
        "components/Projects.tsx",
        "No checks defined",
        Some("if (board.unreadable !== null) return"),
        "said only from a project brief the daemon gave, when it reports no percentage and no partial count; a board that could not be read says so first",
    ),
    (
        "components/projectBoard.ts",
        "No checks defined",
        None,
        "worked out from the progress of a board the daemon gave; ProjectPage calls it only once it holds that board",
    ),
    (
        "components/ChroniclePage.tsx",
        "Nothing recorded yet.",
        Some("loaded && visible.length === 0"),
        "said only once chronicle.steps has answered (loaded) with no step; before it the page says it is reading the session, and a refused read is said above the ledger",
    ),
    (
        "components/ChroniclePage.tsx",
        "No step matches the filters.",
        Some("loaded && visible.length === 0"),
        "said only once chronicle.steps has answered and the steps it gave are all hidden by the operator's own filters",
    ),
    (
        "components/ChroniclePage.tsx",
        "No session is open, so there is no Chronicle to show.",
        None,
        "said when the left menu's Chronicle is chosen with no session on this page; it reads nothing from the daemon, so there is no unanswered read for it to stand in for",
    ),
    (
        "components/ChroniclePage.tsx",
        "No calls recorded",
        Some("if (!loaded) return 'Cost not read yet'"),
        "said only once chronicle.steps has answered (loaded) and none of the steps it gave is a billed model or auxiliary call; before it the heading says the cost is not read yet, and a turn's own line is drawn only from steps the daemon gave",
    ),
    (
        "components/RebelCard.tsx",
        "No helmet. No seatbelt. No brakes. No adult supervision.",
        None,
        "a line of the Rebel Mode warning's copy, not a claim about anything the daemon was asked for",
    ),
    (
        "components/SettingsModels.tsx",
        "None",
        Some("read === null ?"),
        "said in Default model only once the models reply is held and names no model sessions start on; before it the select says Loading",
    ),
    (
        "components/SettingsDevices.tsx",
        "No browser or phone is approved yet.",
        Some("approved !== null && approved.length === 0"),
        "said only once the device list the daemon gave is held and is empty; before it, the view says it is reading the approved devices",
    ),
    (
        "components/SettingsDevices.tsx",
        "None kept.",
        Some("row.lastAction === null"),
        "said only inside a row of the device list the daemon gave, when that row carries no last action",
    ),
    (
        "components/Canaries.tsx",
        "No sample yet.",
        Some("canary.lastSample === null"),
        "said only inside a canary the daemon listed, when that canary's record carries no sample; before the canaries reply the view says it is reading them",
    ),
    (
        "components/SettingsBackups.tsx",
        "No successful backup is recorded.",
        Some("historyKnown ?"),
        "said only after backup.status answers with the copy history it read; before that answer, or when the read fails, nothing about the last copy is shown",
    ),
    (
        "components/SettingsBackups.tsx",
        "No backup was made.",
        Some("result.snapshot === null"),
        "said only after backup.now replies with a null snapshot; a refused request takes the error branch and a missing snapshot is reported as an unknown outcome",
    ),
    (
        "components/SettingsUpdates.tsx",
        "No update mode chosen.",
        Some("if (failed !== null) return"),
        "said only from the daemon's own update status; a read that failed shows the daemon's words and one not yet answered says it is reading",
    ),
    (
        "components/Automations.tsx",
        "No automations yet.",
        Some("{failed ?? 'No automations yet.'}"),
        "what the daemon said about the read stands in place of the claim",
    ),
    (
        "components/Library.tsx",
        "No prompts yet.",
        Some("{failed !== null ? ("),
        "the read's own failure is shown instead",
    ),
    (
        "components/Library.tsx",
        "No prompts match that.",
        Some("{failed !== null ? ("),
        "the read's own failure is shown instead",
    ),
    (
        "components/NoteBrowser.tsx",
        "No notes yet.",
        Some("{listFailed !== null ? ("),
        "the list read's own failure is shown instead",
    ),
    (
        "components/NoteBrowser.tsx",
        "No notes match that.",
        Some("{listFailed !== null ? ("),
        "the list read's own failure is shown instead",
    ),
    (
        "components/Rail.tsx",
        "No sessions yet.",
        Some("{attachFailed !== null ? ("),
        "the failure of either read is shown instead",
    ),
    (
        "components/Rail.tsx",
        "No sessions match that.",
        Some("{attachFailed !== null ? ("),
        "the failure of either read is shown instead",
    ),
    (
        "components/Rail.tsx",
        "No readable sessions.",
        Some("{attachFailed !== null ? ("),
        "the failure of either read is shown instead, and the sessions that could not be read are named above it",
    ),
    (
        "components/NewProject.tsx",
        "None",
        None,
        "a template an operator can choose, not a list the daemon was asked for",
    ),
    (
        "components/projectBoard.ts",
        "Nothing on the board yet.",
        None,
        "worked out from the goals of a board the daemon gave; ProjectPage calls it only once it holds that board",
    ),
    (
        "components/ProjectPage.tsx",
        "No handoff written yet.",
        None,
        "drawn in the report from the board's briefing; the page renders a report only once it holds a board the daemon gave",
    ),
    (
        "components/ProjectPage.tsx",
        "No shift on record yet.",
        Some("if (board === null) {"),
        "drawn only from a board the daemon gave; until it gives one the page shows the read's own failure",
    ),
    (
        "components/ProjectPage.tsx",
        "No card has a check yet.",
        Some("if (board === null) {"),
        "drawn only from the progress of a board the daemon gave; until it gives one the page shows the read's own failure",
    ),
    (
        "components/ProjectPage.tsx",
        "No checks defined",
        Some("if (board === null) {"),
        "drawn only from the progress of a board the daemon gave, when it reports no percentage and no partial count; until it gives one the page shows the read's own failure",
    ),
    (
        "components/ProjectPage.tsx",
        "No finish estimate yet.",
        Some("if (board === null) {"),
        "drawn only from the pace of a board the daemon gave; until it gives one the page shows the read's own failure",
    ),
    (
        "components/projectBoard.ts",
        "No coordinator yet",
        None,
        "worked out from the coordinator field of a board the daemon gave; ProjectPage calls it only once it holds that board",
    ),
    (
        "components/DeployMenu.tsx",
        "No token is configured for ",
        None,
        "not a claim that a read came back empty: whether a destination has a token \
         is a field the daemon already answered with, and the sentence refuses the \
         send rather than describing an absence",
    ),
    (
        "components/AutomationEditor.tsx",
        "No color",
        None,
        "a choice an operator can make, not a list the daemon was asked for",
    ),
    (
        "components/PromptEditor.tsx",
        "No color",
        None,
        "a choice an operator can make, not a list the daemon was asked for",
    ),
    (
        "components/DayPanel.tsx",
        "No reminder",
        None,
        "a choice an operator can make, not a list the daemon was asked for",
    ),
    (
        "components/SettingsPanel.tsx",
        "No changes",
        None,
        "what the operator has typed against what is saved, which the page knows \
         without asking",
    ),
];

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

fn between(source: &str, opens: &str, closes: &str, what: &str) -> String {
    let at = source
        .find(opens)
        .unwrap_or_else(|| panic!("`{what}` carries no `{opens}`"));
    let tail = &source[at..];
    let stop = tail
        .find(closes)
        .unwrap_or_else(|| panic!("`{opens}` in `{what}` is never followed by `{closes}`"));
    tail[..stop].to_string()
}

fn pages() -> Vec<(String, String)> {
    let root = repository_root().join(SOURCE);
    let mut out = Vec::new();
    let mut walk = vec![root.clone()];
    while let Some(dir) = walk.pop() {
        let entries = std::fs::read_dir(&dir)
            .unwrap_or_else(|err| panic!("`{}` is not readable: {err}", dir.display()));
        for entry in entries {
            let path = entry
                .unwrap_or_else(|err| {
                    panic!("`{}` holds an unreadable entry: {err}", dir.display())
                })
                .path();
            if path.is_dir() {
                walk.push(path);
                continue;
            }
            let named = path.to_string_lossy().to_string();
            if named.ends_with(".tsx") || named.ends_with(".ts") {
                let shown = path
                    .strip_prefix(&root)
                    .map(|rest| rest.to_string_lossy().to_string())
                    .unwrap_or(named);
                out.push((shown, reads::must_read(&path)));
            }
        }
    }
    out.sort();
    out
}

fn a_quote_at(source: &str, at: usize) -> bool {
    let before = source[..at].chars().next_back();
    let after = source[at + 1..].chars().next();
    before != Some('\\') && !(before.is_some_and(char::is_alphabetic) && after.is_some_and(char::is_alphabetic))
}

fn the_next_quote(source: &str, from: usize) -> Option<usize> {
    source[from..].match_indices('\'').map(|(at, _)| from + at).find(|at| a_quote_at(source, *at))
}

fn claims_of_absence_in(source: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(found) = the_next_quote(source, from) {
        let opens = found + 1;
        let Some(closes) = the_next_quote(source, opens) else {
            break;
        };
        from = closes + 1;
        let held = &source[opens..closes];
        let head = held.split_whitespace().next().unwrap_or_default();
        if matches!(head, "No" | "Nothing" | "None")
            || head.starts_with("No,")
            || head.starts_with("None,")
        {
            out.push(held.to_string());
        }
    }
    out
}

fn milliseconds_of(source: &str, named: &str) -> u64 {
    let at = source
        .find(&format!("{named} = "))
        .unwrap_or_else(|| panic!("nothing in the page says what `{named}` is"));
    let tail = &source[at + named.len() + 3..];
    let digits: String = tail.chars().take_while(char::is_ascii_digit).collect();
    digits
        .parse()
        .unwrap_or_else(|_| panic!("`{named}` is not a number of milliseconds: {digits}"))
}

#[test]
fn every_request_the_page_makes_to_the_daemon_is_bounded_in_time() {
    let mut unbounded: Vec<String> = Vec::new();
    let mut excused = vec![0usize; FETCHES_WITHOUT_A_BOUND.len()];
    for (file, source) in pages() {
        let mut from = 0;
        while let Some(found) = source[from..].find("fetch(") {
            let at = from + found;
            from = at + "fetch(".len();
            let line_number = source[..at].matches('\n').count() + 1;
            if at >= 5 && &source[at - 5..at] == "void " {
                unbounded.push(format!(
                    "{file}:{line_number}: a request nobody waits for"
                ));
                continue;
            }
            let end = source[at..]
                .find('\n')
                .map(|stop| at + stop)
                .unwrap_or(source.len());
            let line = source[at..end].trim().to_string();
            match FETCHES_WITHOUT_A_BOUND
                .iter()
                .position(|(shape, _)| line.starts_with(*shape))
            {
                Some(index) => excused[index] += 1,
                None => {
                    let bounded = source[..at]
                        .rfind(BOUNDED)
                        .map(|bound| source[bound..at].matches('\n').count() <= 2)
                        .unwrap_or(false);
                    if !bounded {
                        unbounded.push(format!("{file}:{line_number}: {line}"));
                    }
                }
            }
        }
    }
    assert!(
        unbounded.is_empty(),
        "a page asks the daemon for something and will wait for ever, so a daemon \
         that takes a route and never answers leaves what is on screen reading as \
         what the daemon holds:\n  {}",
        unbounded.join("\n  ")
    );
    let idle: Vec<&str> = FETCHES_WITHOUT_A_BOUND
        .iter()
        .zip(&excused)
        .filter(|(_, hits)| **hits == 0)
        .map(|((shape, _), _)| *shape)
        .collect();
    assert!(
        idle.is_empty(),
        "a reason is written for a request that is no longer sent, so the excuse has \
         outlived the thing it excused: {idle:?}"
    );
}

#[test]
fn the_two_calls_the_page_makes_go_through_the_bound() {
    let source = read(DAEMON_TS);
    let asked = body_after(&source, "async function exchange(", DAEMON_TS);
    assert!(
        asked.contains(&format!("{THROUGH_THE_BOUND}'/api/hello'")),
        "trading the launch link for a session token is not bounded, so a daemon \
         that never answers leaves the page reading Connecting for ever:\n{asked}"
    );
    let put = body_after(&source, "async function put(", DAEMON_TS);
    assert!(
        put.contains(&format!("{THROUGH_THE_BOUND}'/api/call'")),
        "everything the page reads and writes goes through this one request and it \
         is not bounded:\n{put}"
    );
    let bound = body_after(&source, "async function answering(", DAEMON_TS);
    assert!(
        bound.contains(BOUNDED) && bound.contains("held.abort()"),
        "the bound on a request lets go of the waiting and leaves the request itself \
         open, so the socket and the browser's own limit on requests to one host are \
         both spent on an answer nobody is waiting for:\n{bound}"
    );
}

#[test]
fn the_stream_bounds_both_its_opening_and_its_silence() {
    let source = read(DAEMON_TS);
    let opened = source
        .split_once("fetch('/api/stream'")
        .map(|(head, _)| head.to_string())
        .expect("the page opens no stream");
    assert!(
        opened
            .rsplit_once(BOUNDED)
            .map(|(_, between)| between.matches('\n').count() <= 2)
            .unwrap_or(false),
        "how long a page waits for its stream to open is unbounded, so a daemon that \
         accepts the request and sends no header leaves the page waiting for ever"
    );
    let read_again = source
        .split_once("reader.read()")
        .map(|(head, _)| head.to_string())
        .expect("the page reads no stream");
    assert!(
        read_again.ends_with(&BOUNDED.to_string()),
        "a stream that goes silent is read for ever, so a half-open socket leaves the \
         page saying it is connected to a daemon it will never hear from again"
    );
    let silence = milliseconds_of(&source, "LONGEST_SILENCE_MS");
    let ping = read(DASHBOARD_RS);
    let ping_secs = ping
        .split_once("LOOK_FOR_THE_PAGE: Duration = Duration::from_secs(")
        .and_then(|(_, tail)| tail.split_once(')'))
        .map(|(digits, _)| digits.to_string())
        .expect("the daemon does not say how often it writes to a quiet stream");
    let ping_seconds: u64 = ping_secs
        .parse()
        .expect("the daemon's own interval is not a number of seconds");
    let ping_ms = ping_seconds * 1000;
    assert!(
        silence > ping_ms * 2,
        "the page calls a stream silent sooner than the daemon writes to it twice, so \
         a healthy quiet session is torn down and opened again on a timer: the page \
         waits {silence}ms and the daemon writes every {ping_ms}ms"
    );
}

#[test]
fn what_the_page_says_about_a_wait_is_the_length_it_actually_waited() {
    let source = read(DAEMON_TS);
    let said = body_after(&source, "export function tookTooLong(", DAEMON_TS);
    assert!(
        said.contains("Math.round(ms / 1000)"),
        "how long the page says it waited is typed out beside the number it waits, so \
         the two drift apart and the message states a wait nobody measured:\n{said}"
    );
    assert!(
        said.contains("not what it holds"),
        "the page says the daemon was slow and not that what is on screen is \
         therefore not the daemon's word:\n{said}"
    );
    let bound = body_after(&source, "function withinTheBound", DAEMON_TS);
    assert!(
        bound.contains("clearTimeout(timer)") && bound.contains(".finally("),
        "the bound leaves its timer running when the work it bounded finishes first, \
         so a page open for an hour holds a timer for every request it ever \
         made:\n{bound}"
    );
    assert!(
        bound.contains("stop()"),
        "the bound gives up waiting without stopping what it was waiting for:\n{bound}"
    );
}

#[test]
fn nothing_claims_a_list_is_empty_until_the_daemon_has_given_it() {
    let mut matched = vec![0usize; CLAIMS_OF_ABSENCE.len()];
    let mut unregistered: Vec<String> = Vec::new();
    for (file, source) in pages() {
        for claim in claims_of_absence_in(&source) {
            match CLAIMS_OF_ABSENCE
                .iter()
                .position(|(named, copy, _, _)| *named == file && *copy == claim)
            {
                Some(index) => matched[index] += 1,
                None => unregistered.push(format!("{file}: {claim:?}")),
            }
        }
    }
    assert!(
        unregistered.is_empty(),
        "a page tells the operator there is nothing there and nothing says whether it \
         asked the daemon first, so a read the daemon never answered reads as a thing \
         that is not there:\n  {}",
        unregistered.join("\n  ")
    );
    let idle: Vec<&str> = CLAIMS_OF_ABSENCE
        .iter()
        .zip(&matched)
        .filter(|(_, hits)| **hits == 0)
        .map(|((_, copy, _, _), _)| *copy)
        .collect();
    assert!(
        idle.is_empty(),
        "a reason is written for a claim that is no longer made, so the excuse has \
         outlived the thing it excused: {idle:?}"
    );

    for (file, copy, guard, why) in CLAIMS_OF_ABSENCE {
        assert!(!why.is_empty(), "`{copy}` in `{file}` carries no reason");
        let Some(guard) = guard else { continue };
        let source = read(&format!("{SOURCE}/{file}"));
        let at_guard = source.find(guard).unwrap_or_else(|| {
            panic!("`{file}` no longer asks whether the read failed before it says `{copy}`")
        });
        let at_copy = source
            .find(copy)
            .unwrap_or_else(|| panic!("`{file}` no longer says `{copy}`"));
        assert!(
            at_guard <= at_copy,
            "`{file}` tells the operator `{copy}` before it asks whether the read \
             failed, so a refused or unanswered read is shown as a thing that is not \
             there"
        );
    }
}

#[test]
fn a_browser_given_no_list_shows_neither_a_count_nor_an_emptiness() {
    let notes = read(&format!("{SOURCE}/components/Notes.tsx"));
    assert!(
        notes.contains("setListFailed(err instanceof Error ? err.message : String(err))"),
        "nothing keeps what happened to the read that fills the note list, so the \
         browser cannot tell an empty disk from a daemon that did not answer"
    );
    assert!(
        notes.contains("listFailed={listFailed}"),
        "what happened to the list read is kept and never handed to the surface that \
         displays the list"
    );
    let browser = read(&format!("{SOURCE}/components/NoteBrowser.tsx"));
    let counted = between(
        &browser,
        "<p className=\"browser__count\">",
        "</p>",
        "NoteBrowser",
    );
    assert!(
        counted.contains("listFailed === null"),
        "the browser counts a list the daemon never gave it, so nought of nought \
         notes reads as the truth about what is on disk:\n{counted}"
    );
    assert!(
        browser.contains("<span className=\"chip__count\">{notes.length}</span>"),
        "the folder chip no longer carries a count at all, so the assertion below \
         about hiding it cannot fire"
    );
    let chips = between(
        &browser,
        "<div className=\"browser__chips\">",
        "<div className=\"browser__sorts\">",
        "NoteBrowser",
    );
    assert_eq!(
        chips.matches("listFailed === null").count(),
        2,
        "a folder chip shows how many notes are in it when the list was never read, \
         so the operator is given a number the daemon did not supply:\n{chips}"
    );
}

#[test]
fn control_a_walk_over_a_page_with_no_claim_and_no_bound_finds_nothing() {
    assert!(
        claims_of_absence_in("const said = 'Nobody is here yet.'\n").is_empty(),
        "the walk reads a claim of absence out of a word that merely starts with the \
         same letters"
    );
    assert_eq!(
        claims_of_absence_in("const said = 'No prompts match that.'\n"),
        vec!["No prompts match that.".to_string()],
        "the walk reads no claim of absence out of a page that makes one"
    );
    assert_eq!(
        claims_of_absence_in("const said = 'This session has ended; nothing can be sent.'\n"),
        Vec::<String>::new(),
        "the walk calls a statement about a session a claim about a list"
    );
    assert_eq!(
        milliseconds_of("const LONGEST_SILENCE_MS = 60000\n", "LONGEST_SILENCE_MS"),
        60000,
        "the walk cannot read a bound the page writes down"
    );
}
