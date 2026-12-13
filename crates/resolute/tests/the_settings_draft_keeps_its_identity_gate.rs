#[path = "common/reads.rs"]
mod reads;

const PANEL: &str = "dashboard/src/components/SettingsPanel.tsx";
const APP: &str = "dashboard/src/App.tsx";
const OPENS: &str = "<SettingsPanel";
const PROP: &str = "onDirty={";

fn repository_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate sits two directories below the repository root")
        .to_path_buf()
}

fn braced(text: &str, from: usize) -> Option<String> {
    let open = text[from..].find('{')? + from;
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut at = open;
    while at < bytes.len() {
        match bytes[at] {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(text[open + 1..at].trim().to_string());
                }
            }
            _ => {}
        }
        at += 1;
    }
    None
}

fn is_a_name(held: &str) -> bool {
    !held.is_empty()
        && held
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
        && !held.starts_with(|c: char| c.is_ascii_digit())
}

#[test]
fn the_draft_a_settings_field_reads_keeps_its_identity_between_renders() {
    let root = repository_root();
    let panel = reads::must_read(&root.join(PANEL));

    assert!(
        panel.contains("const draft: Draft = useMemo("),
        "`{PANEL}` builds the draft afresh on every render, so every field \
         reading it is re-rendered and any field holding part of it in a \
         dependency list runs its effect again, discarding what the operator \
         was typing"
    );
    assert!(
        panel.contains("const register = useCallback("),
        "`{PANEL}` hands down a register that changes identity between renders"
    );

    let app = reads::must_read(&root.join(APP));
    let opened = app
        .find(OPENS)
        .unwrap_or_else(|| panic!("`{APP}` opens no `{OPENS}`, so this walk holds nothing"));
    let prop = app[opened..]
        .find(PROP)
        .unwrap_or_else(|| panic!("`{APP}` gives `{OPENS}` no `{PROP}` to read"))
        + opened;
    let held = braced(&app, prop).expect("the prop closes its braces");

    assert!(
        is_a_name(&held),
        "`{APP}` gives the settings panel a callback built in place, which is a \
         different function on every render and carries that instability into \
         every field below it. What it gives: {held}"
    );

    let bound = format!("const {held} = useCallback(");
    assert!(
        app.contains(&bound),
        "`{APP}` passes `{held}` by name and binds it to a function built afresh \
         on every render, so naming it changes nothing below"
    );
}

#[test]
fn control_the_walk_tells_a_name_from_a_callback_built_in_place() {
    for built in [
        "() => setSettingsDirty(true)",
        "() => {\n  setSettingsDirty(true)\n}",
        "function () { go() }",
    ] {
        let source = format!("<SettingsPanel onDirty={{{built}}} />");
        let at = source.find(PROP).expect("the planted prop");
        let held = braced(&source, at).expect("the planted prop closes");
        assert!(
            !is_a_name(&held),
            "the walk reads a callback built in place as a name, so it would pass \
             over the defect it exists for: {held}"
        );
    }

    for named in ["markSettingsDirty", "handlers.dirty"] {
        let source = format!("<SettingsPanel onDirty={{{named}}} />");
        let at = source.find(PROP).expect("the planted prop");
        let held = braced(&source, at).expect("the planted prop closes");
        assert!(
            is_a_name(&held),
            "the walk reads a name as something built in place, so it would fail \
             on source that is right: {held}"
        );
    }
}
