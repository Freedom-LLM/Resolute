use std::path::{Path, PathBuf};

const FOLDS: &[(&str, &str)] = &[
    (
        "unwrap_or_default()",
        "a read that fails answers with the empty document, and an assertion that \
         something is absent from it passes",
    ),
    (
        "let Ok(",
        "a read that fails takes the else branch, which returns the empty answer \
         the caller then treats as evidence",
    ),
    (
        "if let Ok(",
        "a read that fails skips the block, so the file drops out of what was \
         scanned and the scan reports on a tree it did not read",
    ),
    (
        ".ok()",
        "a read that fails becomes None, which the caller drops rather than reports",
    ),
    (
        "is_ok_and(",
        "a read that fails answers false, which reads as `the thing is not in it`",
    ),
    (
        ".flatten()",
        "an entry of a listing that cannot be read is dropped, and what is left \
         is reported as the whole directory",
    ),
];

const READS: &[&str] = &[
    "fs::read_to_string(",
    "fs::read(",
    "fs::read_dir(",
    "read_regular(",
    "read_regular_text(",
    "File::open(",
];

const THE_READER: &str = "common/reads.rs";

struct Allowed {
    file: &'static str,
    fragment: &'static str,
    because: &'static str,
}

const ALLOWED: &[Allowed] = &[
    Allowed {
        file: "daemon_process_table_gate.rs",
        fragment: "std::fs::read_dir(&self.root)",
        because: "a fixture putting the permissions back before it deletes its own \
                  scratch tree decides nothing",
    },
    Allowed {
        file: "daemon_child_process_gate.rs",
        fragment: "std::fs::read_dir(self.home())",
        because: "a listing built only as the text of a timeout panic, where the \
                  reason it could not be read is beside it in the same message",
    },
    Allowed {
        file: "seccomp_filter.rs",
        fragment: "std::fs::read(&path)",
        because: "a probe inside a child process, where an unreadable file answers \
                  that the sandbox did not block, which is the refusing direction",
    },
    Allowed {
        file: "egress_namespace_gate.rs",
        fragment: "if let Ok(read) = std::fs::read_to_string(&result)",
        because: "polling for a file a background job is still writing, where not \
                  yet there is the state being waited on",
    },
    Allowed {
        file: "egress_namespace_gate.rs",
        fragment: "let Ok(entries) = std::fs::read_dir(\"/proc\")",
        because: "the else branch refuses rather than answering, so nothing folds",
    },
    Allowed {
        file: "agent_memory_clear_gate.rs",
        fragment: "std::fs::read_to_string(dir.join(\"MEMORY.md\")).ok().as_deref()",
        because: "compared against Some(expected), so a read that fails is None and \
                  the assertion fails rather than passing",
    },
    Allowed {
        file: "agent_memory_clear_gate.rs",
        fragment: "std::fs::read_to_string(live.join(\"MEMORY.md\")).ok().as_deref()",
        because: "compared against Some(expected), so a read that fails is None and \
                  the assertion fails rather than passing",
    },
];

const THIS_GATE: &str = "read_fold_gate.rs";

fn tests_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests")
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let listing = std::fs::read_dir(dir).unwrap_or_else(|err| {
        panic!(
            "{} cannot be listed, so this gate is reading nothing: {err}",
            dir.display()
        )
    });
    for entry in listing {
        let entry = entry.unwrap_or_else(|err| {
            panic!("an entry under {} cannot be read: {err}", dir.display())
        });
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn relative(path: &Path) -> String {
    path.strip_prefix(tests_root())
        .unwrap_or(path)
        .display()
        .to_string()
}

fn excused(rel: &str, line: &str) -> Option<usize> {
    ALLOWED
        .iter()
        .position(|row| row.file == rel && line.contains(row.fragment))
}

fn folds_in(rel: &str, lines: &[&str], matched: &mut [usize], offenders: &mut Vec<String>) -> usize {
    let mut scanned = 0;
    for (index, line) in lines.iter().enumerate() {
        if !READS.iter().any(|read| line.contains(read)) {
            continue;
        }
        scanned += 1;
        let joined = match lines.get(index + 1) {
            Some(next) => format!("{line}\n{next}"),
            None => line.to_string(),
        };
        let Some((fold, why)) = FOLDS
            .iter()
            .find(|(fold, _)| joined.contains(fold))
            .copied()
        else {
            continue;
        };
        match excused(rel, line) {
            Some(row) => matched[row] += 1,
            None => offenders.push(format!(
                "{rel}:{}: `{fold}` on a read - {why}\n      {}",
                index + 1,
                line.trim()
            )),
        }
    }
    scanned
}

#[test]
fn a_planted_fold_through_any_reader_spelling_is_caught() {
    let planted = [
        "let text = fs::read_to_string(&path).ok();",
        "let bytes = resolute::storage::atomic::read_regular(&path).unwrap_or_default();",
        "let text = read_regular_text(&path).unwrap_or_default();",
        "if let Ok(file) = std::fs::File::open(&path) {",
    ];
    for line in planted {
        let mut matched = vec![0usize; ALLOWED.len()];
        let mut offenders = Vec::new();
        let scanned = folds_in("planted.rs", &[line], &mut matched, &mut offenders);
        assert!(scanned == 1 && offenders.len() == 1, "a read folded through `{line}` was not caught: scanned {scanned}, {offenders:?}");
    }
    let mut matched = vec![0usize; ALLOWED.len()];
    let mut offenders = Vec::new();
    folds_in("planted.rs", &["let text = reads::absent_or_read(&path);"], &mut matched, &mut offenders);
    assert!(offenders.is_empty(), "the house reader that decides absent and unreadable was taken as a fold: {offenders:?}");
    assert!(tests_root().join(THE_READER).is_file(), "{THE_READER} is gone, so the one file this gate trusts to fold reads names nothing");
}

#[test]
fn no_test_answers_a_read_it_could_not_make_with_a_value_it_then_reads_as_evidence() {
    let mut files = Vec::new();
    rust_files(&tests_root(), &mut files);
    files.sort();
    assert!(
        files.len() > 100,
        "the walk came to {} test files, so this gate is reading nothing",
        files.len()
    );

    let mut offenders: Vec<String> = Vec::new();
    let mut matched = vec![0usize; ALLOWED.len()];
    let mut scanned = 0;

    for path in &files {
        let rel = relative(path);
        if rel == THIS_GATE || rel == THE_READER {
            continue;
        }
        let text = std::fs::read_to_string(path)
            .unwrap_or_else(|err| panic!("{rel} cannot be read: {err}"));
        let lines: Vec<&str> = text.lines().collect();
        scanned += folds_in(&rel, &lines, &mut matched, &mut offenders);
    }

    assert!(
        scanned > 40,
        "the scan found {scanned} reads across the suite, so its own pattern is \
         reading nothing"
    );
    assert!(
        offenders.is_empty(),
        "a read that failed is answered with a value the caller reads as evidence. \
         Ask `common::reads` instead: an absent file is empty, an unreadable one \
         refuses.\n  {}",
        offenders.join("\n  ")
    );
    let idle: Vec<&str> = ALLOWED
        .iter()
        .zip(&matched)
        .filter(|(_, hits)| **hits == 0)
        .map(|(row, _)| row.fragment)
        .collect();
    assert!(
        idle.is_empty(),
        "a row of the table excused nothing in this scan, so it is holding open a \
         door nothing walks through:\n  {}",
        idle.join("\n  ")
    );
}

#[test]
fn every_row_of_the_table_still_names_a_read_that_is_there() {
    let mut files = Vec::new();
    rust_files(&tests_root(), &mut files);
    for row in ALLOWED {
        let path = tests_root().join(row.file);
        let text = std::fs::read_to_string(&path).unwrap_or_else(|err| {
            panic!(
                "the table excuses {} and it cannot be read, so the exemption \
                 outlived the file: {err}",
                row.file
            )
        });
        assert!(
            text.contains(row.fragment),
            "the table excuses `{}` in {}, which is not there, so an exemption is \
             excusing something that no longer exists. Its reason was: {}",
            row.fragment,
            row.file,
            row.because
        );
    }
}
