#[path = "common/processes.rs"]
mod processes;

#[path = "common/reads.rs"]
mod reads;

use std::path::Path;
use std::process::{Command, Stdio};

fn run_harness_from(tests: &Path) -> String {
    let held = processes::Owned::adopt(
        Command::new("timeout")
            .args(["--kill-after=2", "60", "node", "-e", "require(process.argv[1])"])
            .arg(tests.join("harness.cjs"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("node starts"),
    );
    let out = held.output().expect("node finishes");
    assert!(!out.status.success(), "the harness loaded with no compiler beside it");
    format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

#[test]
fn a_page_harness_in_a_tree_with_no_page_dependencies_names_what_installs_them() {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the repository root");
    let bare = resolute::storage::scratch::root().join(format!("page-harness-bare-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&bare);
    let tests = bare.join("dashboard").join("tests");
    std::fs::create_dir_all(&tests).expect("a scratch tree");
    std::fs::copy(repository.join("dashboard/tests/harness.cjs"), tests.join("harness.cjs")).expect("the harness copies");
    let said = run_harness_from(&tests);
    let _ = std::fs::remove_dir_all(&bare);
    assert!(
        said.contains("crates/resolute/ops/build-dashboard.sh") && said.contains("dashboard/node_modules"),
        "a fresh tree runs the page gates before the page's dependencies are installed, and the harness \
         did not say what to install or how: {said}"
    );
}

#[test]
fn every_test_asset_is_run_by_a_gate() {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let repository = crate_dir.ancestors().nth(2).expect("the repository root");
    let mut assets = Vec::new();
    for dir in [crate_dir.join("tests"), repository.join("dashboard/tests")] {
        assets_under(&dir, &mut assets);
    }
    let mut readers: Vec<String> = Vec::new();
    for dir in [crate_dir.join("tests"), crate_dir.join("src")] {
        sources_under(&dir, &mut readers);
    }
    let text = |path: &Path| String::from_utf8_lossy(&reads::must_read_bytes(path)).into_owned();
    let named_in = |blob: &str, asset: &Path| {
        let name = asset.file_name().and_then(|name| name.to_str()).unwrap_or_default();
        let stem = asset.file_stem().and_then(|stem| stem.to_str()).unwrap_or_default();
        blob.contains(name) || (name.ends_with(".py") && (blob.contains(&format!("import {stem}")) || blob.contains(&format!("from {stem} "))))
    };
    let mut run: Vec<&std::path::PathBuf> = assets.iter().filter(|asset| readers.iter().any(|reader| named_in(reader, asset))).collect();
    let ops: Vec<std::path::PathBuf> = std::fs::read_dir(crate_dir.join("ops"))
        .expect("the ops scripts")
        .map(|entry| entry.expect("an ops script entry").path())
        .collect();
    assert!(!ops.is_empty(), "the control failed: no ops script is found");
    let ops_a_gate_runs: Vec<String> = ops.iter().filter(|script| readers.iter().any(|reader| named_in(reader, script))).map(|script| text(script)).collect();
    loop {
        let more: Vec<&std::path::PathBuf> = assets
            .iter()
            .filter(|asset| !run.contains(asset))
            .filter(|asset| run.iter().any(|reader| named_in(&text(reader), asset)) || ops_a_gate_runs.iter().any(|script| named_in(script, asset)))
            .collect();
        if more.is_empty() {
            break;
        }
        run.extend(more);
    }
    assert!(run.iter().any(|asset| asset.ends_with("dashboard/tests/harness.cjs")), "the control failed: the shared page harness is not found run through the harnesses that require it");
    let unrun: Vec<String> = assets.iter().filter(|asset| !run.contains(asset)).map(|asset| asset.strip_prefix(repository).unwrap_or(asset).display().to_string()).collect();
    assert!(unrun.is_empty(), "these test assets are run by no gate, so what they check is never checked: {unrun:?}");
}

fn assets_under(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap_or_else(|err| panic!("{} cannot be listed: {err}", dir.display())) {
        let entry = entry.unwrap_or_else(|err| panic!("an entry of {} cannot be read: {err}", dir.display()));
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if path.is_dir() {
            if name != "node_modules" && name != "__pycache__" {
                assets_under(&path, out);
            }
        } else if !name.ends_with(".rs") {
            out.push(path);
        }
    }
}

fn sources_under(dir: &Path, out: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).unwrap_or_else(|err| panic!("{} cannot be listed: {err}", dir.display())) {
        let path = entry.unwrap_or_else(|err| panic!("an entry of {} cannot be read: {err}", dir.display())).path();
        if path.is_dir() {
            sources_under(&path, out);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            out.push(reads::must_read(&path));
        }
    }
}
