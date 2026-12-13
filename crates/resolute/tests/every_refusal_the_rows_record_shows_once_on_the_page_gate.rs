#[path = "common/processes.rs"]
mod processes;

use std::collections::BTreeSet;
use std::process::{Command, Stdio};

const NAMED: &[&str] = &[
    "background",
    "billing",
    "budget",
    "canary",
    "canary-container",
    "canary-create",
    "canary-job",
    "escape-Canary-fifo",
    "escape-canary-link",
    "escape-convert-link",
    "escape-memory-fifo",
    "escape-memory-link",
    "escape-notebook-hard",
    "escape-notebook-link",
    "escape-project-hard",
    "escape-project-link",
    "escape-project-lock",
    "escape-report-folder",
    "escape-report-hard",
    "escape-report-link",
    "escape-Snapshot-fifo",
    "escape-snapshot-link",
    "escape-Todo-fifo",
    "fifo",
    "hard",
    "hook-bash",
    "hook-bash-failed",
    "hook-completion",
    "hook-pre",
    "hook-pre-failed",
    "hook-result",
    "hook-result-failed",
    "hook-skill",
    "hook-skill-failed",
    "hook-spawn",
    "hook-spawn-failed",
    "mcp-policy",
    "missing",
    "ordinary",
    "ordinary-Canary",
    "ordinary-Convert",
    "ordinary-mcp",
    "ordinary-memory",
    "ordinary-Notebook",
    "ordinary-Project",
    "ordinary-Report",
    "ordinary-Snapshot",
    "ordinary-Todo",
    "policy",
    "rate",
    "rebel",
    "scope",
    "skill",
    "tools-route",
    "transient-rate",
];

struct Rows(std::path::PathBuf);
impl Drop for Rows { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }

fn said(output: &std::process::Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr))
}

fn the_library(rows: &std::path::Path, filters: &[&str]) -> String {
    the_library_writing_to("RESOLUTE_TEST_REFUSAL_ROWS", rows, filters)
}

fn the_library_writing_to(variable: &str, rows: &std::path::Path, filters: &[&str]) -> String {
    let mut command = Command::new("timeout");
    command
        .args(["--kill-after=5", "900", env!("CARGO"), "test", "--lib", "--"])
        .args(filters)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .env(variable, rows)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (name, _) in std::env::vars_os() {
        let name = name.to_string_lossy();
        if ["CARGO_MANIFEST_", "CARGO_PKG_", "CARGO_BIN_", "CARGO_CRATE_", "CARGO_PRIMARY_", "CARGO_TARGET_TMPDIR", "CARGO_RUSTC_", "OUT_DIR"].iter().any(|prefix| name.starts_with(prefix)) {
            command.env_remove(name.as_ref());
        }
    }
    let output = processes::Owned::adopt(command.spawn().expect("the library refusal rows start"))
        .output()
        .expect("the library refusal rows finish");
    let said = said(&output);
    assert!(output.status.success(), "the library refusal rows failed, so the page was not checked:\n{said}");
    said
}

#[test]
fn every_refusal_row_shows_exactly_one_notice_on_replay_and_the_live_page() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("the repository root");
    let node = Command::new("node").arg("--version").stdin(Stdio::null()).output();
    assert!(
        node.as_ref().is_ok_and(|output| output.status.success()),
        "node did not answer ({node:?}), and the page harness runs under it. Install Node.js and put node on PATH; \
         crates/resolute/ops/build-dashboard.sh then installs what the page needs."
    );
    let compiler = root.join("dashboard/node_modules/typescript");
    assert!(
        compiler.is_dir(),
        "{} is not there, and the page harness compiles the page with it. crates/resolute/ops/build-dashboard.sh installs what the page needs.",
        compiler.display()
    );

    let rows = Rows(resolute::storage::scratch::root().join(format!("refusal-rows-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&rows.0);
    std::fs::create_dir_all(&rows.0).unwrap();
    let listed = the_library(&rows.0, &["--list", "session::turn::"]);
    let producers: Vec<&str> = listed
        .lines()
        .filter_map(|line| line.strip_suffix(": test"))
        .filter(|name| name.contains("refusal"))
        .collect();
    assert!(!producers.is_empty(), "the library lists no refusal rows under session::turn:\n{listed}");
    let mut exact = vec!["--exact"];
    exact.extend(&producers);
    let rows_said = the_library(&rows.0, &exact);

    let found: BTreeSet<String> = std::fs::read_dir(&rows.0)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "json"))
        .map(|path| path.file_stem().unwrap().to_str().unwrap().to_string())
        .collect();
    assert!(!found.is_empty(), "the library refusal rows wrote no row files, so there is nothing to check on the page:\n{rows_said}");
    let missing: Vec<&str> = NAMED.iter().copied().filter(|name| !found.contains(*name)).collect();
    assert!(missing.is_empty(), "no row file was written for these named refusal cases: {missing:?}");

    let harness = processes::Owned::adopt(
        Command::new("timeout")
            .args(["--kill-after=2", "300", "node", "dashboard/tests/tool-refusal.cjs"])
            .arg(&rows.0)
            .args(&found)
            .current_dir(root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the page refusal harness starts"),
    )
    .output()
    .expect("the page refusal harness finishes");
    let page_said = said(&harness);
    assert!(harness.status.success(), "the page refusal harness failed:\n{page_said}");
    let checked: BTreeSet<String> = page_said
        .lines()
        .filter_map(|line| line.strip_prefix("CHECK ")?.strip_suffix(": replay and live page"))
        .map(str::to_string)
        .collect();
    assert_eq!(checked, found, "the page harness checked a different set of rows than the library produced:\n{page_said}");
    assert_eq!(page_said.matches("PASS ").count(), 1, "the page harness did not say it passed:\n{page_said}");
    println!("{} refusal rows produced, {} named, {} checked on replay and the live page", found.len(), NAMED.len(), checked.len());
}

#[test]
fn a_child_refused_before_it_starts_shows_its_refusal_on_replay_and_the_live_page() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("the repository root");
    let compiler = root.join("dashboard/node_modules/typescript");
    assert!(
        compiler.is_dir(),
        "{} is not there, and the page harness compiles the page with it. crates/resolute/ops/build-dashboard.sh installs what the page needs.",
        compiler.display()
    );
    let rows = Rows(resolute::storage::scratch::root().join(format!("child-refusal-rows-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&rows.0);
    std::fs::create_dir_all(&rows.0).unwrap();
    let rows_said = the_library_writing_to(
        "RESOLUTE_TEST_CHILD_REFUSAL_ROWS",
        &rows.0,
        &["--exact", "session::turn::tests::a_child_refused_before_starting_leaves_its_full_reason_for_the_operator"],
    );
    assert!(rows_said.contains("1 passed"), "the control failed: the child-start refusal row did not run:\n{rows_said}");
    assert!(rows.0.join("missing-mode.json").is_file(), "the child-start refusal row wrote no row file, so there is nothing to check on the page:\n{rows_said}");

    let harness = processes::Owned::adopt(
        Command::new("timeout")
            .args(["--kill-after=2", "300", "node", "dashboard/tests/child-start-refusal.cjs"])
            .arg(&rows.0)
            .current_dir(root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the child-start refusal harness starts"),
    )
    .output()
    .expect("the child-start refusal harness finishes");
    let page_said = said(&harness);
    assert!(harness.status.success(), "a child refused before it starts does not show its refusal on the page:\n{page_said}");
    assert!(page_said.contains("CHECK missing-mode: replay and live page"), "the harness did not check the row the library produced:\n{page_said}");
    assert_eq!(page_said.matches("PASS ").count(), 1, "the harness did not say it passed:\n{page_said}");
}
