use std::collections::BTreeMap;
use std::path::Path;

pub const PINS_FILE: &str = "pins.toml";

pub fn pins_in(skills_root: &Path) -> BTreeMap<String, String> {
    pins_or_why(skills_root).unwrap_or_default()
}

pub fn pins_or_why(skills_root: &Path) -> Result<BTreeMap<String, String>, String> {
    let at = skills_root.join(PINS_FILE);
    let unread = |why: String| {
        format!(
            "{} cannot be read ({why}), so no pin in it decides which version of a skill is \
             used, and a new pin is not written over it. Fix or remove the file.",
            at.display()
        )
    };
    let text = match crate::storage::atomic::read_regular_text(&at) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(err) => return Err(unread(err.to_string())),
    };
    let doc = text
        .parse::<toml_edit::DocumentMut>()
        .map_err(|err| unread(err.to_string().lines().next().unwrap_or("").to_string()))?;
    let Some(item) = doc.get("pins") else {
        return Ok(BTreeMap::new());
    };
    let pins = item
        .as_table_like()
        .ok_or_else(|| unread("[pins] is not a table".to_string()))?;
    pins.iter()
        .map(|(name, version)| match version.as_str() {
            Some(v) => Ok((name.to_string(), v.to_string())),
            None => Err(unread(format!("the pin for `{name}` is not a version written as text"))),
        })
        .collect()
}

fn write_pins(skills_root: &Path, pins: &BTreeMap<String, String>) -> std::io::Result<()> {
    let mut doc = toml_edit::DocumentMut::new();
    let mut table = toml_edit::Table::new();
    for (name, version) in pins {
        table.insert(name, toml_edit::value(version.as_str()));
    }
    doc.insert("pins", toml_edit::Item::Table(table));
    std::fs::create_dir_all(skills_root)?;
    crate::storage::atomic::write_replace(
        &skills_root.join(PINS_FILE),
        doc.to_string().as_bytes(),
        crate::storage::perms::Policy::default(),
        crate::storage::perms::Class::Data,
    )
}

fn held_across_the_change(skills_root: &Path) -> std::io::Result<crate::storage::lock::Guard> {
    std::fs::create_dir_all(skills_root)?;
    let guard = crate::storage::lock::exclusive(&skills_root.join(PINS_FILE));
    if !guard.was_taken() {
        return Err(std::io::Error::new(
            guard.refused_kind(),
            format!(
                "the pins in {} could not be locked, so another writer's change could be \
                 taken back; nothing was written",
                skills_root.join(PINS_FILE).display()
            ),
        ));
    }
    Ok(guard)
}

pub fn pin_version(skills_root: &Path, name: &str, version: &str) -> std::io::Result<()> {
    let _guard = held_across_the_change(skills_root)?;
    let mut pins = pins_or_why(skills_root).map_err(std::io::Error::other)?;
    pins.insert(name.to_string(), version.to_string());
    write_pins(skills_root, &pins)
}

pub fn unpin_version(skills_root: &Path, name: &str) -> std::io::Result<bool> {
    let _guard = held_across_the_change(skills_root)?;
    let mut pins = pins_or_why(skills_root).map_err(std::io::Error::other)?;
    let held = pins.remove(name).is_some();
    if held {
        write_pins(skills_root, &pins)?;
    }
    Ok(held)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pin_is_kept_and_released() {
        let root = crate::storage::scratch::root().join(format!("skill-pins-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        pin_version(&root, "pdf-fill", "1.2.0").unwrap();
        pin_version(&root, "notes", "0.3.0").unwrap();
        assert_eq!(pins_in(&root).get("pdf-fill").map(String::as_str), Some("1.2.0"));
        assert!(unpin_version(&root, "pdf-fill").unwrap());
        assert!(!unpin_version(&root, "pdf-fill").unwrap(), "a second release found a pin");
        assert_eq!(pins_in(&root).len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_pins_file_that_does_not_read_is_refused_and_not_written_over() {
        let root = crate::storage::scratch::root().join(format!("skill-pins-torn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let torn = "[pins]\npdf-fill = \"1.2.0\"\nnotes = \"0.3";
        std::fs::write(root.join(PINS_FILE), torn).unwrap();
        let refused = pin_version(&root, "other", "2.0.0");
        let after = std::fs::read_to_string(root.join(PINS_FILE)).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        assert!(refused.is_err(), "a pin was written over a pins file that does not read");
        assert_eq!(after, torn, "the operator's pins were written over");
        assert!(
            refused.unwrap_err().to_string().contains(PINS_FILE),
            "the refusal does not name the file it could not read"
        );
    }

    #[test]
    fn a_pin_that_is_not_text_is_named_rather_than_dropped() {
        let root = crate::storage::scratch::root().join(format!("skill-pins-kind-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(PINS_FILE), "[pins]\npdf-fill = 1.2\nnotes = \"0.3.0\"\n").unwrap();
        let read = pins_or_why(&root);
        let _ = std::fs::remove_dir_all(&root);
        let why = read.expect_err("a pin written as a number was read as no pin");
        assert!(why.contains("pdf-fill"), "{why}");
    }
}

#[cfg(test)]
mod regular_file_gate {
    use super::*;
    use crate::storage::atomic::regular_file_tests::{check, relocated};

    #[test]
    fn skill_pins_refuse_a_fifo() {
        check(b"[pins]\nexample = \"1.0.0\"\n", |path| {
            let home = path.parent().unwrap();
            relocated(path, &home.join(PINS_FILE), || pins_or_why(home).map(|pins| assert_eq!(pins.get("example").map(String::as_str), Some("1.0.0"))))
        });
    }

}
