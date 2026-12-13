use std::path::{Path, PathBuf};

struct Site {
    file: &'static str,
    call: &'static str,
    runs: &'static str,
}

const NAMED: &[Site] = &[
    Site { file: "main.rs", call: "Ok(layout) => resolute::storage::Layout::this_process_runs_on(layout.root()),", runs: "production: the binary holds the root it resolved before any command runs" },
    Site { file: "main.rs", call: "resolute::storage::Layout::this_process_runs_on(root);", runs: "production: a sudo reset holds the root of the account that ran sudo" },
    Site { file: "daemon/mod.rs", call: "crate::storage::Layout::this_process_runs_on(self.layout().root());", runs: "production: one daemon per process holds its own root" },
    Site { file: "storage/mod.rs", call: "Layout::this_process_runs_on(&data);", runs: "a child process: held_root_tests re-runs the test binary for each pass" },
    Site { file: "sandbox/kill.rs", call: "crate::storage::Layout::this_process_runs_on(&root);", runs: "a child process: ancestry_refusal_child" },
    Site { file: "session/turn.rs", call: "Layout::this_process_runs_on(layout.root());", runs: "a child process: reach_without_store_child" },
];

fn sources(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("the source folder reads") {
        let path = entry.expect("a source entry").path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            found.push(path);
        }
    }
}

#[test]
fn every_place_that_holds_a_data_root_for_the_whole_process_is_named_and_judged() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found = Vec::new();
    sources(&src, &mut found);
    assert!(found.len() > 100 && found.contains(&src.join("storage/mod.rs")), "the control failed: the walk did not reach the product sources ({} files)", found.len());
    let mut sites: Vec<(String, String)> = Vec::new();
    let mut defined = 0;
    for path in &found {
        let text = std::fs::read_to_string(path).unwrap_or_else(|why| panic!("{} could not be read: {why}", path.display()));
        let file = path.strip_prefix(&src).unwrap().display().to_string();
        for line in text.lines().filter(|line| line.contains("this_process_runs_on(")) {
            if line.contains("fn this_process_runs_on(") {
                defined += 1;
            } else {
                sites.push((file.clone(), line.trim().to_string()));
            }
        }
    }
    assert_eq!(defined, 1, "the control failed: Layout::this_process_runs_on is not defined once in src/, so the census below counts nothing");
    sites.sort();
    let mut named: Vec<(String, String)> = NAMED.iter().map(|site| (site.file.to_string(), site.call.to_string())).collect();
    named.sort();
    assert!(NAMED.iter().all(|site| !site.runs.is_empty()), "a named site is not judged child process or production");
    assert_eq!(
        sites, named,
        "the places that hold a data root for the whole process are not the ones this gate names. Layout::this_process_runs_on sets a root every thread of the process reads, so a lib test that calls it leaks that root into every concurrent and later test in the binary. A test holds a root with Layout::hold_for_this_thread, or, when the code under test reads the root on a thread it spawns, in a child process. Whoever adds a site names it in NAMED in this gate and says whether it runs in a child process or in production."
    );
}

const NAMED_IN_TESTS: &[Site] = &[
    Site { file: "setup_installs_nothing_for_a_tool_or_a_pipe_gate.rs", call: "resolute::storage::Layout::this_process_runs_on(&held.home());", runs: "in-process: the binary runs one test, so no other test reads the root it holds" },
];

fn tests_in(text: &str) -> usize {
    text.lines().map(str::trim).filter(|line| *line == "#[test]" || line.starts_with("#[tokio::test")).count()
}

#[test]
fn every_test_binary_that_holds_a_data_root_for_the_whole_process_runs_one_test() {
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let this_gate = tests.join(file!().rsplit('/').next().unwrap());
    let mut found = Vec::new();
    sources(&tests, &mut found);
    assert!(found.len() > 500 && found.contains(&tests.join("common/mod.rs")) && found.contains(&this_gate), "the control failed: the walk did not reach the test sources ({} files)", found.len());
    found.retain(|path| *path != this_gate);
    let mut sites: Vec<(String, String)> = Vec::new();
    let mut crowded = Vec::new();
    for path in &found {
        let text = std::fs::read_to_string(path).unwrap_or_else(|why| panic!("{} could not be read: {why}", path.display()));
        let file = path.strip_prefix(&tests).unwrap().display().to_string();
        let calls: Vec<String> = text.lines().filter(|line| line.contains("this_process_runs_on(")).map(|line| line.trim().to_string()).collect();
        if calls.is_empty() {
            continue;
        }
        let binary = path.parent() == Some(tests.as_path());
        let tests_in_it = tests_in(&text);
        let in_a_child = NAMED_IN_TESTS.iter().any(|site| site.file == file && site.runs.starts_with("a child process"));
        if !in_a_child && (!binary || tests_in_it != 1) {
            crowded.push(format!("{file} ({})", if binary { format!("{tests_in_it} tests in its binary") } else { "a module shared by test binaries".to_string() }));
        }
        sites.extend(calls.into_iter().map(|call| (file.clone(), call)));
    }
    assert_eq!(tests_in(&std::fs::read_to_string(&this_gate).unwrap()), 2, "the control failed: this gate's own two tests are not counted as two, so the count below decides nothing");
    sites.sort();
    let mut named: Vec<(String, String)> = NAMED_IN_TESTS.iter().map(|site| (site.file.to_string(), site.call.to_string())).collect();
    named.sort();
    assert!(NAMED_IN_TESTS.iter().all(|site| !site.runs.is_empty()), "a named test site is not judged");
    let rule = "Layout::this_process_runs_on sets a root every thread of the test binary reads, so in a binary with more than one test it leaks into every concurrent and later test. Hold a root with Layout::hold_for_this_thread, run the test in a child process, or keep the call in a binary of its own with one test; whoever adds a site names it in NAMED_IN_TESTS in this gate and says which";
    assert!(crowded.is_empty(), "a test binary holds a data root for the whole process beside other tests: {}. {rule}.", crowded.join(", "));
    assert_eq!(sites, named, "the test sources that hold a data root for the whole process are not the ones this gate names. {rule}.");
}
