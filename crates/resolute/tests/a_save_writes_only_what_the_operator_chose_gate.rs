#[path = "common/reads.rs"]
mod reads;

const SOURCE: &str = "dashboard/src";
const FIELDS: &str = "dashboard/src/components/SettingsFields.ts";

const SUPPLIES: &[(&str, &str)] = &[
    ("App.tsx", "'display.theme'"),
    (
        "components/SettingsConfigurations.tsx",
        "'display.chat_font'",
    ),
    (
        "components/SettingsConfigurations.tsx",
        "'display.chat_size'",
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

fn arguments_of(source: &str, at: usize) -> String {
    let tail = &source[at..];
    let mut depth = 0i32;
    for (index, ch) in tail.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return tail[..index].to_string();
                }
            }
            _ => {}
        }
    }
    tail.to_string()
}

fn takes_two(arguments: &str) -> bool {
    let mut depth = 0i32;
    for ch in arguments.chars() {
        match ch {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 1 => return true,
            _ => {}
        }
    }
    false
}

#[test]
fn a_save_is_told_what_is_already_in_effect() {
    let fields = read(FIELDS);
    assert!(
        fields.contains("export async function writeSettings(changed: Held, inUse: Held)"),
        "a save can be made without saying what is already in effect, so a page's \
         own value for a key the configuration does not hold is written as though \
         the operator had chosen it"
    );
    let writing = fields
        .split_once("export async function writeSettings(")
        .and_then(|(_, tail)| tail.split_once("reply({ type: 'setting.set'"))
        .map(|(before, _)| before.to_string())
        .expect("a save never asks the daemon to set anything");
    assert!(
        writing.contains("inUse"),
        "a save writes a field without reading what is already in effect, so a page's \
         own value for a key the configuration already holds is written again: \
         {writing}"
    );
    let written = fields
        .find("inUse[key] = value")
        .expect("a save does not take account of what it has just put in effect, so                  a field put back to the value it had when the page opened is                  dropped and the daemon keeps the one in between");
    let sent = fields
        .find("await reply({ type: 'setting.set', key, value })")
        .expect("a save sends nothing to the daemon");
    assert!(
        written > sent,
        "a save records a value as being in effect before the daemon has taken it"
    );
}

#[test]
fn every_save_the_page_makes_says_what_is_in_effect() {
    let mut checked = 0;
    for (file, source) in pages() {
        if file.ends_with("SettingsFields.ts") {
            continue;
        }
        let mut from = 0;
        while let Some(found) = source[from..].find("writeSettings(") {
            let at = from + found;
            let arguments = arguments_of(&source, at + "writeSettings".len());
            checked += 1;
            assert!(
                takes_two(&arguments),
                "the save in `{file}` does not say what is already in effect, so it \
                 writes the page's own value for a key the configuration does not \
                 hold:\n{arguments}"
            );
            from = at + "writeSettings(".len();
        }
    }
    assert!(checked >= 5, "the walk read no save the page makes");
}

#[test]
fn a_value_the_page_supplies_is_recorded_as_the_one_in_effect() {
    for (file, key) in SUPPLIES {
        let source = read(&format!("{SOURCE}/{file}"));
        let recorded = source
            .match_indices("inEffect(")
            .any(|(at, _)| arguments_of(&source, at + "inEffect".len()).contains(key));
        assert!(
            recorded,
            "`{file}` supplies its own value for `{key}` when the configuration \
             holds none and does not record it, so the next save writes it as a \
             choice the operator never made"
        );
    }
}

#[test]
fn a_page_that_reads_a_setting_records_what_it_read() {
    for file in [
        "components/SettingsGeneral.tsx",
        "components/SettingsConfigurations.tsx",
    ] {
        let source = read(&format!("{SOURCE}/{file}"));
        assert!(
            source.contains("AsRead.current =") || source.contains("asRead.current ="),
            "`{file}` never records what it read, so what it hands a save is whatever \
             it was last given rather than what the daemon holds"
        );
    }
}

#[test]
fn control_a_save_that_says_nothing_is_seen() {
    let one = "void writeSettings({ 'display.theme': theme })";
    assert!(
        !takes_two(&arguments_of(one, one.find("writeSettings").unwrap() + 13)),
        "the walk cannot see a save that says nothing about what is in effect"
    );
    let two = "void writeSettings({ 'display.theme': theme }, inUse.current)";
    assert!(
        takes_two(&arguments_of(two, two.find("writeSettings").unwrap() + 13)),
        "the walk refuses a save that does say what is in effect"
    );
}
