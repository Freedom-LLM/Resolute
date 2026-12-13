#[path = "common/reads.rs"]
mod reads;

#[path = "common/source.rs"]
mod source;

use std::path::PathBuf;

fn src_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src")
}

fn rust_files(dir: &std::path::Path, out: &mut Vec<PathBuf>) {
    for entry in reads::absent_or_list(dir) {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn product_source() -> String {
    let mut files = Vec::new();
    rust_files(&src_root(), &mut files);
    files.sort();
    let mut out = String::new();
    for path in &files {
        let text = reads::must_read(path);
        out.push_str(&source::strip_test_blocks(&text));
        out.push('\n');
    }
    out
}

fn declared_fields() -> Vec<String> {
    let text = std::fs::read_to_string(src_root().join("events/mod.rs"))
        .expect("the event module is readable");
    let start = text
        .find("pub struct Context {")
        .expect("the event context is a struct in events/mod.rs");
    let body = &text[start..];
    let end = body.find("\n}").expect("the struct closes");
    body[..end]
        .lines()
        .skip(1)
        .filter_map(|line| line.trim().strip_prefix("pub "))
        .filter_map(|line| line.split(':').next())
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .collect()
}

fn stamped(field: &str, source: &str) -> bool {
    source.contains(&format!("context.{field} ="))
}

#[test]
fn the_context_struct_is_the_one_this_gate_reads() {
    let fields = declared_fields();
    assert!(
        fields.len() >= 5,
        "only {} contextual fields were parsed out of the event context, so the walk \
         is reading the wrong thing: {fields:?}",
        fields.len()
    );
    for expected in ["model_id", "license_class", "action_class", "gate"] {
        assert!(
            fields.iter().any(|f| f == expected),
            "`{expected}` is not among the contextual fields this walk found: {fields:?}"
        );
    }
}

#[test]
fn every_contextual_field_is_stamped() {
    let source = product_source();
    let unwritten: Vec<String> = declared_fields()
        .into_iter()
        .filter(|field| !stamped(field, &source))
        .collect();

    assert!(
        unwritten.is_empty(),
        "these fields ride on every event the product writes and nothing in the \
         product sets one, so a reader finds them absent from every line and the \
         documentation that describes them describes a shape no log carries:\n  {}",
        unwritten.join("\n  ")
    );
}

#[test]
fn control_a_field_the_product_does_not_set_is_reported() {
    let source = "let x = 1;\nevent.context.model_id = None;\n";
    assert!(stamped("model_id", source));
    assert!(
        !stamped("license_class", source),
        "the walk finds a field nothing in the text sets, so every assertion above \
         is vacuous"
    );
}

#[test]
fn a_turn_carries_the_model_that_served_it_and_the_license_it_holds() {
    let dir = resolute::storage::scratch::root().join(format!(
        "event-context-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let layout = resolute::storage::Layout::at(&dir);
    let _ = resolute::storage::tree::ensure(&layout);

    let mut session = resolute::session::live::LiveSession::start(
        &layout,
        resolute::storage::perms::Policy::default(),
        4096,
        &dir.display().to_string(),
        "vendor/model",
        serde_json::Map::new(),
        None,
        None,
        None,
        None,
    )
    .expect("a session to write into");

    session.set_serving_model(
        Some("vendor/model"),
        Some(resolute::events::LicenseClass::PermissiveReviewed),
    );
    session.set_gate(Some("SCOPE"));
    session
        .user_msg("what does this project build?")
        .expect("a message");
    session
        .model_turn(Some("It builds a CLI."), &[], "stop", None, None, false, 0)
        .expect("a model turn");

    let events = session.events();
    let asked = events
        .iter()
        .find(|event| event.event_type == "user_msg")
        .expect("the message is in the log");
    assert_eq!(asked.context.model_id, None, "a message the operator typed was stamped with a model: {asked:#?}");
    assert_eq!(asked.context.license_class, None, "{asked:#?}");
    assert_eq!(asked.context.gate.as_deref(), Some("SCOPE"), "the gate is context for every event: {asked:#?}");
    let carried: Vec<&resolute::events::Event> = events
        .iter()
        .filter(|event| event.event_type == "model_turn")
        .collect();
    assert_eq!(carried.len(), 1, "{events:#?}");
    assert_eq!(carried[0].context.model_id.as_deref(), Some("vendor/model"));
    assert_eq!(
        carried[0].context.license_class,
        Some(resolute::events::LicenseClass::PermissiveReviewed)
    );
    assert_eq!(carried[0].context.gate.as_deref(), Some("SCOPE"));

    let line = carried[0].to_json();
    assert!(
        line.contains("\"license_class\":\"permissive-reviewed\""),
        "{line}"
    );
    assert!(line.contains("\"model_id\":\"vendor/model\""), "{line}");
    assert!(line.contains("\"gate\":\"SCOPE\""), "{line}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn control_a_session_that_names_no_model_leaves_the_field_out_rather_than_null() {
    let dir = resolute::storage::scratch::root().join(format!(
        "event-context-bare-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let layout = resolute::storage::Layout::at(&dir);
    let _ = resolute::storage::tree::ensure(&layout);

    let mut session = resolute::session::live::LiveSession::start(
        &layout,
        resolute::storage::perms::Policy::default(),
        4096,
        &dir.display().to_string(),
        "unconfigured",
        serde_json::Map::new(),
        None,
        None,
        None,
        None,
    )
    .expect("a session to write into");
    session
        .user_msg("nothing is serving yet")
        .expect("a message");

    let events = session.events();
    let bare = events
        .iter()
        .find(|event| event.event_type == "user_msg")
        .expect("the message is in the log");
    assert_eq!(bare.context.model_id, None);
    assert_eq!(bare.context.license_class, None);
    assert_eq!(bare.context.gate, None);
    let line = bare.to_json();
    assert!(!line.contains("model_id"), "{line}");
    assert!(!line.contains("license_class"), "{line}");
    assert!(!line.contains("null"), "{line}");

    let _ = std::fs::remove_dir_all(&dir);
}

fn an_installed_model(id: &str, license: &str) -> resolute::gateway::store::Entry {
    let body = format!(
        "[model]\nid = \"{id}\"\nname = \"Probe\"\nbackend = \"llama_cpp\"\n\
         license_class = \"{license}\"\n[connection]\nconfig_key = \"local_llama\"\n\
         [context]\nwindow = 32768\n[capabilities]\ninstruction_tier = \"medium\"\n"
    );
    let (manifest, _) = resolute::gateway::manifest::parse("<probe>", &body)
        .unwrap_or_else(|err| panic!("the probe manifest must parse: {err:?}"));
    resolute::gateway::store::Entry {
        manifest,
        dir: PathBuf::from("<probe>"),
    }
}

#[test]
fn one_rule_answers_which_license_a_model_carries() {
    let installed = vec![an_installed_model("vendor/named", "own")];
    let empty = resolute::gateway::registry::Overrides::empty();

    assert_eq!(
        resolute::gateway::registry::license_class_of(&installed, &empty, "vendor/named", None),
        resolute::events::LicenseClass::Own,
        "the class an operator set on the model is not the class the log records"
    );
    assert_eq!(
        resolute::gateway::registry::license_class_of(&installed, &empty, "vendor/unheard-of", None),
        resolute::events::LicenseClass::Proprietary,
        "a model this build does not recognize is not treated as the most restrictive"
    );
    assert_eq!(
        resolute::gateway::registry::license_class_of(&[], &empty, "vendor/named", None),
        resolute::events::LicenseClass::Proprietary,
        "with nothing installed the answer comes from the registry, and this one is \
         not in it"
    );
}
