use std::path::PathBuf;

pub const FILE: &str = "identity.md";

pub const MOST_CHARS: usize = 8000;

pub const HEADING: &str = "# Identity (identity.md)\nThe operator's standing word on who you are and how you work, loaded into every session. Follow it unless the operator says otherwise. The operator edits it in Settings, General; when the operator asks you to change it, use the memory tool's `identity` action with the whole new text.";

pub fn path(layout: &crate::storage::Layout) -> PathBuf {
    layout.root().join(FILE)
}

fn checked_text(layout: &crate::storage::Layout, text: &str) -> Result<(), String> {
    let config = crate::config::load_for_the_daemon(layout.root()).map_err(|_| "Identity text is withheld because its secret policy cannot be read. Run `resolute config check` and repair the configuration before reading or saving identity.md.".to_string())?;
    let redactor = crate::sandbox::redaction::from_config(Some(&config));
    if redactor.survives(text).is_some() {
        return Err("Identity text is withheld because it contains a secret. Remove the credential from identity.md using the operator's own editor, keep credentials in the secrets file, then retry. Nothing was saved by this request.".into());
    }
    Ok(())
}

pub fn read(layout: &crate::storage::Layout) -> Result<String, String> {
    match crate::storage::atomic::read_regular_text(path(layout)) {
        Ok(text) => { checked_text(layout, &text)?; Ok(text) },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(err) => Err(format!(
            "{} could not be read ({err}), so this session starts without it. The operator makes it a readable file again, or saves it from Settings, General.",
            path(layout).display()
        )),
    }
}

pub fn write(layout: &crate::storage::Layout, text: &str) -> Result<(), String> {
    checked_text(layout, text)?;
    let chars = text.chars().count();
    if chars > MOST_CHARS {
        return Err(format!(
            "identity.md was not saved: it runs to {chars} characters, past its limit of {MOST_CHARS}, and the whole file loads into every session. Shorten it."
        ));
    }
    let at = path(layout);
    let held = std::fs::metadata(&at).map_or(0, |held| held.len());
    let _kept_free = crate::sandbox::disk::reserve_write(&at, text.len() as u64 + held, None)
        .map_err(|err| format!("identity.md was not saved: {err}"))?;
    crate::storage::atomic::write_replace(
        &at,
        text.as_bytes(),
        crate::storage::perms::Policy::configured_for_operator(),
        crate::storage::perms::Class::Data,
    )
    .map_err(|err| format!("{} could not be saved: {err}", at.display()))
}

pub const STORE: &str = "identity";

pub fn dispatch(layout: &crate::storage::Layout, action: &str, args: &serde_json::Map<String, serde_json::Value>) -> Result<serde_json::Value, String> {
    match action {
        "get" => read(layout).map(|text| serde_json::json!({ "text": text, "file": path(layout).display().to_string(), "most_chars": MOST_CHARS })),
        "set" => {
            let text = args.get("text").and_then(serde_json::Value::as_str).ok_or("Send the identity as `text`.")?;
            write(layout, text).map(|()| serde_json::json!({ "saved": true, "text": text }))
        }
        other => Err(format!("`{other}` is not something done to identity.md. Ask to get or set it.")),
    }
}

pub fn section(layout: &crate::storage::Layout) -> Option<String> {
    match read(layout) {
        Ok(text) if text.trim().is_empty() => None,
        Ok(text) => Some(format!("{HEADING}\n\n{}", text.trim())),
        Err(why) => Some(format!("{HEADING}\n\n{why}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(tag: &str) -> crate::storage::Layout {
        let root = crate::storage::scratch::root().join(format!("identity-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        crate::storage::Layout::at(&root)
    }

    #[test]
    fn an_identity_is_kept_whole_and_one_past_its_limit_is_refused_and_leaves_the_old_one() {
        let layout = layout("kept");
        let before = section(&layout);
        write(&layout, "Your name is Spark.\nRole: research assistant.").unwrap();
        let after = section(&layout);
        let refused = write(&layout, &"x".repeat(MOST_CHARS + 1));
        let still = read(&layout);
        let _ = std::fs::remove_dir_all(layout.root());
        assert_eq!(before, None, "an install with no identity file loads an empty one");
        assert!(after.is_some_and(|text| text.ends_with("Your name is Spark.\nRole: research assistant.")), "the identity is not loaded whole");
        assert!(refused.unwrap_err().contains("past its limit"), "an identity past the limit was saved");
        assert_eq!(still.unwrap(), "Your name is Spark.\nRole: research assistant.", "a refused save changed the identity");
    }

    #[test]
    fn an_identity_is_not_saved_past_the_disk_reserve_and_the_old_one_stays() {
        let layout = layout("reserve");
        write(&layout, "Your name is Spark.").expect("the control failed: an identity was refused with space to spare");
        let space = crate::sandbox::disk::free_space_for_this_thread(|_| Some(1024 * 1024));
        let refused = write(&layout, "Your name is Ember.");
        drop(space);
        let still = read(&layout);
        let _ = std::fs::remove_dir_all(layout.root());
        let refused = refused.expect_err("an identity was saved past the disk reserve");
        assert!(refused.contains("not saved") && refused.contains("free space"), "the refusal does not say what was kept back and how to fix it: {refused}");
        assert_eq!(still.unwrap(), "Your name is Spark.", "a refused save changed the identity");
    }

    #[test]
    fn settings_reads_and_saves_identity_md_as_plain_text() {
        let layout = layout("settings");
        let empty = dispatch(&layout, "get", &serde_json::Map::new()).unwrap();
        let mut args = serde_json::Map::new();
        args.insert("text".into(), serde_json::json!("Name: Spark\nPersonality: dry, brief."));
        let saved = dispatch(&layout, "set", &args);
        let back = dispatch(&layout, "get", &serde_json::Map::new()).unwrap();
        let wrong = dispatch(&layout, "drop", &serde_json::Map::new());
        let _ = std::fs::remove_dir_all(layout.root());
        assert_eq!(empty["text"], "", "a fresh install reads an identity nobody wrote");
        assert!(empty["file"].as_str().unwrap().ends_with("identity.md"), "the page is not told where the file is: {empty}");
        assert_eq!(saved.unwrap()["saved"], true);
        assert_eq!(back["text"], "Name: Spark\nPersonality: dry, brief.", "what Settings saved is not what it reads back");
        assert!(wrong.unwrap_err().contains("get or set"), "an unknown action is not refused in words");
    }
}
