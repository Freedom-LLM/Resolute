#[path = "common/processes.rs"]
mod processes;

use std::process::{Command, Stdio};

#[test]
fn the_settings_page_says_an_unlisted_bot_is_not_connected() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the repository root");
    let compiler = root.join("dashboard/node_modules/typescript");
    assert!(
        compiler.is_dir(),
        "{} is not there, and the page harness compiles the page with it. \
         crates/resolute/ops/build-dashboard.sh installs what the page needs.",
        compiler.display()
    );
    let held = processes::Owned::adopt(
        Command::new("timeout")
            .args(["--kill-after=2", "15", "node", "dashboard/tests/platform-words.cjs"])
            .current_dir(root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the platform words harness starts"),
    );
    let result = held.output().expect("the platform words harness finishes");
    let said = format!("{}{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
    assert!(result.status.success(), "{said}");
    assert!(said.contains("characters read"), "the harness passed without saying what it measured: {said}");
    println!("{said}");
}
