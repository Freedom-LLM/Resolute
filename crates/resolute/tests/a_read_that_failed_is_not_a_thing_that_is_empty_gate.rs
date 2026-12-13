#[path = "common/reads.rs"]
mod reads;
#[path = "common/processes.rs"]
mod processes;

const SOURCE: &str = "dashboard/src";

const SAID_WHEN_A_READ_FAILS: &[(&str, &str, &str)] = &[
    (
        "components/Canvas.tsx",
        "setReplayFailed(",
        "What this session did could not be read: ",
    ),
    (
        "components/NoteBrowser.tsx",
        "setSearchFailed(",
        "Only titles and folders were searched",
    ),
    (
        "components/AutomationEditor.tsx",
        "setChannelsFailed(",
        "Where a run can be sent could not be read: ",
    ),
];

const DISCARDS_WITH_A_REASON: &[(&str, &str, &str)] = &[
    (
        "components/SettingsConfigurations.tsx",
        ".catch(() => undefined)",
        "the card looks every two seconds for the chat a pairing code brought; one failed look is followed by the next, \
         and if they keep failing the card's expiry line ends the wait and Settings shows who is paired when it is read again",
    ),
    (
        "components/SettingsConfigurations.tsx",
        ".then(() => setCopied('Copied.'), () => setCopied('This browser cannot copy here. Select the line and copy it.'))",
        "a refused clipboard write is said in place: the line stays on the card to select and copy by hand",
    ),
    (
        "components/SettingsFields.ts",
        ".catch(() => null)",
        "a setting is read again only after the daemon refused writing it, to learn \
         whether it was kept anyway; when that read fails too, the refusal is already \
         shown and the value stays an unsaved change",
    ),
    (
        "deviceSecret.ts",
        ".catch(() => undefined)",
        "a prepared sign-in key that could not be removed before a fresh one is made is \
         replaced by the fresh one's put on the same name, and a put that fails falls \
         back to the site-storage road, which this browser's row under Settings, Devices names",
    ),
    (
        "deviceSecret.ts",
        ".then(() => undefined, () => undefined)",
        "the device's keys are forgotten after the daemon said it is not paired; a key \
         that could not be removed signs nothing the daemon takes, and the next pairing \
         replaces it",
    ),
    (
        "components/SessionStatus.tsx",
        ".catch(() => undefined)",
        "the session list is read only to explain a status the daemon refused; when \
         that read fails too, the refusal itself is what the line shows",
    ),
    (
        "daemon.ts",
        ".catch(() => undefined)",
        "a page handing its session token back is either going away, so there is \
         nobody left to tell, or asking for another one straight afterwards, which \
         reports its own refusal",
    ),
    (
        "App.tsx",
        ".then(fed, fed)",
        "a reopened stream tells the session view to read its history once the \
         re-attach settles either way; a refused re-attach is said by attach() \
         itself, beside the composer",
    ),
    (
        "submitOnce.ts",
        ".then(release, release)",
        "the latch lets go whether the work it wraps finished or failed, and the \
         control that started it says what went wrong",
    ),
    (
        "App.tsx",
        ".catch(() => undefined)",
        "a reminder sweep that fails keeps the reminders already on the page and \
         the next sweep asks again",
    ),
    (
        "components/Canvas.tsx",
        ".catch(() => undefined)",
        "whether to follow the latest turn falls back to following it, which is \
         what the setting defaults to",
    ),
    (
        "components/Rail.tsx",
        ".catch(() => undefined)",
        "the directory a new session starts in is typed by the operator, and a \
         default that cannot be read leaves the field for them to fill",
    ),
    (
        "components/SettingsProviders.tsx",
        ".catch(() => undefined)",
        "the send it wraps reports its own refusal and raises it again, so this \
         only keeps the raise from going unheard",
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
    reads::must_read(&repository_root().join(SOURCE).join(rel))
}

const SWALLOWS_A_REFUSAL: &[&str] = &[".catch(() =>", ".then("];

fn a_second_arm(line: &str) -> bool {
    let Some(inside) = line.strip_prefix(".then(") else {
        return false;
    };
    let mut depth = 0i32;
    for (at, ch) in inside.char_indices() {
        match ch {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                if depth == 0 {
                    return false;
                }
                depth -= 1;
            }
            ',' if depth == 0 => return !inside[at + 1..].trim_start().starts_with(')'),
            _ => {}
        }
    }
    false
}

fn unexplained_in(file: &str, source: &str) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    for shape in SWALLOWS_A_REFUSAL {
        let mut from = 0;
        while let Some(found) = source[from..].find(shape) {
            let at = from + found;
            from = at + shape.len();
            let end = source[at..]
                .find('\n')
                .map(|stop| at + stop)
                .unwrap_or(source.len());
            let line = source[at..end].trim().to_string();
            if *shape == ".then(" && !a_second_arm(&line) {
                continue;
            }
            let excused = DISCARDS_WITH_A_REASON
                .iter()
                .position(|(named, kept, _)| *named == file && line.starts_with(*kept));
            match excused {
                Some(index) => out.push((String::new(), index)),
                None => out.push((format!("{file}: {line}"), usize::MAX)),
            }
        }
    }
    out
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
    out
}

#[test]
fn a_read_the_daemon_refused_is_said_rather_than_shown_as_nothing() {
    for (file, kept, said) in SAID_WHEN_A_READ_FAILS {
        let source = read(file);
        assert!(
            source.contains(kept),
            "`{file}` keeps nothing when the read it displays is refused, so what \
             the daemon would not give reads as a thing that is not there"
        );
        assert!(
            source.contains(said),
            "`{file}` keeps that a read failed and does not say what failed"
        );
    }
    let canvas = read("components/Canvas.tsx");
    assert!(
        canvas.contains("{replayFailed}"),
        "what a page could not read about a session is kept and never put on screen"
    );
    let browser = read("components/NoteBrowser.tsx");
    assert!(
        browser.contains("{BODIES_WERE_NOT_SEARCHED + searchFailed}"),
        "a search the daemon refused is kept and never put on screen, so it reads \
         as a search that matched nothing"
    );
    let cleared = browser
        .split_once("if (needle.length === 0) {")
        .and_then(|(_, tail)| tail.split_once('}'))
        .map(|(body, _)| body.to_string())
        .expect("the browser does nothing special with an empty search box");
    assert!(
        cleared.contains("setSearchFailed(null)"),
        "clearing the search box leaves up what was said about a search that is no \
         longer running:\n{cleared}"
    );

    let editor = read("components/AutomationEditor.tsx");
    assert!(
        editor.contains("{channelsFailed}"),
        "where a run can be sent could not be read, and the editor offers an empty \
         list as though there were nowhere to send it"
    );
}

#[test]
fn a_failure_the_page_throws_away_has_a_reason_written_beside_it() {
    let mut matched = vec![0usize; DISCARDS_WITH_A_REASON.len()];
    let mut unexplained: Vec<String> = Vec::new();
    for (file, source) in pages() {
        for (named, index) in unexplained_in(&file, &source) {
            if index == usize::MAX {
                unexplained.push(named);
            } else {
                matched[index] += 1;
            }
        }
    }
    assert!(
        unexplained.is_empty(),
        "a page throws a failure away with no reason written beside it, so a read \
         the daemon refused is shown as a thing that is not there:\n  {}",
        unexplained.join("\n  ")
    );
    let idle: Vec<&str> = DISCARDS_WITH_A_REASON
        .iter()
        .zip(&matched)
        .filter(|(_, hits)| **hits == 0)
        .map(|((file, _, _), _)| *file)
        .collect();
    assert!(
        idle.is_empty(),
        "a reason is written for a discard that is no longer there, so the excuse \
         has outlived the thing it excused: {idle:?}"
    );
}

#[test]
fn control_a_discard_nobody_has_written_a_reason_for_is_seen() {
    let planted = unexplained_in(
        "components/Rail.tsx",
        "  void readThings().catch(() => nothing())\n",
    );
    assert_eq!(
        planted.len(),
        1,
        "the walk reads no discard at all out of a page that holds one"
    );
    assert_eq!(
        planted[0].1,
        usize::MAX,
        "the walk excuses a discard nobody has written a reason for, because it \
         matched a reason written for a different line in that file"
    );

    let excused = unexplained_in("daemon.ts", "  }).catch(() => undefined)\n");
    assert_eq!(
        excused.len(),
        1,
        "the walk reads no discard out of the page it has a reason for"
    );
    assert_ne!(
        excused[0].1,
        usize::MAX,
        "the walk refuses a discard the table gives a reason for"
    );
}

#[test]
fn control_a_refusal_swallowed_by_a_second_arm_is_seen_and_an_ordinary_step_is_not() {
    let planted = unexplained_in(
        "components/Rail.tsx",
        "  void readThings().then(keep, nothing)\n",
    );
    assert_eq!(
        planted.len(),
        1,
        "a page hands its refusal to a second arm and the walk reads no discard at \
         all, so every page can throw a refusal away in a shape nothing looks for"
    );
    assert_eq!(
        planted[0].1,
        usize::MAX,
        "the walk excuses a second arm nobody has written a reason for"
    );

    for ordinary in [
        "  void readThings().then((held) => keep(held))\n",
        "  void readThings().then(() => keep())\n",
        "  const out = held.then(keep)\n",
        "  void readThings().then((one, two) => keep(one, two))\n",
    ] {
        assert!(
            unexplained_in("components/Rail.tsx", ordinary).is_empty(),
            "the walk calls an ordinary step a swallowed refusal, so it reports \
             work nobody has to do: {ordinary}"
        );
    }

    let excused = unexplained_in("submitOnce.ts", "  void held.then(release, release)\n");
    assert_eq!(
        excused.len(),
        1,
        "the walk reads no second arm out of the file it has a reason for"
    );
    assert_ne!(
        excused[0].1,
        usize::MAX,
        "the walk refuses a second arm the table gives a reason for"
    );
}

#[test]
fn a_list_of_agents_that_is_not_whole_is_not_shown_as_complete() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("the repository root");
    let held = processes::Owned::adopt(
        std::process::Command::new("timeout")
            .args(["--kill-after=2", "120", "node", "dashboard/tests/agents-whole.cjs"])
            .current_dir(root)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the agents list harness starts"),
    );
    let output = held.output().expect("the agents list harness finishes");
    let said = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    assert!(output.status.success(), "{said}");
    assert_eq!(said.matches("PASS ").count(), 1, "the harness passed without saying what it measured: {said}");
    let asked: Vec<&str> = said.lines().filter_map(|line| line.strip_prefix("SENT ")).collect();
    assert!(!asked.is_empty(), "the page asked the daemon nothing: {said}");
    for line in asked {
        resolute::daemon::protocol::ClientMessage::parse(line).unwrap_or_else(|why| panic!("the page sent {line} and the daemon cannot read it: {why}"));
    }
}

const LISTS_READ_THROUGH_LIST_IN: &[(&str, &str)] = &[
    ("components/Plugins.tsx", "'plugins'"),
    ("components/Skills.tsx", "'skills'"),
    ("components/Skills.tsx", "'not_loaded'"),
    ("components/Projects.tsx", "'projects'"),
    ("components/Library.tsx", "'prompts'"),
    ("components/Automations.tsx", "'automations'"),
    ("components/Automations.tsx", "'runs'"),
    ("components/Notes.tsx", "'notes'"),
    ("components/Notes.tsx", "'folders'"),
    ("components/Schedule.tsx", "'occurrences'"),
    ("components/ChroniclePage.tsx", "'steps'"),
    ("components/SessionGrants.tsx", "'grants'"),
    ("components/Rail.tsx", "'sessions'"),
    ("components/ModelSelect.tsx", "'models'"),
    ("components/SettingsProviders.tsx", "'providers'"),
    ("components/SettingsModels.tsx", "'models'"),
    ("components/SettingsDevices.tsx", "field"),
    ("components/ModeSelect.tsx", "'installed'"),
    ("components/AutomationEditor.tsx", "'installed'"),
    ("components/AutomationEditor.tsx", "'deliveries'"),
    ("components/Canvas.tsx", "'events'"),
    ("components/ProjectPage.tsx", "'settings'"),
    ("components/SettingsFields.ts", "'settings'"),
    ("components/DeployMenu.tsx", "'targets'"),
    ("components/NoteBrowser.tsx", "'hits'"),
];

#[test]
fn a_reply_without_the_list_it_was_asked_for_is_said_and_not_drawn_as_an_empty_one() {
    let root = repository_root();
    assert!(root.join("dashboard/node_modules/typescript").is_dir(), "the page harness needs dashboard/node_modules; crates/resolute/ops/build-dashboard.sh installs it");
    let held = processes::Owned::adopt(
        std::process::Command::new("timeout")
            .args(["--kill-after=2", "300", "node", "dashboard/tests/missing-lists.cjs"])
            .current_dir(&root)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the missing lists harness starts"),
    );
    let result = held.output().expect("the missing lists harness finishes");
    let said = format!("{}{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
    assert!(result.status.success(), "{said}");
    assert!(said.contains("PASS missing: 18 pages"), "the harness passed without saying what it measured: {said}");
    println!("{said}");
    let mut defaulted = Vec::new();
    for (file, field) in LISTS_READ_THROUGH_LIST_IN {
        if !read(file).lines().any(|line| line.contains("listIn(") && line.contains(field)) {
            defaulted.push(format!("{file}: {field}"));
        }
    }
    assert!(
        defaulted.is_empty(),
        "a list the page asks the daemon for is read with an empty default again, so a reply without it is drawn as nothing there:\n  {}",
        defaulted.join("\n  ")
    );
}
