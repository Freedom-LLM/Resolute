#[path = "common/reads.rs"]
mod reads;

#[path = "common/source.rs"]
mod source;

#[path = "common/call_text.rs"]
mod call_text;

use resolute::storage::perms::Policy;
use resolute::storage::stores::{ALL, Roots, Store};

fn repository_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate sits two directories below the repository root")
        .to_path_buf()
}

fn front_end(named: &str) -> String {
    reads::must_read(&repository_root().join("dashboard/src").join(named))
}

fn a_home(tag: &str) -> resolute::storage::Layout {
    let dir = resolute::storage::scratch::root().join(format!(
        "overlay-store-{tag}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a home");
    resolute::storage::Layout::at(dir)
}

fn store_calls(source: &str) -> Vec<(String, String)> {
    let calls = regex::Regex::new(r"\bstore\s*\(").unwrap();
    let literal = regex::Regex::new(r#"^\s*(?:'([^'\\]*)'|"([^"\\]*)")"#).unwrap();
    let mut out = Vec::new();
    for call in calls.find_iter(source) {
        let tail = &source[call.end()..];
        let Some(which) = literal.captures(tail) else {
            out.push(("<nonliteral store>".into(), "<nonliteral action>".into()));
            continue;
        };
        let name = which.get(1).or_else(|| which.get(2)).unwrap().as_str().to_string();
        let tail = tail[which.get(0).unwrap().end()..].trim_start();
        let action = tail.strip_prefix(',').and_then(|tail| literal.captures(tail))
            .and_then(|capture| capture.get(1).or_else(|| capture.get(2)).map(|value| value.as_str().to_string()))
            .unwrap_or_else(|| "<nonliteral action>".into());
        out.push((name, action));
    }
    out
}

const OVERLAYS: &[(&str, &str)] = &[
    ("components/Library.tsx", "prompts"),
    ("components/Notes.tsx", "notes"),
    ("components/Automations.tsx", "automations"),
    ("components/AutomationEditor.tsx", "automations"),
    ("components/Schedule.tsx", "schedule"),
];

#[test]
fn every_action_an_overlay_asks_for_is_an_action_its_store_performs() {
    let mut asked = 0;
    for (file, expected) in OVERLAYS {
        let source = front_end(file);
        let calls = store_calls(&source);
        assert!(
            !calls.is_empty(),
            "{file} makes no call to a store, so the surface it draws holds nothing \
             the daemon knows about"
        );
        for (which, action) in calls {
            assert_eq!(
                which, *expected,
                "{file} reaches the `{which}` store, and the overlay it draws is the \
                 {expected} one"
            );
            let store = Store::parse(&which)
                .unwrap_or_else(|| panic!("{file} names `{which}`, which is not a store"));
            assert!(
                resolute::daemon::stores::actions(store).contains(&action.as_str()),
                "{file} asks the {which} store for `{action}`, which it does not do. \
                 It does {:?}",
                resolute::daemon::stores::actions(store)
            );
            asked += 1;
        }
    }
    assert!(
        asked >= 15,
        "the walk read {asked} store calls across five overlays, which cannot be right"
    );
}

#[test]
fn every_store_has_an_overlay_that_opens_on_it() {
    for store in ALL {
        let named = store.key();
        let opened = OVERLAYS
            .iter()
            .any(|(file, which)| *which == named && front_end(file).contains("store('"));
        assert!(
            opened,
            "the {named} store has no surface that reads it, so whatever is put in it \
             at install is invisible to the operator it was put there for"
        );
    }
}

#[test]
fn the_schedule_a_picker_offers_is_composed_by_the_daemon() {
    let helpers = front_end("components/schedule.ts");
    for decided in ["cronFor", "nextRuns", "export function describe"] {
        assert!(
            !helpers.contains(decided),
            "the front end works out `{decided}` for itself, so the schedule an \
             operator is shown and the schedule the daemon fires on are two different \
             answers to one question"
        );
    }

    let editor = front_end("components/AutomationEditor.tsx");
    assert!(
        editor.contains("'schedule.compose'"),
        "the editor shows a schedule nobody computed"
    );
    assert!(
        resolute::daemon::stores::actions(Store::Automations).contains(&"schedule.compose"),
        "the automations store does not compose a schedule, so the editor's request \
         answers with a refusal"
    );
}

#[test]
fn a_frequency_a_picker_offers_is_a_frequency_the_daemon_composes() {
    use resolute::storage::cronreading::{EVERY, Every, compose};

    let helpers = front_end("components/schedule.ts");
    let mut offered = Vec::new();
    let mut rest = helpers.as_str();
    while let Some(at) = rest.find("{ id: '") {
        let tail = &rest[at + "{ id: '".len()..];
        let Some(end) = tail.find('\'') else { break };
        offered.push(tail[..end].to_string());
        rest = &tail[end..];
    }
    assert!(
        !offered.is_empty(),
        "the picker offers no frequency at all, so this measures nothing"
    );
    for named in &offered {
        let every = Every::parse(named).unwrap_or_else(|| {
            panic!(
                "the picker offers `{named}` and the daemon composes no such \
                 frequency, so choosing it is refused. It composes {:?}",
                EVERY.iter().map(|e| e.as_str()).collect::<Vec<_>>()
            )
        });
        let cron = compose(every, 7, 30, 1, 1)
            .unwrap_or_else(|| panic!("`{named}` composes no schedule at 07:30"));
        assert!(
            !resolute::storage::cronreading::next_fires_in(&cron, 0, 1, &jiff::tz::TimeZone::UTC).is_empty(),
            "`{named}` composes `{cron}`, which never fires"
        );
    }
    assert_eq!(
        offered.len(),
        EVERY.len(),
        "the picker offers {} frequencies and the daemon composes {}, so one of them \
         is unreachable: {offered:?}",
        offered.len(),
        EVERY.len()
    );
}

#[test]
fn a_field_an_overlay_writes_is_a_field_its_store_keeps() {
    let layout = a_home("fields");
    let roots = Roots::under_home(&layout);
    roots.ensure().expect("the store directories");

    let call = |store: Store, action: &str, args: serde_json::Value| {
        let map = args.as_object().cloned().unwrap_or_default();
        resolute::daemon::stores::dispatch(
            &roots,
            Policy::default(),
            &resolute::daemon::stores::Call {
                store,
                action,
                args: &map,
            },
        )
    };

    let made = call(
        Store::Automations,
        "create",
        serde_json::json!({
            "name": "Probe", "description": "d", "icon": "timer", "color": "#2A5480",
            "enabled": false, "cron": "0 7 * * *", "instructions": "i",
            "delivery": "dashboard", "destination": "", "mode": "Deep Reasoning",
        }),
    )
    .expect("an automation is created");
    let id = made["id"].as_i64().expect("an id");
    let read = call(Store::Automations, "get", serde_json::json!({ "id": id }))
        .expect("the automation reads back");
    assert_eq!(
        read["mode"], "Deep Reasoning",
        "an automation is saved with a mode and reads back without one, so the mode \
         an operator chose is dropped between the screen and the run: {read}"
    );

    let made = call(
        Store::Schedule,
        "create",
        serde_json::json!({
            "title": "Probe", "location": "Main floor", "notes": "n",
            "color": "#2E6B63", "starts_at": 1_700_000_000i64, "duration_secs": 3600,
        }),
    )
    .expect("an event is created");
    let id = made["id"].as_i64().expect("an id");
    let read = call(Store::Schedule, "get", serde_json::json!({ "id": id }))
        .expect("the event reads back");
    assert_eq!(
        read["location"], "Main floor",
        "an event is saved with a location and reads back without one: {read}"
    );
}

#[test]
fn a_store_missing_a_required_column_is_refused_without_changing_its_rows() {
    let layout = a_home("missing-column");
    let roots = Roots::under_home(&layout);
    roots.ensure().expect("the store directories");

    let path = roots
        .get(Store::Schedule)
        .join(resolute::storage::stores::SCHEDULE_FILE);
    {
        let store = resolute::storage::schedule::Schedule::at(
            roots.get(Store::Schedule),
            Policy::default(),
        )
        .expect("the calendar");
        store
            .create(&resolute::storage::schedule::Draft {
                title: "Retained".to_string(),
                location: String::new(),
                notes: String::new(),
                color: String::new(),
                starts_at: 1_700_000_000,
                duration_secs: 3600,
                all_day: false,
                repeat: "never".to_string(),
                reminder_secs: None,
                zone: String::new(),
            })
            .expect("an event");
    }

    let conn = rusqlite::Connection::open(&path).expect("the calendar file");
    conn.execute_batch("ALTER TABLE events DROP COLUMN location")
        .expect("a calendar missing a required column");
    drop(conn);

    let why = resolute::storage::schedule::Schedule::at(roots.get(Store::Schedule), Policy::default()).err().expect("a missing column was accepted").to_string();
    assert!(why.contains("Back up") && why.contains("move"), "{why}");
    let conn = rusqlite::Connection::open(&path).unwrap();
    assert_eq!(conn.query_row("SELECT title FROM events", [], |row| row.get::<_, String>(0)).unwrap(), "Retained");
    assert!(conn.prepare("SELECT location FROM events").is_err());
}

#[test]
fn every_channel_the_editor_offers_is_one_the_store_delivers_to() {
    let layout = a_home("deliveries");
    let roots = Roots::under_home(&layout);
    roots.ensure().expect("the store directories");

    let answered = resolute::daemon::stores::dispatch(
        &roots,
        Policy::default(),
        &resolute::daemon::stores::Call {
            store: Store::Automations,
            action: "deliveries",
            args: &serde_json::Map::new(),
        },
    )
    .expect("the store says what it delivers to");
    let rows = answered["deliveries"].as_array().expect("a list");
    assert_eq!(
        rows.len(),
        resolute::storage::automations::DELIVERIES.len(),
        "the editor is offered a different number of channels than the store has"
    );
    for row in rows {
        let id = row["id"].as_str().expect("a channel id");
        let parsed = resolute::storage::automations::Delivery::parse(id).unwrap_or_else(|| {
            panic!("`{id}` is offered as a channel and the store cannot read it back")
        });
        assert_eq!(row["label"], parsed.label());
        assert!(
            !row["note"].as_str().unwrap_or_default().is_empty(),
            "`{id}` is offered with nothing said about where the result goes"
        );
        assert_eq!(row["needs_a_destination"], parsed.needs_a_destination());
    }

    let editor = front_end("components/AutomationEditor.tsx");
    assert!(
        editor.contains("'deliveries'"),
        "the editor offers a list of channels of its own, so an operator can choose \
         one the store cannot deliver to and the automation runs and goes nowhere"
    );
    for delivery in resolute::storage::automations::DELIVERIES {
        for quoted in [
            format!("id: '{}'", delivery.as_str()),
            format!("id: \"{}\"", delivery.as_str()),
        ] {
            assert!(
                !editor.contains(&quoted),
                "the editor declares an option with the channel `{}` as its id, so it \
                 carries a list of channels of its own beside the one it reads from \
                 the store",
                delivery.as_str()
            );
        }
    }
}

fn body_of(live: &str, opens: &str) -> String {
    let Some((_, tail)) = live.split_once(opens) else {
        return String::new();
    };
    tail.replace("\npub(crate) fn ", "\nfn ")
        .replace("\npub fn ", "\nfn ")
        .split("\nfn ")
        .next()
        .unwrap_or_default()
        .to_string()
}

fn one_function_fires(automate: &str, conn: &str) -> Result<(), String> {
    let automate = source::strip_test_blocks(automate);
    let conn = source::strip_test_blocks(conn);
    if !call_text::live_code_says(&automate, "pub fn fire(") {
        return Err("there is no one function that fires an automation".to_string());
    }
    let starts = call_text::calls_to(&automate, "registry.start_in_mode");
    let in_fire = call_text::calls_to(&body_of(&automate, "pub fn fire("), "registry.start_in_mode");
    if starts.len() != 1 || in_fire.len() != 1 {
        return Err(format!(
            "an automation is started in {} places, {} of them in `fire`, so a run an \
             operator asked for and a run the clock asked for can behave differently",
            starts.len(),
            in_fire.len()
        ));
    }
    if !call_text::live_code_says(&automate, "pub fn on_request(")
        || call_text::calls_to(&body_of(&automate, "pub fn on_request("), "fire").is_empty()
    {
        return Err(
            "nothing lets an operator ask for a run through `fire`, so the control that \
             offers one has no route, or a route of its own"
                .to_string(),
        );
    }
    if call_text::calls_to(&conn, "automate::on_request").is_empty() {
        return Err("the socket does not carry a request to run an automation".to_string());
    }
    Ok(())
}

#[test]
fn a_second_start_or_a_route_only_in_a_comment_is_not_one_function_firing() {
    let automate = "pub fn fire(registry: &Registry) {\n    match registry.start_in_mode(project_path, task, mode) {}\n}\n\npub fn on_request(registry: &Registry) {\n    let outcome = fire(registry);\n}\n";
    let conn = "fn handle() {\n    match super::automate::on_request(\n        registry,\n    ) {}\n}\n";
    assert_eq!(one_function_fires(automate, conn), Ok(()));

    let second = automate.replace(
        "    let outcome = fire(registry);",
        "    let outcome = fire(registry);\n    registry\n        .start_in_mode(project_path, task, mode);",
    );
    assert_eq!(second.matches("registry.start_in_mode(project_path").count(), 1);
    assert!(one_function_fires(&second, conn).is_err());

    let spaced = automate.replace("    let outcome = fire(registry);", "    let outcome = fire(registry);\n    registry.start_in_mode( project_path, other, mode);");
    assert_eq!(spaced.matches("registry.start_in_mode(project_path").count(), 1);
    assert!(one_function_fires(&spaced, conn).is_err());

    let commented = "fn handle() {\n    // automate::on_request(registry)\n    run_it_here(registry);\n}\n";
    assert!(commented.contains("automate::on_request"));
    assert!(one_function_fires(automate, commented).is_err());

    let aliased = "use super::automate::on_request as asked;\nfn handle() {\n    asked(registry);\n}\n";
    assert_eq!(one_function_fires(automate, aliased), Ok(()));

    let only_said = automate.replace("pub fn fire(registry", "pub fn fire_later(registry");
    assert!(only_said.contains("pub fn fire"));
    assert!(one_function_fires(&format!("// pub fn fire(\n{only_said}"), conn).is_err());
}

#[test]
fn one_function_fires_an_automation_whether_the_clock_asked_or_an_operator_did() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let source = reads::must_read(&root.join("src/daemon/automate.rs"));
    let conn = reads::must_read(&root.join("src/daemon/conn.rs"));
    if let Err(gap) = one_function_fires(&source, &conn) {
        panic!("{gap}");
    }

    let editor = front_end("components/AutomationEditor.tsx");
    assert!(
        editor.contains("'automation.test'"),
        "the control that offers a run does not ask the daemon for one"
    );
    let handler = editor
        .split_once("function runTest()")
        .map(|(_, tail)| {
            tail.split_once("\n  }")
                .map(|(body, _)| body)
                .unwrap_or(tail)
        })
        .expect("the editor has a handler for the control that offers a run");
    assert!(
        !handler.contains("setTimeout("),
        "the control that offers a run reports one on a timer, so it says a run \
         happened without the daemon having made one"
    );
}

#[test]
fn a_run_an_operator_asked_for_is_recorded_as_one() {
    let layout = a_home("on-request");
    let roots = Roots::under_home(&layout);
    roots.ensure().expect("the store directories");

    let store = resolute::storage::automations::Automations::at(
        roots.get(Store::Automations),
        Policy::default(),
    )
    .expect("the store");
    let id = store
        .create(&resolute::storage::automations::Draft {
            name: "Probe".to_string(),
            description: String::new(),
            icon: "timer".to_string(),
            color: "#2A5480".to_string(),
            enabled: false,
            cron: "0 7 * * *".to_string(),
            instructions: "say something".to_string(),
            delivery: "dashboard".to_string(),
            destination: String::new(),
            mode: String::new(),
        })
        .expect("an automation");

    let registry = resolute::daemon::registry::Registry::new(
        layout.root().to_path_buf(),
        resolute::daemon::perm::Broker::new(),
    );
    let outcome = resolute::daemon::automate::on_request(
        &roots,
        Policy::default(),
        &registry,
        "/nothing-is-here",
        id,
        1_700_000_000,
        None,
    )
    .expect("a run is opened even when the session cannot start");
    assert!(
        outcome.line().contains("Probe"),
        "the outcome does not name the automation that ran: {}",
        outcome.line()
    );

    let runs = store.runs(Some(id), 10).expect("its runs");
    assert_eq!(runs.len(), 1, "the run was not recorded");
    assert!(
        runs[0].was_test,
        "a run an operator asked for is recorded as one the clock fired, so the run \
         history cannot be read for what actually happened on a schedule"
    );
}

#[test]
fn a_run_asked_for_on_an_automation_that_is_not_there_is_the_callers_mistake() {
    let layout = a_home("on-request-missing");
    let roots = Roots::under_home(&layout);
    roots.ensure().expect("the store directories");
    let registry = resolute::daemon::registry::Registry::new(
        layout.root().to_path_buf(),
        resolute::daemon::perm::Broker::new(),
    );
    let refusal = resolute::daemon::automate::on_request(
        &roots,
        Policy::default(),
        &registry,
        "/nothing-is-here",
        9_999,
        1_700_000_000,
        None,
    )
    .expect_err("an automation nobody created cannot be run");
    assert!(
        refusal.is_the_callers_fault(),
        "asking to run an automation that is not there is reported as the daemon's \
         own fault"
    );
}

#[test]
fn a_run_asked_for_from_a_store_newer_than_this_binary_says_update_and_is_not_a_fault_in_it() {
    let layout = a_home("on-request-newer-store");
    let roots = Roots::under_home(&layout);
    roots.ensure().expect("the store directories");
    let file = roots
        .get(resolute::storage::stores::Store::Automations)
        .join(resolute::storage::stores::AUTOMATIONS_FILE);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    rusqlite::Connection::open(&file)
        .unwrap()
        .execute_batch("CREATE TABLE schema_version (version INTEGER NOT NULL); INSERT INTO schema_version VALUES (99);")
        .unwrap();
    let registry = resolute::daemon::registry::Registry::new(
        layout.root().to_path_buf(),
        resolute::daemon::perm::Broker::new(),
    );
    let refusal = resolute::daemon::automate::on_request(
        &roots,
        Policy::default(),
        &registry,
        "/nothing-is-here",
        1,
        1_700_000_000,
        None,
    )
    .expect_err("a store this binary cannot read cannot be run from");
    assert!(refusal.message().contains("update Resolute"), "{}", refusal.told());
    assert!(
        refusal.is_the_callers_fault() && !refusal.told().contains(resolute::refusal::THE_DAEMONS_FAULT),
        "a store written by a newer Resolute is told as a fault in this one, where the \
         fix is the update the message itself asks for: {}",
        refusal.told()
    );
}

fn declared_ceiling(source: &str, named: &str) -> usize {
    let (_, tail) = source
        .split_once(&format!("const {named} = "))
        .unwrap_or_else(|| panic!("the editor declares no `{named}`"));
    let digits: String = tail.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().unwrap_or_else(|_| {
        panic!(
            "`{named}` is not a number: {}",
            tail.chars().take(8).collect::<String>()
        )
    })
}

#[test]
fn every_ceiling_a_field_enforces_is_the_ceiling_the_store_enforces() {
    for (file, named, kept, what) in [
        (
            "components/PromptEditor.tsx",
            "NAME_MAX",
            resolute::storage::prompts::NAME_CAP,
            "a prompt name",
        ),
        (
            "components/PromptEditor.tsx",
            "DESC_MAX",
            resolute::storage::prompts::DESCRIPTION_CAP,
            "a prompt description",
        ),
        (
            "components/AutomationEditor.tsx",
            "NAME_MAX",
            resolute::storage::automations::NAME_CAP,
            "an automation name",
        ),
        (
            "components/AutomationEditor.tsx",
            "DESC_MAX",
            resolute::storage::automations::DESCRIPTION_CAP,
            "an automation description",
        ),
        (
            "components/DayPanel.tsx",
            "TITLE_MAX",
            resolute::storage::schedule::TITLE_CAP,
            "an event title",
        ),
        (
            "components/RenameSession.tsx",
            "NAME_MAX",
            resolute::daemon::marks::MAX_LABEL_CHARS,
            "a session name",
        ),
    ] {
        let source = front_end(file);
        assert_eq!(
            declared_ceiling(&source, named),
            kept,
            "the field for {what} stops an operator at a length the store does not, \
             so the browser decides what the product will take and decides it \
             narrower. {file} declares `{named}`"
        );
        assert!(
            source.contains(&format!("maxLength={{{named}}}")),
            "{file} declares `{named}` and the field asks for something else, so the \
             number held against the store is not the number an operator meets"
        );
    }
}

#[test]
fn the_walk_reads_a_ceiling_and_says_so_when_there_is_none() {
    assert_eq!(declared_ceiling("const PROBE = 41\n", "PROBE"), 41);
    assert_eq!(
        declared_ceiling("const A = 1\nconst PROBE = 7\n", "PROBE"),
        7,
        "the walk reads the first number in the file rather than the one it was asked \
         for, so a ceiling could agree with the store by accident"
    );
    assert!(
        std::panic::catch_unwind(|| declared_ceiling("const OTHER = 3\n", "PROBE")).is_err(),
        "a ceiling that is not declared reads as one that is, so the check above \
         passes for a field that carries no ceiling at all"
    );
}

fn options_of(source: &str, opened: &str) -> Vec<(String, String)> {
    let (_, tail) = source
        .split_once(&format!("const {opened} = "))
        .unwrap_or_else(|| panic!("the panel declares no `{opened}`"));
    let body = tail
        .split_once("\n]")
        .map(|(held, _)| held)
        .unwrap_or_else(|| panic!("`{opened}` is opened and never closed"));
    let mut out = Vec::new();
    let mut rest = body;
    while let Some(at) = rest.find("id: '") {
        let after = &rest[at + "id: '".len()..];
        let Some(end) = after.find('\'') else { break };
        let id = after[..end].to_string();
        let remaining = &after[end..];
        let entry = match remaining.find("id: '") {
            Some(next) => &remaining[..next],
            None => remaining,
        };
        let Some(label_at) = entry.find("label: '") else {
            panic!("`{id}` is offered with no label, so it shows as nothing at all")
        };
        let after_label = &entry[label_at + "label: '".len()..];
        let Some(label_end) = after_label.find('\'') else {
            break;
        };
        out.push((id, after_label[..label_end].to_string()));
        rest = remaining;
    }
    out
}

#[test]
fn the_walk_over_a_picker_pairs_an_id_with_its_own_label() {
    let one = "const PROBE = [\n  { id: 'a', label: 'A' },\n  { id: 'b', label: 'B' },\n]\n";
    assert_eq!(
        options_of(one, "PROBE"),
        vec![
            ("a".to_string(), "A".to_string()),
            ("b".to_string(), "B".to_string())
        ]
    );
    let missing = "const PROBE = [\n  { id: 'a' },\n  { id: 'b', label: 'B' },\n]\n";
    assert!(
        std::panic::catch_unwind(|| options_of(missing, "PROBE")).is_err(),
        "an entry with no label of its own borrows the next entry's, so a picker \
         showing nothing reads as one that is labeled"
    );
}

#[test]
fn every_repeat_the_day_panel_offers_is_one_the_store_keeps_and_reads_back() {
    let offered = options_of(&front_end("components/DayPanel.tsx"), "REPEATS");
    let kept: Vec<(String, String)> = resolute::storage::schedule::REPEATS
        .iter()
        .map(|held| (held.as_str().to_string(), held.reading().to_string()))
        .collect();
    assert_eq!(
        offered, kept,
        "the repeats the day panel offers and the repeats the store keeps are two \
         lists. An id the store cannot parse is written to the row and read back as \
         nothing, and a repeat the store keeps that the panel does not offer is shown \
         as whichever option happens to be first and destroyed on the next save"
    );
}

#[test]
fn a_repeat_the_store_cannot_read_back_is_refused_rather_than_written() {
    let layout = a_home("repeat");
    let roots = Roots::under_home(&layout);
    let refusal = resolute::daemon::stores::dispatch(
        &roots,
        Policy::default(),
        &resolute::daemon::stores::Call {
            store: Store::Schedule,
            action: "create",
            args: &serde_json::json!({
                "title": "Probe",
                "starts_at": 1_700_000_000,
                "repeat": "none",
            })
            .as_object()
            .cloned()
            .expect("an object"),
        },
    )
    .expect_err("a repeat the store cannot read back is refused");
    assert!(
        refusal.contains("none") && refusal.contains("never"),
        "the refusal does not name what was sent or what the store keeps: {refusal}"
    );

    resolute::daemon::stores::dispatch(
        &roots,
        Policy::default(),
        &resolute::daemon::stores::Call {
            store: Store::Schedule,
            action: "create",
            args: &serde_json::json!({
                "title": "Probe",
                "starts_at": 1_700_000_000,
                "repeat": "yearly",
            })
            .as_object()
            .cloned()
            .expect("an object"),
        },
    )
    .unwrap_or_else(|err| panic!("a repeat the store keeps was refused: {err}"));
}

fn bare_strings_of(source: &str, opened: &str) -> Vec<String> {
    let (_, tail) = source
        .split_once(&format!("const {opened} = "))
        .unwrap_or_else(|| panic!("the helpers declare no `{opened}`"));
    let body = tail
        .split_once("\n]")
        .map(|(held, _)| held)
        .unwrap_or_else(|| panic!("`{opened}` is opened and never closed"));
    let mut out = Vec::new();
    let mut rest = body;
    while let Some(at) = rest.find('\'') {
        let after = &rest[at + 1..];
        let Some(end) = after.find('\'') else { break };
        out.push(after[..end].to_string());
        rest = &after[end + 1..];
    }
    out
}

#[test]
fn the_day_a_weekly_automation_names_is_the_day_the_daemon_counts() {
    let offered = bare_strings_of(&front_end("components/schedule.ts"), "WEEKDAYS");
    let counted: Vec<String> = resolute::storage::cronreading::WEEKDAYS
        .iter()
        .map(|held| (*held).to_string())
        .collect();
    assert_eq!(
        offered, counted,
        "the picker sends the position of a day in its own list and the daemon reads \
         that position against its own, so two lists in a different order fire a \
         weekly automation on the wrong day"
    );
    assert!(
        front_end("components/AutomationEditor.tsx").contains("value={index}"),
        "the picker sends something other than the position it holds the day at, so \
         holding the two lists in the same order proves nothing"
    );
}

#[test]
fn the_mode_an_automation_is_given_reaches_the_session_it_starts() {
    let source = reads::must_read(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/daemon/automate.rs"),
    );
    let starting = source
        .split_once("registry.start_in_mode(")
        .map(|(_, tail)| tail.split_once("Ok(session)").map(|(call, _)| call).unwrap_or(tail))
        .expect("an automation is started in the mode it was given, so the field is collected, saved and read by nobody");
    assert!(
        starting.contains("automation.mode"),
        "the session an automation starts is not given its mode at start, so its first turn runs without it"
    );

    let editor = front_end("components/AutomationEditor.tsx");
    assert!(
        editor.contains("type: 'modes'"),
        "the editor holds its own list of modes rather than asking the daemon what is \
         installed, so it offers a mode the daemon does not have or hides one it does"
    );
    assert!(
        editor.contains("setModesRefused"),
        "a daemon that could not answer which modes are installed leaves the picker \
         offering one entry and says nothing, so an operator reads it as the only \
         mode there is"
    );
    for held in ["Deep Reasoning", "\"Standard\""] {
        assert!(
            !editor.contains(held),
            "the editor names `{held}` of its own, so what it offers and what the \
             daemon installs are two lists"
        );
    }
}

#[test]
fn every_day_of_the_month_a_picker_offers_is_one_the_daemon_composes() {
    use resolute::storage::cronreading::{Every, compose};

    let editor = front_end("components/AutomationEditor.tsx");
    let (_, tail) = editor
        .split_once("const MONTH_DAYS")
        .expect("the editor declares the days of the month it offers");
    let digits: String = tail
        .chars()
        .skip_while(|held| !held.is_ascii_digit())
        .take_while(char::is_ascii_digit)
        .collect();
    let offered: u32 = digits
        .parse()
        .expect("the days the picker offers are counted by a number");

    for day in 1..=offered {
        assert!(
            compose(Every::Monthly, 9, 0, 0, day).is_some(),
            "the picker offers the {day}th of the month and the daemon composes no \
             schedule for it, so choosing it is refused"
        );
    }
    let past = offered + 1;
    assert!(
        compose(Every::Monthly, 9, 0, 0, past).is_none(),
        "the daemon composes a schedule for the {past}th and the picker does not offer \
         it, so an operator cannot choose a day the product takes"
    );
    assert!(
        editor.contains("Months with fewer than"),
        "a day that some months do not have is offered with nothing said about what \
         happens in the months that do not have it"
    );
}

fn anything_here_delivers_a_reminder() -> Vec<String> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_sources_under(&root, &mut files);
    assert!(
        files.len() > 100,
        "the walk read {} source file(s), so a delivery would go unread",
        files.len()
    );
    let asks_rather_than_delivers = ["storage/schedule.rs", "daemon/stores.rs"];
    let mut still_asks = Vec::new();
    let mut found = Vec::new();
    for path in files {
        let source = reads::must_read(&path);
        let reaches = source.contains("reminders_between") || source.contains("reminders_due");
        let named = asks_rather_than_delivers
            .iter()
            .any(|held| path.ends_with(held));
        if named {
            if reaches {
                still_asks.push(path.display().to_string());
            }
            continue;
        }
        if reaches {
            found.push(path.display().to_string());
        }
    }
    assert_eq!(
        still_asks.len(),
        asks_rather_than_delivers.len(),
        "one of {asks_rather_than_delivers:?} is passed over here because it ANSWERS \
         the question of what reminders fall in a window rather than delivering one, \
         and it no longer asks that question, so passing it over hides a delivery \
         instead of a query. Only {still_asks:?} still ask"
    );
    found
}

fn rust_sources_under(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in reads::absent_or_list(dir) {
        let path = entry.path();
        if path.is_dir() {
            rust_sources_under(&path, out);
        } else if path.extension().is_some_and(|held| held == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn a_lead_time_an_operator_sets_says_what_this_build_does_with_it() {
    let delivers = anything_here_delivers_a_reminder();
    let panel = front_end("components/DayPanel.tsx");
    let says_it_does_not = panel.contains("Resolute does not send a notification");

    if delivers.is_empty() {
        assert!(
            says_it_does_not,
            "an operator sets a lead time, nothing in this build delivers a reminder \
             at it, and the panel does not say so, so they are waiting for something \
             that is not coming"
        );
        return;
    }

    assert!(
        !says_it_does_not,
        "this build reaches for a reminder at {delivers:?} while the panel says it \
         sends no notification, so what an operator is told and what the build does \
         are two different things"
    );
}

#[test]
fn the_directory_an_operator_names_for_results_is_the_one_a_run_is_written_to() {
    let layout = a_home("results-elsewhere");
    let project = layout.root().join("project");
    let elsewhere = layout.root().join("kept-here");
    std::fs::create_dir_all(&project).expect("a project directory");
    std::fs::write(
        layout.root().join("config.toml"),
        format!(
            "[stores]\nautomation_results = \"{}\"\n",
            elsewhere.display()
        ),
    )
    .expect("an operator configuration");

    let config = resolute::config::load(&resolute::config::load::Paths {
        system_dir: layout.root().join("no-system-config"),
        user_dir: layout.root().to_path_buf(),
        project_dir: project.join(".resolute"),
    })
    .expect("the configuration loads");
    let roots = Roots::resolve(&layout, &config);
    assert_eq!(
        roots.results_root(),
        elsewhere,
        "the directory an operator named for automation results is not the one the \
         daemon resolves, so results go somewhere they did not choose"
    );
    assert_eq!(
        Roots::under_home(&layout).results_root(),
        layout.automation_results(),
        "with nothing configured, results go somewhere other than beside the \
         automations they belong to"
    );

    roots.ensure().expect("the store directories");
    let store = resolute::storage::automations::Automations::at(
        roots.get(Store::Automations),
        Policy::default(),
    )
    .expect("an automations store")
    .keeping_results_in(roots.results_root());
    assert_eq!(
        store.results_dir(),
        elsewhere,
        "the store writes results beside itself rather than where the operator said"
    );

    let mut built = 0;
    let mut told = 0;
    for named in ["src/daemon/automate.rs", "src/daemon/stores.rs"] {
        let whole = reads::must_read(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(named));
        let shipping = source::strip_test_blocks(&whole);
        built += shipping.matches("Automations::at(").count();
        told += shipping
            .matches("keeping_results_in(roots.results_root())")
            .count();
    }
    assert!(
        built > 1,
        "the walk found {built} place(s) in the daemon opening the automations store, \
         which cannot be right"
    );
    assert_eq!(
        told, built,
        "{built} place(s) in the daemon open the automations store and {told} say \
         where results go, so a run writes its copy beside the automations rather \
         than where the operator said and the directory they named is read by nobody. \
         The walk reads the daemon only: seeding the starter stores and copying them \
         for a backup never write a result"
    );
}

#[test]
fn the_switch_that_follows_the_latest_is_read_where_the_page_scrolls() {
    let canvas = front_end("components/Canvas.tsx");
    assert!(
        canvas.contains("readSettings(['display.follow_the_latest'])"),
        "the conversation scrolls without asking the daemon whether the operator asked \
         it to, so the switch that says otherwise is collected, saved and acted on by \
         nobody"
    );
    let scrolling = canvas
        .split_once("const node = threadRef.current")
        .map(|(before, _)| before)
        .expect("one effect scrolls the conversation");
    assert!(
        scrolling.contains("if (!follow) return"),
        "the effect that scrolls does not read the setting before it scrolls"
    );
}

fn discarded_calls(source: &str, called: &str) -> Vec<usize> {
    let live = source::strip_test_blocks(source);
    let mut out = Vec::new();
    let mut consumed = 0usize;
    for statement in live.split_inclusive(';') {
        let started = consumed;
        consumed += statement.len();
        let Some(found) = statement.find(called) else {
            continue;
        };
        let opened = statement[..found]
            .rfind(['{', '}'])
            .map(|at| at + 1)
            .unwrap_or(0);
        let head = statement[opened..].trim_start();
        let thrown_away = ["let _ =", "let _:", "_ =", "drop("]
            .iter()
            .any(|opened| head.starts_with(opened));
        if thrown_away {
            out.push(live[..started + found].matches('\n').count() + 1);
        }
    }
    out
}

#[test]
fn a_run_that_cannot_be_closed_is_reported_rather_than_left_reading_as_running() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let source = reads::must_read(&root.join("src/daemon/automate.rs"));

    assert!(
        source.contains("fn close("),
        "no one function closes a run, so each place that ends one decides for \
         itself whether to say the row could not be written"
    );
    let live = source::strip_test_blocks(&source);
    assert_eq!(
        live.matches(".close_run(").count(),
        1,
        "a run's row is closed in more than one place, so a failure to close it is \
         reported in some of them and not others"
    );

    let discarded = discarded_calls(&source, "close_run(");
    assert!(
        discarded.is_empty(),
        "these end a run and throw away whether the row was written. The row is \
         what the interface reads, so a discarded failure leaves the run listed as \
         still running for ever, with no line anywhere saying why: \
         src/daemon/automate.rs lines {discarded:?}"
    );
    assert!(
        discarded_calls(&source, "note_session(").is_empty(),
        "the session a run opened is recorded and the failure thrown away, so the \
         run cannot deliver and nothing says so"
    );
}

#[test]
fn control_a_discarded_close_is_reported_and_a_handled_one_is_not() {
    let discarded = "fn a() {\n    let _ = store.close_run(id, state, why, path);\n}\n";
    assert_eq!(
        discarded_calls(discarded, "close_run("),
        vec![2],
        "a discarded close on one line went unreported"
    );

    let wrapped = "fn a() {\n    let _ =\n        store.close_run(id, state, why, path);\n}\n";
    assert_eq!(
        discarded_calls(wrapped, "close_run("),
        vec![3],
        "a discarded close split across two lines went unreported, which is the \
         shape rustfmt writes when the call is long"
    );

    let receiver_split =
        "fn a() {\n    let _ = store\n        .close_run(id, state, why, path);\n}\n";
    assert_eq!(
        discarded_calls(receiver_split, "close_run("),
        vec![3],
        "a discarded close whose receiver sits on the line above went unreported"
    );

    let dropped = "fn a() {\n    drop(store.close_run(id, state, why, path));\n}\n";
    assert_eq!(
        discarded_calls(dropped, "close_run("),
        vec![2],
        "a close thrown away by name rather than by binding went unreported"
    );

    let typed =
        "fn a() {\n    let _: Result<(), Error> = store.close_run(id, state, why, path);\n}\n";
    assert_eq!(
        discarded_calls(typed, "close_run("),
        vec![2],
        "a discarded close given a type went unreported"
    );

    let handled = "fn a() {\n    if let Err(err) = store.close_run(id, state, why, path) {\n        log.error(&err);\n    }\n}\n";
    assert!(
        discarded_calls(handled, "close_run(").is_empty(),
        "a handled close was reported, so the walk invents findings"
    );

    let only_in_tests = concat!(
        "fn a() {}\n#[cfg(",
        "test)]\nmod tests {\n    let _ = store.close_run(id, state, why, path);\n}\n"
    );
    assert!(
        discarded_calls(only_in_tests, "close_run(").is_empty(),
        "a discarded close inside a test block was read as shipping code"
    );
}

fn quoted_list(source: &str, opened: &str) -> Vec<String> {
    let (_, rest) = source
        .split_once(opened)
        .unwrap_or_else(|| panic!("`{opened}` could not be found in the front end"));
    let (block, _) = rest
        .split_once(']')
        .unwrap_or_else(|| panic!("`{opened}` opens a list that never closes"));
    let mut out = Vec::new();
    let mut rest = block;
    while let Some(at) = rest.find('\'') {
        let tail = &rest[at + 1..];
        let Some(end) = tail.find('\'') else { break };
        out.push(tail[..end].to_string());
        rest = &tail[end + 1..];
    }
    out
}

#[test]
fn every_answer_a_reminder_offers_is_an_action_the_schedule_store_performs() {
    let answers = quoted_list(&front_end("components/ReminderAsk.tsx"), "ANSWERS = [");
    assert_eq!(
        answers.len(),
        3,
        "the reminder offers {answers:?}, and the three answers are confirming it, \
         ignoring it and moving it"
    );
    let performed = resolute::daemon::stores::actions(Store::Schedule);
    for answer in &answers {
        assert!(
            performed.contains(&answer.as_str()),
            "the reminder offers `{answer}` and the schedule store performs \
             {performed:?}, so pressing it is refused"
        );
    }
    let app = front_end("App.tsx");
    for answer in &answers {
        assert!(
            app.contains(&format!("'{answer}')")),
            "`{answer}` is offered and nothing in the page sends it, so the button \
             is drawn and does nothing"
        );
    }
}

#[test]
fn every_rung_the_daemon_steps_down_to_reads_as_words_on_the_page() {
    let component = front_end("components/ReminderAsk.tsx");
    let rungs = resolute::storage::schedule::REMINDER_LADDER;
    for rung in rungs {
        assert!(
            component.contains(&format!("seconds: {rung},")),
            "the daemon moves a reminder to {rung} seconds before its event and the \
             page has no wording for that rung, so the button reads as a bare number"
        );
    }
    let ladder = component
        .split_once("LEADS: { seconds: number; reading: string }[] = [")
        .and_then(|(_, rest)| rest.split_once(']'))
        .map(|(block, _)| block)
        .expect("the page reads its rungs out of a list");
    let listed = ladder.matches("seconds: ").count();
    assert_eq!(
        listed,
        rungs.len(),
        "the page reads out {listed} rung(s) and the ladder has {}, so one of them \
         names a lead this build never moves a reminder to",
        rungs.len()
    );
}

#[test]
fn the_bundle_the_daemon_serves_carries_the_reminder_the_page_draws() {
    let bundle = reads::must_read(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/dashboard/assets/index.js"),
    );
    for held in ["reminder__actions", "reminder__title", "Snooze to"] {
        assert!(
            bundle.contains(held),
            "the built bundle an operator's browser receives does not carry `{held}`, \
             so the page the daemon serves is not the page this repository holds"
        );
    }
}

#[test]
fn every_reminder_delivery_the_settings_offer_is_one_the_daemon_accepts() {
    let offered = options_of(
        &front_end("components/SettingsGeneral.tsx"),
        "REMINDER_DELIVERIES: { id: string; label: string }[]",
    );
    let taken = resolute::config::schema::REMINDER_DELIVERIES;
    assert_eq!(
        offered.len(),
        taken.len(),
        "the settings offer {offered:?} and the configuration takes {taken:?}, so one \
         of them is a choice the other has never heard of"
    );
    for (id, label) in &offered {
        assert!(
            taken.contains(&id.as_str()),
            "the settings offer `{label}`, which writes `{id}`, and the configuration \
             takes {taken:?}, so saving it is refused"
        );
    }
    for held in taken {
        assert!(
            offered.iter().any(|(id, _)| id == held),
            "the configuration takes `{held}` and no setting offers it, so an operator \
             can only reach it by editing the file by hand"
        );
    }
}

#[test]
fn a_reminder_sent_off_this_machine_with_nowhere_to_arrive_is_said_out_loud() {
    let dir = resolute::storage::scratch::root().join(format!(
        "reminder-delivery-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a directory to write a configuration in");

    let nowhere = warnings_of(&dir, "[schedule]\nreminder_delivery = \"telegram\"\n");
    assert!(
        nowhere
            .iter()
            .any(|held| held.contains("reminder_destination")),
        "a reminder is sent to a platform with nowhere to arrive and nothing says so: \
         {nowhere:?}"
    );

    let named = warnings_of(
        &dir,
        "[schedule]\nreminder_delivery = \"telegram\"\nreminder_destination = \"12345\"\n",
    );
    assert!(
        !named
            .iter()
            .any(|held| held.contains("reminder_destination")),
        "a reminder with somewhere to arrive is warned about anyway: {named:?}"
    );

    let page_only = warnings_of(&dir, "[schedule]\nreminder_delivery = \"dashboard\"\n");
    assert!(
        !page_only
            .iter()
            .any(|held| held.contains("reminder_destination")),
        "a reminder that only appears on the page is warned about for naming nowhere \
         else: {page_only:?}"
    );

    let panel = front_end("components/SettingsGeneral.tsx");
    assert!(
        panel.contains("needs the channel or chat it goes to"),
        "the panel offers a platform and lets it be saved with nowhere to arrive, so \
         the operator learns only from a warning they may never read"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

fn warnings_of(dir: &std::path::Path, body: &str) -> Vec<String> {
    let held = load_config(dir, body).expect("a configuration the loader reads");
    held.diagnostics()
        .items()
        .iter()
        .map(|one| one.message.clone())
        .collect()
}

fn load_config(dir: &std::path::Path, body: &str) -> Result<resolute::config::Config, String> {
    let project = dir.join(".resolute");
    std::fs::create_dir_all(&project).expect("a project directory");
    std::fs::write(project.join(resolute::config::load::CONFIG_FILE), body)
        .expect("a configuration to read back");
    let nowhere = dir.join("nothing-here");
    let paths = resolute::config::load::Paths {
        system_dir: nowhere.clone(),
        user_dir: project,
        project_dir: nowhere,
    };
    resolute::config::load(&paths).map_err(|err| err.to_string())
}

#[test]
fn a_number_or_a_switch_sent_in_the_wrong_shape_is_refused_rather_than_dropped() {
    let layout = a_home("shapes");
    let roots = Roots::under_home(&layout);
    roots.ensure().expect("the store directories");
    let call = |store: Store, action: &str, args: serde_json::Value| {
        resolute::daemon::stores::dispatch(
            &roots,
            Policy::default(),
            &resolute::daemon::stores::Call { store, action, args: args.as_object().expect("an object") },
        )
    };

    let kept = call(
        Store::Schedule,
        "create",
        serde_json::json!({"title": "Standup", "starts_at": 1_800_000_000, "reminder_secs": 600}),
    )
    .expect("a well-formed event");
    let id = kept["id"].as_i64().expect("an id");
    let held = call(Store::Schedule, "get", serde_json::json!({"id": id})).expect("the event");
    assert_eq!(held["reminder_secs"], 600, "the control lost its reminder: {held}");

    let refused = call(
        Store::Schedule,
        "update",
        serde_json::json!({"id": id, "title": "Standup", "starts_at": 1_800_000_000, "reminder_secs": "600"}),
    )
    .expect_err("a reminder sent as text was taken as no reminder");
    assert!(refused.contains("`reminder_secs`") && refused.contains("whole number"), "{refused}");
    let held = call(Store::Schedule, "get", serde_json::json!({"id": id})).expect("the event");
    assert_eq!(held["reminder_secs"], 600, "the refused update still cleared the reminder: {held}");

    let refused = call(
        Store::Automations,
        "create",
        serde_json::json!({"name": "Digest", "cron": "0 9 * * *", "instructions": "Summarize.", "enabled": "false"}),
    )
    .expect_err("an automation asked to be off as text was created switched on");
    assert!(refused.contains("`enabled`") && refused.contains("true or false"), "{refused}");
    assert_eq!(
        call(Store::Automations, "list", serde_json::json!({})).expect("the list")["automations"],
        serde_json::json!([]),
        "the refused automation was kept"
    );
    let _ = std::fs::remove_dir_all(layout.root());
}

#[test]
fn each_store_call_keeps_its_own_literal_arguments() {
    assert_eq!(store_calls("store('notes', 'list'); store('prompts', 'get');"),
        vec![("notes".into(), "list".into()), ("prompts".into(), "get".into())]);
    assert_eq!(store_calls("store('notes', action); store('prompts', 'list');"),
        vec![("notes".into(), "<nonliteral action>".into()), ("prompts".into(), "list".into())]);
    assert_eq!(store_calls("store ( \"notes\" , \"list\" );")[0], ("notes".into(), "list".into()));
    assert_eq!(store_calls("store(which, action);")[0].0, "<nonliteral store>");
}

#[test]
fn automation_aliases_belong_to_the_module_that_exports_them() {
    let automate = "pub fn fire(registry: &Registry) { registry.start_in_mode(project_path, task, mode); }\n\npub fn on_request(registry: &Registry) { fire(registry); }\n";
    for declaration in [
        "use super::automate::on_request as asked;",
        "use super::automate::{on_request as asked};",
        "use super::{automate::{on_request as asked}};",
        "let asked = super::automate::on_request;",
        "let asked: fn(&Registry) = super::automate::on_request;",
    ] {
        let good = format!("{declaration}\nfn handle() {{ asked(registry); }}");
        assert_eq!(one_function_fires(automate, &good), Ok(()), "{declaration}");
        assert!(one_function_fires(automate, &good.replace("automate::", "unrelated::")).is_err(), "{declaration}");
    }
    for declaration in ["use super::automate::on_request;", "use super::automate::{on_request};"] {
        let good = format!("{declaration}\nfn handle() {{ on_request(registry); }}");
        assert_eq!(one_function_fires(automate, &good), Ok(()));
        assert!(one_function_fires(automate, &good.replace("automate::", "unrelated::")).is_err());
    }
    assert_eq!(call_text::calls_to("use super::automate as scheduler; fn run() { scheduler::on_request(registry); }", "automate::on_request").len(), 1);
    assert!(call_text::calls_to(r#"const EXAMPLE: &str = "use super::automate::on_request as asked;"; fn run() { asked(registry); }"#, "automate::on_request").is_empty());
}

#[test]
fn raw_literal_examples_cannot_supply_an_automation_route() {
    let automate = "pub fn fire(registry: &Registry) { registry.start_in_mode(project_path, task, mode); }\n\npub fn on_request(registry: &Registry) { fire(registry); }\n";
    for literal in [
        r###"r#"" automate::on_request(registry) ""#"###,
        r####"r##"" ) fake(, automate::on_request(registry) ""##"####,
        r###"br#"" automate::on_request(registry) ""#"###,
        r###"cr#"" automate::on_request(registry) ""#"###,
        r#""automate::on_request(registry)""#,
    ] {
        let inert = format!("fn handle() {{ let sample = {literal}; other(registry); }}");
        assert!(one_function_fires(automate, &inert).is_err(), "{literal}");
        let active = format!("{inert}\nfn active() {{ automate::on_request(registry); }}");
        assert_eq!(one_function_fires(automate, &active), Ok(()));
    }
    let call = r###"automate::on_request(r#"" ), fake(a,b), ""#, registry);"###;
    let args = call_text::calls_to(call, "automate::on_request");
    assert_eq!(args.len(), 1);
    assert_eq!(args[0].len(), 2);
    assert_eq!(args[0][1], "registry");
}
