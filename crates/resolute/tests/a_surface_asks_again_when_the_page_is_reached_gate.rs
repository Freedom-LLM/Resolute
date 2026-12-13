#[path = "common/reads.rs"]
mod reads;

const SOURCE: &str = "dashboard/src";
const DAEMON_TS: &str = "dashboard/src/daemon.ts";
const APP: &str = "dashboard/src/App.tsx";
const REACHABLE: &str = "dashboard/src/reachable.ts";

const COUNTER: &str = "reached";

const TALKS_TO_THE_DAEMON: &[&str] = &["call", "reply", "ok", "store"];

const WRITES_TO_THE_DAEMON: &[&str] = &["ok", "writeSettings", "writeSecrets"];

const READS_THAT_NEED_NO_SECOND_ASK: &[(&str, &str, &str)] = &[(
    "components/Canvas.tsx",
    "reply({ type: 'session.events', session_id: session })",
    "the session history is asked again on `reattached`, not on the reached counter: \
     App raises it on every reopened stream once the re-attach settles (at once when \
     the attachment was kept), so the history is read again whenever the daemon is \
     reached, and only after the live feed is back, or an event between the two is \
     in neither",
)];

const CLEARS_WHAT_IT_KEPT: &[(&str, &str, &str)] = &[
    ("App.tsx", "store('schedule', 'notices')", "setReminders("),
    (
        "components/AutomationEditor.tsx",
        "reply({ type: 'modes', session_id: '' })",
        "setModesRefused(null)",
    ),
    (
        "components/AutomationEditor.tsx",
        "store('automations', 'deliveries')",
        "setChannelsFailed(null)",
    ),
    (
        "components/Canvas.tsx",
        "reply({ type: 'session.events', session_id: session })",
        "setReplayFailed(null)",
    ),
    (
        "components/DeployMenu.tsx",
        "reply({ type: 'deploy.targets' })",
        "setCouldNotAsk('')",
    ),
    (
        "components/ModelSelect.tsx",
        "reply({ type: 'models' })",
        "setSaid('')",
    ),
    (
        "components/NoteBrowser.tsx",
        "store('notes', 'search'",
        "setSearchFailed(null)",
    ),
    (
        "components/Plugins.tsx",
        "reply({ type: 'plugins' })",
        "setFailed(null)",
    ),
    (
        "components/Skills.tsx",
        "reply({ type: 'skills' })",
        "setFailed(null)",
    ),
    (
        "components/Projects.tsx",
        "reply({ type: 'projects' })",
        "setFailed(null)",
    ),
    (
        "components/SettingsModels.tsx",
        "reply({ type: 'models' })",
        "setReadSaid('')",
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

struct Watched {
    body: String,
    deps: String,
    line: usize,
}

fn calls(body: &str, name: &str) -> bool {
    let needle = format!("{name}(");
    let mut from = 0;
    while let Some(found) = body[from..].find(&needle) {
        let at = from + found;
        from = at + needle.len();
        let before = body[..at].chars().next_back();
        if !matches!(before, Some(ch) if ch.is_alphanumeric() || ch == '_' || ch == '.') {
            return true;
        }
    }
    false
}

fn a_block_from(source: &str, at: usize) -> String {
    let tail = &source[at..];
    let opens = match tail.find('{') {
        Some(opens) => opens,
        None => return tail.to_string(),
    };
    let mut depth = 0i32;
    for (index, ch) in tail[opens..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return tail[..=opens + index].to_string();
                }
            }
            _ => {}
        }
    }
    tail.to_string()
}

fn everything_that_talks_to_the_daemon() -> Vec<String> {
    let held = pages();
    let mut named: Vec<String> = TALKS_TO_THE_DAEMON.iter().map(|s| s.to_string()).collect();
    for _ in 0..8 {
        let before = named.len();
        for (_, source) in &held {
            let mut from = 0;
            while let Some(found) = source[from..].find("export ") {
                let at = from + found;
                from = at + "export ".len();
                let head = &source[at..(at + 120).min(source.len())];
                let Some(rest) = head
                    .strip_prefix("export async function ")
                    .or_else(|| head.strip_prefix("export function "))
                else {
                    continue;
                };
                let name: String = rest
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                if name.is_empty() || named.contains(&name) {
                    continue;
                }
                let body = a_block_from(source, at);
                if named.iter().any(|held| calls(&body, held)) {
                    named.push(name);
                }
            }
        }
        if named.len() == before {
            break;
        }
    }
    named.sort();
    named
}

fn what_the_effect_watches(after: &str) -> String {
    let mut depth = 1i32;
    let mut ends = after.len();
    for (index, ch) in after.char_indices() {
        match ch {
            '(' | '[' => depth += 1,
            ']' => depth -= 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    ends = index;
                    break;
                }
            }
            _ => {}
        }
    }
    let held = &after[..ends];
    held.find('[')
        .zip(held.rfind(']'))
        .filter(|(opens, closes)| opens < closes)
        .map(|(opens, closes)| held[opens..=closes].to_string())
        .unwrap_or_default()
}

fn watched_reads_in(source: &str) -> Vec<Watched> {
    watched_reads_with(source, TALKS_TO_THE_DAEMON.iter().map(|s| s.to_string()).collect())
}

fn watched_reads_with(source: &str, reaching: Vec<String>) -> Vec<Watched> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(found) = source[from..].find("useEffect(() => {") {
        let at = from + found;
        let opens = at + "useEffect(() => ".len();
        from = opens + 1;
        let tail = &source[opens..];
        let mut depth = 0i32;
        let mut closes = None;
        for (index, ch) in tail.char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        closes = Some(opens + index + 1);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(closes) = closes else { continue };
        let body = source[opens..closes].to_string();
        if !reaching.iter().any(|name| calls(&body, name)) {
            continue;
        }
        let deps = what_the_effect_watches(&source[closes..]);
        out.push(Watched {
            body,
            deps,
            line: source[..at].matches('\n').count() + 1,
        });
    }
    out
}

#[test]
fn a_read_that_ran_while_the_daemon_was_unreachable_is_asked_again_when_it_is_reached() {
    let reaching = everything_that_talks_to_the_daemon();
    assert!(
        reaching.len() > TALKS_TO_THE_DAEMON.len(),
        "the walk found nothing that wraps the daemon transport, so a read made \
         through a wrapper is invisible to it: {reaching:?}"
    );
    let mut without: Vec<String> = Vec::new();
    let mut excused = vec![0usize; READS_THAT_NEED_NO_SECOND_ASK.len()];
    for (file, source) in pages() {
        for watched in watched_reads_with(&source, reaching.clone()) {
            match READS_THAT_NEED_NO_SECOND_ASK
                .iter()
                .position(|(named, held, _)| *named == file && watched.body.contains(*held))
            {
                Some(index) => {
                    excused[index] += 1;
                    if file == "components/Canvas.tsx" && !watched.deps.contains("reattached") {
                        without.push(format!(
                            "{file}:{} reads the session history on neither the reached counter \
                             nor `reattached`: {}",
                            watched.line, watched.deps
                        ));
                    }
                }
                None => {
                    if WRITES_TO_THE_DAEMON
                        .iter()
                        .any(|name| calls(&watched.body, name))
                    {
                        without.push(format!(
                            "{file}:{} writes to the daemon from an effect and nobody \
                             has written down whether asking again would write again",
                            watched.line
                        ));
                        continue;
                    }
                    if !watched.deps.contains(COUNTER) {
                        without.push(format!("{file}:{} {}", watched.line, watched.deps));
                    }
                }
            }
        }
    }
    assert!(
        without.is_empty(),
        "a surface asks the daemon for something once and never again, so a page that \
         opened while the daemon was refusing shows what it could not read for as long \
         as it stays open, even after the daemon answers:\n  {}",
        without.join("\n  ")
    );
    let idle: Vec<&str> = READS_THAT_NEED_NO_SECOND_ASK
        .iter()
        .zip(&excused)
        .filter(|(_, hits)| **hits == 0)
        .map(|((_, held, _), _)| *held)
        .collect();
    assert!(
        idle.is_empty(),
        "a reason is written for a read that is no longer made, so the excuse has \
         outlived the thing it excused: {idle:?}"
    );
    for (file, held, why) in READS_THAT_NEED_NO_SECOND_ASK {
        assert!(
            why.split_whitespace().count() >= 8,
            "`{held}` in `{file}` is excused by something too short to be a reason: \
             {why:?}"
        );
    }
}

#[test]
fn what_counts_as_reaching_the_daemon_is_the_stream_opening() {
    let app = read(APP);
    let opened = body_after(&app, "onOpen: () => {", APP);
    assert!(
        opened.contains("reachedTheDaemon()"),
        "nothing counts the times the page has reached the daemon, so no surface can \
         tell that it is worth asking again:\n{opened}"
    );
    let counter = read(REACHABLE);
    let bumped = body_after(&counter, "export function reachedTheDaemon(", REACHABLE);
    assert!(
        bumped.contains("reached += 1"),
        "reaching the daemon does not move the count, so every surface reads the same \
         number for ever:\n{bumped}"
    );
    assert!(
        bumped.contains("for (const watcher of [...watchers]) watcher(reached)"),
        "the count moves and nothing is told, so a surface only finds out if it \
         re-renders for some other reason:\n{bumped}"
    );
    let held = body_after(&counter, "export function useTimesReached(", REACHABLE);
    assert!(
        held.contains("watchers.delete(setTimes)"),
        "a surface that goes away stays subscribed, so the count reaches a page that \
         is no longer there:\n{held}"
    );
    assert!(
        held.contains("setTimes(timesReached())"),
        "a surface that appears after the page reached the daemon reads the count from \
         before it, so its first read is never asked again:\n{held}"
    );
}

#[test]
fn a_read_that_answers_clears_what_the_last_one_left_behind() {
    for (file, held, cleared) in CLEARS_WHAT_IT_KEPT {
        let source = read(&format!("{SOURCE}/{file}"));
        let watched = watched_reads_in(&source);
        let found = watched
            .iter()
            .find(|one| one.body.contains(held))
            .unwrap_or_else(|| panic!("`{file}` no longer reads `{held}`"));
        assert!(
            found.body.contains(cleared),
            "`{file}` asks the daemon again and keeps what it said about the read that \
             failed, so a surface that has answered still shows why it could not: \
             `{held}` does not carry `{cleared}`"
        );
    }
}

#[test]
fn a_refusal_that_clears_on_its_own_is_asked_again_and_one_that_never_will_is_not() {
    let daemon = read(DAEMON_TS);
    let held = body_after(&daemon, "export class DaemonError extends Error {", DAEMON_TS);
    assert!(
        held.contains("readonly again: boolean"),
        "a refusal carries no word on whether asking again could work, so the page \
         decides from the prose:\n{held}"
    );
    let asked = body_after(&daemon, "async function exchange(", DAEMON_TS);
    assert!(
        asked.contains("(body as { again?: unknown }).again === true"),
        "the page decides whether to ask again without reading what the daemon said \
         about it:\n{asked}"
    );
    let app = read(APP);
    assert!(
        app.contains("if (err instanceof DaemonError && !err.again) giveUp(why)"),
        "a page stops trying on a refusal the daemon will stop making, so a page that \
         opened a moment too early stays broken until somebody reloads it"
    );
    let authorized = body_after(&daemon, "export function authorize(", DAEMON_TS);
    assert!(
        authorized.contains("asking()"),
        "asking for a session token goes straight to the exchange, so a refusal is \
         kept and handed to every caller after it:\n{authorized}"
    );
    let asking = body_after(&daemon, "function asking(", DAEMON_TS);
    assert!(
        asking.contains("if (exchanging === mine) exchanging = null"),
        "a page that was refused a session token keeps the refusal, so every later \
         attempt is answered from it and the page never asks again:\n{asking}"
    );
}

#[test]
fn control_the_walk_sees_a_read_made_through_a_wrapper_and_not_a_name_inside_a_word() {
    let reaching = everything_that_talks_to_the_daemon();
    for wrapper in ["readSettings", "writeSettings", "readRows"] {
        assert!(
            reaching.iter().any(|held| held == wrapper),
            "the walk cannot see a read made through `{wrapper}`, so every effect that \
             goes through it is invisible: {reaching:?}"
        );
    }
    let planted = watched_reads_with(
        "  useEffect(() => {\n    void readSettings(['a'])\n  }, [])\n",
        reaching.clone(),
    );
    assert_eq!(
        planted.len(),
        1,
        "the walk reads no effect out of one that goes through a wrapper"
    );
    assert!(
        !calls("  const held = unlook(x)\n", "ok"),
        "the walk finds a call to the daemon inside an unrelated word"
    );
    assert!(
        !calls("  const held = held.store(x)\n", "store"),
        "the walk finds a call to the transport in a method of the same name"
    );
    assert!(
        calls("  void store('notes', 'list')\n", "store"),
        "the walk cannot see a call it is pointed at"
    );
}

#[test]
fn control_a_walk_over_an_effect_reads_its_body_and_its_dependencies() {
    let planted = watched_reads_in(
        "  useEffect(() => {\n    void reply({ type: 'plugins' })\n  }, [reached])\n",
    );
    assert_eq!(planted.len(), 1, "the walk reads no effect at all");
    assert_eq!(planted[0].deps, "[reached]", "the walk misreads what an effect watches");

    let quiet = watched_reads_in("  useEffect(() => {\n    setOpen(false)\n  }, [])\n");
    assert!(
        quiet.is_empty(),
        "the walk calls an effect that asks the daemon for nothing a read"
    );

    let nested = watched_reads_in(
        "  useEffect(() => {\n    if (a) {\n      void store('notes', 'list')\n    }\n  }, [term])\n",
    );
    assert_eq!(
        what_the_effect_watches("  })\n\n  const held = rows[reached]\n"),
        "",
        "the walk scavenges an effect's dependencies out of code that follows it, so \
         an effect with no dependencies at all reads as one that watches whatever is \
         written below"
    );
    assert_eq!(
        what_the_effect_watches(", [term, reached])\n  const held = rows[0]\n"),
        "[term, reached]",
        "the walk cannot read the dependencies it is pointed at"
    );
    assert_eq!(
        what_the_effect_watches(", [rows[0], reached])\n"),
        "[rows[0], reached]",
        "the walk loses dependencies that index into something"
    );
    assert_eq!(
        nested.len(),
        1,
        "the walk loses an effect whose read sits inside another block"
    );
    assert_eq!(
        nested[0].deps, "[term]",
        "the walk reads the dependencies of the wrong block: {}",
        nested[0].deps
    );
}
