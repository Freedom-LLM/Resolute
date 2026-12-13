#[path = "common/reads.rs"]
mod reads;

use resolute::storage::perms::Policy;
use resolute::storage::schedule::{Draft, Schedule};

const STORES: &str = "crates/resolute/src/daemon/stores.rs";

fn repository_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate sits two directories below the repository root")
        .to_path_buf()
}

fn scratch(tag: &str) -> std::path::PathBuf {
    let dir = resolute::storage::scratch::root().join(format!(
        "occurrence-fields-{tag}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a working directory");
    dir
}

fn body_between(source: &str, opener: &str, closer: &str) -> String {
    let start = source
        .find(opener)
        .unwrap_or_else(|| panic!("`{STORES}` carries no `{opener}`"));
    let rest = &source[start..];
    let end = rest
        .find(closer)
        .unwrap_or_else(|| panic!("`{opener}` in `{STORES}` never reaches `{closer}`"));
    rest[..end].to_string()
}

#[test]
fn an_occurrence_carries_the_fields_an_event_was_created_with() {
    let dir = scratch("carry");
    let store = Schedule::at(&dir, Policy::default()).expect("a schedule");
    let starts_at = 1_800_000_000;
    let id = store
        .create(&Draft {
            title: "A thing".into(),
            location: "The barn".into(),
            notes: "bring boots".into(),
            color: "".into(),
            starts_at,
            duration_secs: 1800,
            all_day: false,
            repeat: "never".into(),
            reminder_secs: Some(600),
            zone: String::new(),
        })
        .expect("the event is created");

    let found = store
        .in_range(starts_at - 86_400, starts_at + 86_400)
        .expect("the range is readable");
    let occurrence = found
        .iter()
        .find(|held| held.event_id == id)
        .unwrap_or_else(|| panic!("the event is not in its own range: {found:#?}"));

    assert_eq!(
        occurrence.location, "The barn",
        "an occurrence does not carry the location its event was created with, so a \
         form filled from one shows the field empty and saving it writes the empty \
         value back"
    );
    assert_eq!(
        occurrence.reminder_secs,
        Some(600),
        "an occurrence does not carry the reminder its event was created with, so an \
         edit that changes only the time switches the reminder off"
    );
    assert_eq!(
        occurrence.duration_secs, 1800,
        "an occurrence does not carry how long its event lasts, so an edit that \
         changes only the time resets the length to whatever the default is"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn every_field_an_update_writes_is_one_the_reply_it_is_filled_from_carries() {
    let source = reads::must_read(&repository_root().join(STORES));
    let draft = body_between(
        &source,
        "let draft = |args: &Map<String, Value>| -> Result<schedule::Draft",
        "\n    let out =",
    );
    let occurrence = body_between(&source, "fn occurrence_json(", "\nfn now_secs");

    let mut written = Vec::new();
    for piece in draft.split("args, \"").skip(1) {
        if let Some(key) = piece.split('"').next() {
            written.push(key.to_string());
        }
    }
    for piece in draft.split("args.get(\"").skip(1) {
        if let Some(key) = piece.split('"').next() {
            written.push(key.to_string());
        }
    }
    written.sort();
    written.dedup();
    assert!(
        written.len() >= 8,
        "the walk read {} fields out of the update, which is too few to be reading \
         it at all: {written:?}",
        written.len()
    );

    for key in &written {
        assert!(
            occurrence.contains(&format!("\"{key}\"")),
            "an update writes `{key}` and the reply a form is filled from does not \
             carry it, so editing any other field writes `{key}` away"
        );
    }

    let _ = std::fs::remove_dir_all(scratch("unused"));
}

#[test]
fn control_the_walk_sees_a_field_the_reply_does_not_carry() {
    let source = reads::must_read(&repository_root().join(STORES));
    let occurrence = body_between(&source, "fn occurrence_json(", "\nfn now_secs");
    assert!(
        !occurrence.contains("\"created_at\""),
        "the walk above is aimed at a body that carries every field there is, so it \
         could not tell a missing one from a present one"
    );
}
