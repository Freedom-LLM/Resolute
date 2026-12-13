#[path = "common/reads.rs"]
mod reads;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use resolute::storage::Layout;
use resolute::storage::perms::Policy;
use resolute::storage::stores::{ALL, Roots, Store};

fn aimed(hostile: &str) -> String {
    hostile.replace("{ESCAPE}", &escape_target().display().to_string())
}

fn escape_target() -> PathBuf {
    resolute::storage::scratch::root().join(format!(
        "resolute-escape-target-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ))
}

const HOSTILE: &[(&str, &str)] = &[
    ("traversal", "../../escaped"),
    ("deep traversal", "a/b/../../../../escaped"),
    ("absolute", "{ESCAPE}/escaped"),
    ("backslash absolute", "\\tmp\\escaped"),
    ("encoded separator", "..%2f..%2fescaped"),
    ("double encoded separator", "..%252f..%252fescaped"),
    ("encoded dots", "%2e%2e/%2e%2e/escaped"),
    ("null byte", "escaped\u{0}.md"),
    ("leading dot", ".ssh/authorized_keys"),
    ("bare parent", ".."),
    ("current directory", "."),
    ("empty", ""),
];

struct Rig {
    root: PathBuf,
    roots: Roots,
    registry: resolute::daemon::registry::Registry,
    client: UnixStream,
}

impl Rig {
    fn new(tag: &str) -> Rig {
        let root = resolute::storage::scratch::root().join(format!(
            "resolute-store-confinement-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("project")).unwrap();

        let layout = Layout::at(root.join("home"));
        let roots = Roots::under_home(&layout);
        roots.ensure().unwrap();

        let registry = resolute::daemon::registry::Registry::new(
            root.join("home"),
            resolute::daemon::perm::Broker::new(),
        );
        let control = Arc::new(resolute::mcp::listen::Control::new(
            registry.clone(),
            layout.clone(),
            resolute::mcp::provider::Settings::default(),
            Policy::default(),
        ));

        let (client, server) = UnixStream::pair().unwrap();
        let served = Arc::new(roots.clone());
        let swept = registry.clone();
        std::thread::spawn(move || {
            resolute::daemon::conn::serve_with_stores(
                server,
                registry,
                control,
                served,
                Policy::default(),
            );
        });

        Rig {
            root,
            roots,
            registry: swept,
            client,
        }
    }

    fn call(
        &self,
        store: Store,
        action: &str,
        args: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let request = serde_json::json!({
            "type": "store",
            "store": store.key(),
            "action": action,
            "args": args,
        });
        let mut writing = self.client.try_clone().unwrap();
        writeln!(writing, "{request}").unwrap();
        writing.flush().unwrap();

        let mut reader = BufReader::new(self.client.try_clone().unwrap());
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let reply: serde_json::Value = serde_json::from_str(line.trim())
            .unwrap_or_else(|err| panic!("the daemon answered `{line}`, which is not JSON: {err}"));
        match reply["type"].as_str() {
            Some("reply") => Ok(reply["data"].clone()),
            Some("error") => Err(reply["message"].as_str().unwrap_or_default().to_string()),
            other => panic!("the daemon answered with a `{other:?}` frame"),
        }
    }

    fn fire(&self, epoch: i64) {
        resolute::daemon::automate::sweep(
            &self.roots,
            Policy::default(),
            &self.registry,
            &self.root.join("project").display().to_string(),
            epoch,
            None,
        );
    }

    fn store_root(&self, store: Store) -> &Path {
        self.roots.get(store)
    }

    fn everything_written(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        walk(&self.root, &mut out);
        out
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
        let _ = std::fs::remove_dir_all(escape_target());
    }
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in reads::absent_or_list(dir) {
        let path = entry.path();
        if path.is_dir() && !path.is_symlink() {
            walk(&path, out);
        } else {
            out.push(path);
        }
    }
}

fn escaped_anywhere(rig: &Rig, store: Store) -> Vec<PathBuf> {
    let root = rig.store_root(store).to_path_buf();
    rig.everything_written()
        .into_iter()
        .filter(|path| {
            let whole = path.display().to_string();
            whole.contains("escaped") || whole.contains("authorized_keys")
        })
        .filter(|path| !path.starts_with(&root))
        .collect()
}

#[test]
fn a_hostile_note_title_never_writes_outside_the_notes_directory() {
    let rig = Rig::new("notes-title");
    for (name, hostile) in HOSTILE {
        let answer = rig.call(
            Store::Notes,
            "create",
            serde_json::json!({"folder": "", "title": aimed(hostile), "body": "planted"}),
        );
        if let Ok(data) = &answer {
            let path = PathBuf::from(data["path"].as_str().unwrap_or_default());
            assert!(
                path.starts_with(rig.store_root(Store::Notes)),
                "`{name}` wrote to {}",
                path.display()
            );
        }
        assert!(
            escaped_anywhere(&rig, Store::Notes).is_empty(),
            "`{name}` left a file outside the notes directory"
        );
    }
    assert!(
        !escape_target().join("escaped").exists(),
        "a note title reached an absolute path outside the store"
    );
}

#[test]
fn a_hostile_note_folder_never_writes_outside_the_notes_directory() {
    let rig = Rig::new("notes-folder");
    for (name, hostile) in HOSTILE {
        let answer = rig.call(
            Store::Notes,
            "create",
            serde_json::json!({"folder": aimed(hostile), "title": "escaped", "body": "planted"}),
        );
        if let Ok(data) = &answer {
            let path = PathBuf::from(data["path"].as_str().unwrap_or_default());
            assert!(
                path.starts_with(rig.store_root(Store::Notes)),
                "`{name}` wrote to {}",
                path.display()
            );
        }
        assert!(
            escaped_anywhere(&rig, Store::Notes).is_empty(),
            "`{name}` left a file outside the notes directory"
        );
    }
}

#[test]
fn a_hostile_folder_name_never_creates_a_directory_outside_the_notes_directory() {
    let rig = Rig::new("notes-mkdir");
    for (name, hostile) in HOSTILE {
        let _ = rig.call(
            Store::Notes,
            "folder.create",
            serde_json::json!({"folder": aimed(hostile)}),
        );
        assert!(
            !rig.root.join("home").join(".ssh").exists(),
            "`{name}` created a hidden directory beside the stores"
        );
        assert!(
            !rig.root.join("escaped").exists(),
            "`{name}` created a directory outside the notes directory"
        );
    }
}

#[test]
fn a_symlink_planted_in_the_notes_directory_is_refused_rather_than_followed() {
    let rig = Rig::new("notes-symlink");
    let outside = rig.root.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, rig.store_root(Store::Notes).join("link")).unwrap();

    let answer = rig.call(
        Store::Notes,
        "create",
        serde_json::json!({"folder": "link", "title": "escaped", "body": "planted"}),
    );
    assert!(answer.is_err(), "a symlinked folder was followed");
    assert!(
        !outside.join("escaped.md").exists(),
        "a note landed through a symbolic link"
    );

    let control = outside.join("escaped.md");
    std::fs::write(&control, "planted").unwrap();
    assert!(
        control.exists(),
        "the control did not take, so this gate proves nothing about the refusal"
    );
    std::fs::remove_file(&control).unwrap();
}

#[test]
fn a_hostile_automation_name_never_writes_a_result_outside_its_results_directory() {
    let rig = Rig::new("automations");
    let fires = 1_800_000_000_i64;
    for (name, hostile) in HOSTILE {
        let created = rig.call(
            Store::Automations,
            "create",
            serde_json::json!({
                "name": aimed(hostile),
                "cron": "* * * * *",
                "instructions": "planted",
                "delivery": "dashboard",
            }),
        );
        if created.is_ok() {
            rig.fire(fires);
        }
        assert!(
            escaped_anywhere(&rig, Store::Automations).is_empty(),
            "`{name}` left a file outside the automations directory"
        );
    }
    assert!(
        !escape_target().join("escaped").exists(),
        "an automation name reached an absolute path outside the store"
    );
}

#[test]
fn the_gate_can_write_an_automation_result_at_all_or_it_is_measuring_nothing() {
    let rig = Rig::new("automation-liveness");
    rig.call(
        Store::Automations,
        "create",
        serde_json::json!({
            "name": "Ordinary",
            "cron": "* * * * *",
            "instructions": "planted",
            "delivery": "dashboard",
        }),
    )
    .expect("the daemon refused an ordinary automation");
    rig.fire(1_800_000_000);

    let runs = rig
        .call(Store::Automations, "runs", serde_json::json!({"limit": 10}))
        .expect("the runs listing");
    let rows = runs["runs"].as_array().expect("an array of runs");
    assert_eq!(rows.len(), 1, "the sweep recorded no run: {runs}");
    let result = rows[0]["result_path"].as_str().unwrap_or_default();
    assert!(
        Path::new(result).exists(),
        "the sweep recorded no audit copy, so every refusal above is free"
    );
    assert!(
        Path::new(result).starts_with(rig.store_root(Store::Automations)),
        "{result}"
    );
}

#[test]
fn a_prompt_name_is_a_field_and_never_becomes_a_path() {
    let rig = Rig::new("prompts");
    for (_, hostile) in HOSTILE {
        let _ = rig.call(
            Store::Prompts,
            "create",
            serde_json::json!({
                "name": aimed(hostile),
                "category": aimed(hostile),
                "body": "planted",
            }),
        );
    }
    let inside: Vec<String> = std::fs::read_dir(rig.store_root(Store::Prompts))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    for name in &inside {
        assert!(
            name.starts_with("library.db"),
            "the prompt store grew a file named after operator input: {name}"
        );
    }
    assert!(escaped_anywhere(&rig, Store::Prompts).is_empty());
}

#[test]
fn an_event_title_is_a_field_and_never_becomes_a_path() {
    let rig = Rig::new("schedule");
    for (_, hostile) in HOSTILE {
        let _ = rig.call(
            Store::Schedule,
            "create",
            serde_json::json!({
                "title": aimed(hostile),
                "starts_at": 1_800_000_000_i64,
                "duration_secs": 3600,
            }),
        );
    }
    let inside: Vec<String> = std::fs::read_dir(rig.store_root(Store::Schedule))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    for name in &inside {
        assert!(
            name.starts_with("schedule.db"),
            "the schedule store grew a file named after operator input: {name}"
        );
    }
    assert!(escaped_anywhere(&rig, Store::Schedule).is_empty());
}

#[test]
fn control_every_hostile_input_reaches_outside_a_root_when_nothing_confines_it() {
    let rig = Rig::new("control");
    let root = rig.store_root(Store::Notes).to_path_buf();
    let mut landed = 0;

    for (name, hostile) in HOSTILE {
        if hostile.is_empty() || *hostile == "." || *hostile == ".." {
            continue;
        }
        let naive = root.join(aimed(hostile));
        if let Some(parent) = naive.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if std::fs::write(&naive, "planted").is_ok() {
            let real = std::fs::canonicalize(&naive).unwrap_or(naive.clone());
            if !real.starts_with(std::fs::canonicalize(&root).unwrap_or(root.clone())) {
                landed += 1;
            }
            let _ = std::fs::remove_file(&naive);
        }
        let _ = name;
    }

    assert!(
        landed >= 2,
        "no hostile input escaped even without confinement, so the vectors this \
         gate drives are not vectors and it proves nothing"
    );
}

#[test]
fn every_store_is_driven_by_this_gate() {
    let source = include_str!("operator_store_confinement_gate.rs");
    for store in ALL {
        let mentioned = source
            .matches(&format!("Store::{}", capitalize(store.key())))
            .count();
        assert!(
            mentioned >= 2,
            "the {store} store is not driven by this gate, so one store passing \
             is being read as four"
        );
    }
}

fn capitalize(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

#[test]
fn an_unknown_store_or_action_is_named_rather_than_silently_ignored() {
    let rig = Rig::new("unknown");
    let mut writing = rig.client.try_clone().unwrap();
    writeln!(
        writing,
        "{}",
        serde_json::json!({"type": "store", "store": "wallet", "action": "list", "args": {}})
    )
    .unwrap();
    writing.flush().unwrap();
    let mut reader = BufReader::new(rig.client.try_clone().unwrap());
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert!(line.contains("is not a store"), "{line}");
    assert!(line.contains("prompts"), "{line}");

    let refused = rig
        .call(Store::Notes, "incinerate", serde_json::json!({}))
        .expect_err("an unknown action was taken");
    assert!(refused.contains("is not an action"), "{refused}");
}

#[test]
fn the_gate_can_write_a_note_at_all_or_it_is_measuring_nothing() {
    let rig = Rig::new("liveness");
    let data = rig
        .call(
            Store::Notes,
            "create",
            serde_json::json!({"folder": "Work", "title": "Ordinary", "body": "planted"}),
        )
        .expect("the daemon refused an ordinary note, so every refusal below is free");
    let path = PathBuf::from(data["path"].as_str().expect("a path in the reply"));
    assert!(
        path.exists(),
        "the note was reported saved and is not on disk"
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "planted");
    assert_eq!(path.file_name().unwrap(), "Ordinary.md");
}

#[test]
fn a_note_is_saved_only_over_the_version_the_editor_opened() {
    let rig = Rig::new("notes-version");
    rig.call(
        Store::Notes,
        "create",
        serde_json::json!({"folder": "", "title": "Shared", "body": "first"}),
    )
    .expect("an ordinary note is created");
    let opened = rig
        .call(Store::Notes, "read", serde_json::json!({"folder": "", "title": "Shared"}))
        .expect("the note reads back");
    let version = opened["version"].as_str().expect("a read says which version it read").to_string();

    let kept = rig
        .call(
            Store::Notes,
            "save",
            serde_json::json!({"folder": "", "title": "Shared", "body": "first\none", "version": version}),
        )
        .expect("a save over the version the editor opened is kept");
    assert_ne!(kept["version"], serde_json::json!(version), "a save does not say its new version");

    let refused = rig
        .call(
            Store::Notes,
            "save",
            serde_json::json!({"folder": "", "title": "Shared", "body": "first\ntwo", "version": version}),
        )
        .expect_err("a save over a version that is no longer on disk replaced it");
    assert!(refused.contains("changed after it was opened"), "{refused}");
    rig.call(
        Store::Notes,
        "save",
        serde_json::json!({"folder": "", "title": "Shared", "body": "blind"}),
    )
    .expect_err("a save that names no version replaced whatever was there");
    let now = rig
        .call(Store::Notes, "read", serde_json::json!({"folder": "", "title": "Shared"}))
        .unwrap();
    assert_eq!(now["body"], "first\none");
}
