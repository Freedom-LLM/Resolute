#[path = "common/reads.rs"]
mod reads;

#[path = "common/source.rs"]
mod source;

use std::path::{Path, PathBuf};

const WALLS_LEFT: usize = 31;

const A_WAY_FORWARD: &[&str] = &[
    "Run ", "Set ", "Add ", "Remove ", "Fix ", "Choose ", "Use ", "Start ", "Stop ", "Put ",
    "Open ", "Point ", "Give ", "Try ", "Clear ", "Delete ", "Copy ", "Rename ", "Attach ",
    "Pick ", "Shorten ", "Reduce ", "Write ", "Move ", "Ask ", "Mount ", "Restart ", "Install ",
    "try again", "is what changes it", "again.",
];

fn says_what_to_do(said: &str) -> bool {
    said.contains('`') || A_WAY_FORWARD.iter().any(|way| said.contains(way))
}

fn product_sources() -> Vec<(String, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    collect(&root, &mut files);
    files.sort();
    files
        .iter()
        .filter_map(|path| {
            let rel = path.strip_prefix(&root).ok()?.display().to_string();
            Some((rel, source::strip_test_blocks(&reads::must_read(path))))
        })
        .collect()
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in reads::absent_or_list(dir) {
        let path = entry.path();
        if path.is_dir() {
            collect(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn literal_after(text: &str, from: usize) -> Option<String> {
    let bytes = text.as_bytes();
    let mut i = text[from..].find('(')? + from + 1;
    while i < bytes.len() && (bytes[i] as char).is_whitespace() {
        i += 1;
    }
    if text[i..].starts_with("format!") {
        i += text[i..].find('"')?;
    }
    if bytes.get(i) != Some(&b'"') {
        return None;
    }
    i += 1;
    let mut out = String::new();
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if bytes.get(i + 1) == Some(&b'\n') => {
                i += 2;
                while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
                    i += 1;
                }
            }
            b'\\' => {
                out.push(' ');
                i += 2;
            }
            b'"' => return Some(out),
            other => {
                out.push(other as char);
                i += 1;
            }
        }
    }
    None
}

fn refusals_in(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for opener in ["Refusal::of_the_caller", "Refusal::of_the_daemon"] {
        let mut from = 0usize;
        while let Some(hit) = text[from..].find(opener) {
            let at = from + hit;
            if let Some(said) = literal_after(text, at + opener.len()) {
                found.push(said);
            }
            from = at + opener.len();
        }
    }
    found
}

#[test]
fn no_more_refusals_leave_the_operator_with_a_wall_than_there_were() {
    let sources = product_sources();
    assert!(
        sources.len() > 100,
        "the walk read {} files, so a count of nothing proves nothing",
        sources.len()
    );

    let mut said = 0usize;
    let mut walls: Vec<String> = Vec::new();
    for (rel, text) in &sources {
        for refusal in refusals_in(text) {
            said += 1;
            if !says_what_to_do(&refusal) {
                walls.push(format!("{rel}: {}", refusal.chars().take(90).collect::<String>()));
            }
        }
    }

    assert!(
        said >= 50,
        "the walk found only {said} refusal literals, so it is no longer reading the \
         constructor it is named for and its count means nothing"
    );
    assert!(
        walls.len() <= WALLS_LEFT,
        "{} refusals name neither a command, a key, a file nor an action the operator \
         can take, above the {WALLS_LEFT} that were counted when this was written. A \
         refusal that says only what failed leaves the operator with a wall. THIS IS A \
         BRAKE, NOT A MEASURE: the number that is left is not a to-do list and reaching \
         zero is not the goal - the goal is that it never goes up:\n  {}",
        walls.len(),
        walls.join("\n  ")
    );
}

#[test]
fn control_the_reader_can_tell_a_way_forward_from_a_wall() {
    assert!(
        !says_what_to_do("{} cannot be written: {err}"),
        "the reader calls a bare failure a way forward, so its count of walls is low \
         for a reason that has nothing to do with the product"
    );
    assert!(
        !says_what_to_do("There is no session {id} on this machine."),
        "a statement of absence with no next step reads as a way forward"
    );
    assert!(
        says_what_to_do("Removing that value and starting a new session is what changes it."),
        "the reader cannot see a way forward written in plain words"
    );
    assert!(
        says_what_to_do("Fix the file or its permissions and run `resolute config check`."),
        "the reader cannot see a named command"
    );
}

#[test]
fn control_the_walk_finds_a_refusal_put_in_front_of_it() {
    let planted = "let _ = Refusal::of_the_daemon(\"a wall with no way past it\");";
    assert_eq!(
        refusals_in(planted),
        vec!["a wall with no way past it".to_string()],
        "the walk cannot see a refusal even when one is put in front of it, so its \
         silence over the tree says nothing"
    );
    let wrapped = "Refusal::of_the_caller(format!(\n    \"the {thing} is gone. Run `x`.\"\n))";
    assert_eq!(
        refusals_in(wrapped),
        vec!["the {thing} is gone. Run `x`.".to_string()],
        "a refusal built with format! is invisible to the walk, and most of them are"
    );
}
