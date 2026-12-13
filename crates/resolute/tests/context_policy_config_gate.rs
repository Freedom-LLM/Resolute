#[path = "common/processes.rs"]
mod process_guard;
use process_guard::Owned;

use std::path::PathBuf;
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Fixture {
        let root = resolute::storage::scratch::root().join(format!(
            "ctxpolicy-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("project")).unwrap();
        Fixture { root }
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    fn write_config(&self, text: &str) {
        std::fs::write(self.home().join("config.toml"), text).unwrap();
    }

    fn context_screen(&self) -> String {
        self.typed("/context\n")
    }

    fn typed(&self, line: &str) -> String {
        let held = Owned::adopt(
            Command::new(BIN)
                .args(["run", "--no-setup"])
                .current_dir(self.root.join("project"))
                .env("RESOLUTE_HOME", self.home())
                .env("NO_COLOR", "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("the binary did not run"),
        );
        let out = held.typed_output(line).expect("the session did not end");
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        process_guard::stop_daemon(&self.home());
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn context_management_off_in_config_is_reported_off() {
    let fixture = Fixture::new("off");
    fixture.write_config("[context_management]\nenabled = false\n");
    let screen = fixture.context_screen();
    assert!(
        screen.contains("Context Management: OFF"),
        "`enabled = false` was not honored; the screen said:\n{screen}"
    );
}

#[test]
fn the_control_is_that_it_reports_on_when_the_config_says_on() {
    let fixture = Fixture::new("on");
    fixture.write_config("[context_management]\nenabled = true\n");
    let screen = fixture.context_screen();
    assert!(
        screen.contains("Context Management: ON"),
        "an explicit `enabled = true` must read ON:\n{screen}"
    );
}

#[test]
fn no_config_at_all_leaves_it_on() {
    let fixture = Fixture::new("default");
    let screen = fixture.context_screen();
    assert!(
        screen.contains("Context Management: ON"),
        "the default is on:\n{screen}"
    );
}

#[test]
fn bare_context_is_live_status_and_names_the_verb_that_expands_it() {
    let fixture = Fixture::new("bare");
    let screen = fixture.context_screen();

    assert!(
        screen.contains("Context Management: ON") && screen.contains("Current tail:"),
        "bare `/context` is not live status:\n{screen}"
    );
    assert!(
        !screen.contains("Tokens saved (pruning)"),
        "bare `/context` printed the receipt, so the expansion adds nothing:\n{screen}"
    );
    assert!(
        !screen.contains("Thrashing detected"),
        "bare `/context` printed the receipt's last line:\n{screen}"
    );
    assert!(
        screen.contains("/context expand"),
        "the bare form does not name the verb that expands it, so a user cannot \
         call on something they do not know exists:\n{screen}"
    );
}

#[test]
fn context_expand_adds_the_receipt_beneath_the_same_status() {
    let fixture = Fixture::new("expand");
    let screen = fixture.typed("/context expand\n");

    assert!(
        screen.contains("Context Management: ON") && screen.contains("Current tail:"),
        "`/context expand` dropped the live status it is supposed to extend:\n{screen}"
    );
    for line in [
        "Tokens saved (pruning)",
        "Tokens saved (ingestion stubbing)",
        "Compaction events:",
        "Retrievals:",
        "Pins:",
        "Thrashing detected",
    ] {
        assert!(
            screen.contains(line),
            "`/context expand` is missing the receipt's `{line}` line:\n{screen}"
        );
    }
    assert!(
        !screen.contains("`/context expand` adds the receipt"),
        "the expanded form still tells you to expand it:\n{screen}"
    );
}

#[test]
fn the_usage_line_names_expand() {
    let fixture = Fixture::new("usage");
    let screen = fixture.typed("/context wat\n");
    assert!(
        screen.contains("expand"),
        "the usage line does not name the expansion verb:\n{screen}"
    );
}

#[test]
fn the_window_declared_for_the_configured_model_is_the_one_context_management_uses() {
    let declared = Fixture::new("declared-window");
    declared.write_config("[model]\nbackend = \"custom\"\nid = \"test/declared\"\nbase_url = \"http://127.0.0.1:9/v1\"\ncontext_length = 32768\n");
    let screen = declared.context_screen();
    assert!(
        screen.contains("Window: 32768 tokens"),
        "the configured model declares a 32768-token window and context management runs on another, so nothing prunes or compacts when it should:\n{screen}"
    );

    let undeclared = Fixture::new("undeclared-window");
    undeclared.write_config("[model]\nbackend = \"custom\"\nid = \"test/declared\"\nbase_url = \"http://127.0.0.1:9/v1\"\n");
    let screen = undeclared.context_screen();
    assert!(
        screen.contains("Window: unknown for the serving model"),
        "the control failed: a model with no declared window and no manifest was given one:\n{screen}"
    );
}
