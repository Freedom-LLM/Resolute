#[path = "common/reads.rs"]
mod reads;

#[path = "common/source.rs"]
mod source;

use std::path::{Path, PathBuf};

const ALLOWED: &[(&str, &str)] = &[
    (
        "src/chronicle/read.rs",
        "a consistent COPY of the event log and its chain, taken for a chronicle read or \
         export and then scanned without the lock. It does not write, so an unheld lock \
         costs a copy that may catch a write in progress, and the run or export made from \
         it carries the chain verdict and the torn-tail count, so what the copy could not \
         settle is stated in the answer.",
    ),
    (
        "src/mcp/provider.rs",
        "a consistent READ of the event log to explain one event. It does not write, so \
         an unheld lock costs a read that may catch a write in progress, and the \
         explainer says so when it cannot find the event it was asked about.",
    ),
    (
        "src/cli/sessions_cmd.rs",
        "a consistent READ of the event log for `sessions verify`, whose whole output is \
         what the log and the chain say about themselves.",
    ),
];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in reads::absent_or_list(dir) {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn product_half(text: &str) -> String {
    source::strip_test_blocks(text)
}

fn guard_producers(lock_source: &str) -> Vec<String> {
    let product = product_half(lock_source);
    let returns_a_guard = regex::Regex::new(r"->\s*Guard\b").unwrap();
    let mut names = Vec::new();
    for (at, _) in product.match_indices("fn ") {
        let line_start = product[..at].rfind('\n').map_or(0, |start| start + 1);
        let before = product[line_start..at].trim();
        if before != "pub" && before != "pub(crate)" {
            continue;
        }
        let rest = &product[at + 3..];
        let Some(name) = rest.split(['(', '<']).next().map(str::trim).filter(|name| !name.is_empty()) else { continue };
        let signature = rest.split('{').next().unwrap_or_default();
        if returns_a_guard.is_match(signature) {
            names.push(name.to_string());
        }
    }
    names
}

fn the_guard_producers() -> Vec<String> {
    let lock = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/storage/lock.rs");
    guard_producers(&reads::must_read(&lock))
}

fn the_lock_spelled(product: &str) -> Vec<usize> {
    let producers = the_guard_producers();
    let imported = product.lines().any(|line| {
        let line = line.trim_start();
        line.starts_with("use ") && line.contains("lock::") && (producers.iter().any(|name| line.contains(name.as_str())) || line.contains("lock::*"))
    });
    let call = regex::Regex::new(&format!(r"\b(lock::)?({})\s*\(", producers.join("|"))).unwrap();
    call.captures_iter(product)
        .filter(|found| found.get(1).is_some() || imported)
        .filter(|found| {
            let at = found.get(0).unwrap().start();
            !product[..at].trim_end().ends_with("fn")
        })
        .map(|found| found.get(0).unwrap().start())
        .collect()
}

struct Census {
    takers: usize,
    unchecked: Vec<String>,
    excused: Vec<&'static str>,
}

fn census(root: &Path) -> Census {
    let mut files = Vec::new();
    rust_files(&root.join("src"), &mut files);
    let mut found = Census { takers: 0, unchecked: Vec::new(), excused: Vec::new() };
    for path in &files {
        let relative = path
            .strip_prefix(root)
            .unwrap_or(path)
            .display()
            .to_string();
        if relative == "src/storage/lock.rs" {
            continue;
        }
        let text = reads::must_read(path);
        let product = product_half(&text);
        for offset in the_lock_spelled(&product) {
            found.takers += 1;
            let line_start = product[..offset].rfind('\n').map_or(0, |at| at + 1);
            let bound = product[line_start..offset]
                .trim()
                .strip_prefix("let ")
                .and_then(|rest| rest.split(['=', ':']).next())
                .map(|name| name.trim().to_string());
            let checked = bound.as_deref().is_some_and(|name| {
                !name.starts_with('_') && product[offset..].contains(&format!("{name}.was_taken()"))
            });
            if checked {
                continue;
            }
            match ALLOWED.iter().find(|(file, _)| *file == relative) {
                Some((file, _)) => found.excused.push(file),
                None => found.unchecked.push(format!(
                    "{relative}:{}",
                    product[..offset].lines().count() + 1
                )),
            }
        }
    }
    found
}

#[test]
fn every_function_of_the_lock_module_that_hands_back_a_guard_is_read() {
    let planted = "pub fn exclusive(path: &Path) -> Guard {\n}\npub(crate) fn held_for_a_while(\n    path: &Path,\n    wait: Duration,\n) -> Guard {\n}\npub fn lock_name_of(name: &str) -> String {\n}\nfn hold_opened(file: File) -> Guard {\n}\n";
    assert_eq!(guard_producers(planted), ["exclusive", "held_for_a_while"], "the guard producers were not read from the module's own signatures");
    let producers = the_guard_producers();
    for known in ["exclusive", "exclusive_within", "exclusive_opened"] {
        assert!(producers.iter().any(|name| name == known), "storage::lock hands back a guard from `{known}` and the census does not read it: {producers:?}");
    }
}

#[test]
fn every_spelling_of_the_lock_is_seen_and_an_unchecked_guard_is_named() {
    let root = resolute::storage::scratch::root().join(format!("lock-guard-plant-{}", resolute::session::live::new_id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src/planted")).unwrap();
    let plants = [
        ("within", "fn a() {\n    let _held = crate::storage::lock::exclusive_within(&p, d);\n    write();\n}\n"),
        ("plain", "fn a() {\n    let held = lock::exclusive(&p);\n    write();\n}\n"),
        ("bare", "use crate::storage::lock::exclusive_within;\nfn a() {\n    let held = exclusive_within(&p, d);\n    write();\n}\n"),
        ("unbound", "fn a() {\n    lock::exclusive_within(&p, d);\n}\n"),
        ("opened", "fn a() {\n    let _g = crate::storage::lock::exclusive_opened(f, &p);\n    write();\n}\n"),
    ];
    for (name, body) in plants {
        std::fs::write(root.join(format!("src/planted/{name}.rs")), body).unwrap();
    }
    std::fs::write(
        root.join("src/planted/checked.rs"),
        "fn a() {\n    let held = crate::storage::lock::exclusive_within(&p, d);\n    if !held.was_taken() { return; }\n}\n",
    )
    .unwrap();
    std::fs::write(root.join("src/planted/another.rs"), "fn exclusive(x: u8) {}\nfn b() { exclusive(1); }\n").unwrap();
    let found = census(&root);
    let _ = std::fs::remove_dir_all(&root);
    for (name, _) in plants {
        assert!(
            found.unchecked.iter().any(|site| site.starts_with(&format!("src/planted/{name}.rs:"))),
            "a guard taken as `{name}` and never asked whether it was taken was not named: {:?}",
            found.unchecked
        );
    }
    assert!(
        !found.unchecked.iter().any(|site| site.starts_with("src/planted/checked.rs") || site.starts_with("src/planted/another.rs")),
        "a checked guard, or a function of the same name that is not the lock, was named: {:?}",
        found.unchecked
    );
    assert_eq!(found.takers, 6, "the census counted {} takers among the six planted lock calls", found.takers);
}

#[test]
fn no_call_site_of_the_lock_discards_whether_it_was_taken() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    rust_files(&root.join("src"), &mut files);
    assert!(files.len() > 100, "the crate was not walked");
    let Census { takers, unchecked, excused } = census(root);

    assert!(
        takers >= 20,
        "{takers} direct callers of the lock were found and there were twenty. A \
         caller reached through a helper is invisible to this walk, so a drop here means \
         either a site went away or one moved behind a function and stopped being read \
         at all"
    );
    assert!(
        unchecked.is_empty(),
        "\n\nThese take the lock and never ask whether they got it:\n\n  {}\n\n\
         A guard that was not taken is indistinguishable from one that was, so the write \
         that follows is not serialized and nothing says so. Either read `was_taken()` \
         and say what an unheld lock costs there, or add the file to ALLOWED with the \
         reason it costs nothing.\n",
        unchecked.join("\n  ")
    );
    for (file, reason) in ALLOWED {
        assert!(
            !reason.trim().is_empty(),
            "{file} is excused with no reason written down"
        );
        assert!(
            excused.contains(file),
            "{file} is excused from this gate and no longer takes the lock without \
             checking, so the row excuses nothing. Delete it."
        );
    }
}
