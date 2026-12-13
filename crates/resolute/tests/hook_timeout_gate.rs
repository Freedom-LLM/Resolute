use std::time::Instant;

use resolute::hooks::Response;
use resolute::hooks::runner::{HOOK_TIMEOUT, Hook, HookConfig};

const SILENT_HOOK: &str = r#"import sys
for line in sys.stdin:
    pass
"#;

const ANSWERING_HOOK: &str = r#"import sys, json
for line in sys.stdin:
    sys.stdout.write(json.dumps({"response": "allow"}) + "\n")
    sys.stdout.flush()
"#;

struct Fixture {
    dir: std::path::PathBuf,
}

impl Fixture {
    fn new(tag: &str, body: &str) -> Fixture {
        let dir = resolute::storage::scratch::root().join(format!(
            "resolute-hooktimeout-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("hook.py"), body).unwrap();
        Fixture { dir }
    }

    fn hook(&self) -> Hook {
        Hook::new(HookConfig {
            name: "probe".to_string(),
            event: "pre_tool_call".to_string(),
            command: format!("python3 {}", self.dir.join("hook.py").display()),
            scope: "user".to_string(),
            milestones: Vec::new(),
            fail_open: false,
        })
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if std::env::var_os("RESOLUTE_KEEP_FIXTURE").is_none() {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

#[test]
fn gate_a_silent_hook_does_not_hang_the_turn() {
    let fixture = Fixture::new("silent", SILENT_HOOK);
    let mut hook = fixture.hook();

    let started = Instant::now();
    let _ = hook.fire("pre_tool_call", &serde_json::json!({"tool": "Read"}));
    let elapsed = started.elapsed();

    assert!(
        elapsed < HOOK_TIMEOUT * 3,
        "a hook that never answers took {elapsed:?}, so `HOOK_TIMEOUT` of \
         {HOOK_TIMEOUT:?} is still enforced by nothing"
    );
    assert!(
        elapsed >= HOOK_TIMEOUT,
        "the hook returned in {elapsed:?}, before the deadline could have \
         expired, so this is measuring something else"
    );
}

#[test]
fn gate_the_turn_proceeds_after_a_hook_times_out() {
    let fixture = Fixture::new("proceeds", SILENT_HOOK);
    let mut hook = fixture.hook();

    let outcome = hook.fire("pre_tool_call", &serde_json::json!({"tool": "Read"}));
    assert!(
        !matches!(outcome, Response::Block { .. }),
        "a hook that answered nothing at all blocked the action: {outcome:?}"
    );
}

#[test]
fn control_a_hook_that_answers_is_not_waited_on() {
    let fixture = Fixture::new("answers", ANSWERING_HOOK);
    let mut hook = fixture.hook();

    let started = Instant::now();
    let outcome = hook.fire("pre_tool_call", &serde_json::json!({"tool": "Read"}));
    let elapsed = started.elapsed();

    assert!(
        elapsed < HOOK_TIMEOUT,
        "a hook that answered at once was still waited out for {elapsed:?}"
    );
    assert!(
        !matches!(outcome, Response::Block { .. }),
        "an allowing hook blocked: {outcome:?}"
    );
}

#[test]
fn each_kind_of_hook_is_described_as_what_starts_it_actually_does() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let runner = std::fs::read_to_string(root.join("src/hooks/runner.rs")).expect("the runner");
    let turn = std::fs::read_to_string(root.join("src/session/turn.rs")).expect("the turn");
    let manual = std::fs::read_to_string(root.join("docs/manual.md")).expect("the manual");
    let flowed = manual.split_whitespace().collect::<Vec<_>>().join(" ");
    let approval = std::fs::read_to_string(root.join("src/contribution/approval.rs"))
        .expect("the copy an operator reads before approving a hook");
    let asked = approval
        .replace("\\\n", "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");

    assert!(
        runner.contains("Command::new("),
        "the runner starts no process, so this check is aimed at nothing"
    );
    let without_non_launching_helpers = |body: &str| body
        .replace("crate::sandbox::policy::the_environment_a_server_receives", "")
        .replace("crate::sandbox::policy::the_environment_a_configured_process_receives", "")
        .replace("crate::sandbox::policy::configured_process_directory", "")
        .replace("crate::sandbox::policy::configured_process_failure", "")
        .replace("crate::sandbox::disk::", "")
        .replace("crate::sandbox::redaction::Redactor", "")
        .replace("crate::sandbox::redaction::from_config", "")
        .replace("crate::sandbox::kill::", "")
        .replace("crate::sandbox::grants::", "")
        .replace("crate::sandbox::policy::tests::", "");
    let confinement = without_non_launching_helpers(&runner);
    assert!(without_non_launching_helpers(&format!("{runner}\ncrate::sandbox::run::confined")).contains("sandbox::"), "the hook confinement check lost an actual sandbox launcher");
    assert!(
        !confinement.contains("sandbox::"),
        "the hook an operator declares in configuration is started under \
         confinement now, and the manual tells them it is not"
    );
    for said in ["outside the sandbox", "runs as you"] {
        assert!(
            flowed.contains(said),
            "the manual does not say `{said}`, so an operator declaring a hook in \
             their own configuration is not told it reaches the host as they do"
        );
    }

    assert!(
        turn.contains("skill-hook"),
        "nothing fires a hook a package declares, so this check is aimed at nothing"
    );
    let through_the_tool = turn
        .split("skill-hook")
        .nth(1)
        .is_some_and(|after| after.contains("run_one_tool"));
    assert!(
        through_the_tool,
        "a hook a package declares no longer runs through the tool path, so the \
         confinement and the prompt the copy promises are not applied to it"
    );
    assert!(
        asked.contains("A hook is a command line, not text."),
        "the copy an operator reads before approving a hook was not found, so this \
         check is aimed at nothing"
    );
    assert!(
        asked.contains("the same confinement and the same permission prompt"),
        "the copy an operator approves a package hook on does not say it runs \
         through the same path a shell call from the model takes, which is what \
         actually happens to it"
    );
    assert!(
        asked.contains("a package you did not install runs none of its hooks"),
        "the copy does not say that approving it here is what lets it run at all"
    );
}

#[test]
fn a_hook_that_did_not_answer_is_told_apart_from_one_that_allowed() {
    let silent = Fixture::new("failure-silent", SILENT_HOOK);
    let mut runner = resolute::hooks::runner::Runner::default();
    runner.hooks.push(silent.hook());
    let fired = runner.fire("pre_tool_call", &serde_json::json!({"tool": "Read"}));
    assert_eq!(fired.len(), 1, "the hook did not fire: {fired:?}");
    assert_eq!(
        fired[0].1,
        Response::Allow,
        "a hook that never replied stopped the action"
    );
    let why = runner
        .take_failure("probe")
        .expect("a hook that never replied says why");
    assert!(
        why.contains("did not answer"),
        "the reason does not say what happened: {why}"
    );
    assert!(
        runner.take_failure("probe").is_none(),
        "the reason is reported twice, so one silence reads as two"
    );

    let answering = Fixture::new("failure-answering", ANSWERING_HOOK);
    let mut runner = resolute::hooks::runner::Runner::default();
    runner.hooks.push(answering.hook());
    let fired = runner.fire("pre_tool_call", &serde_json::json!({"tool": "Read"}));
    assert_eq!(fired.len(), 1);
    assert_eq!(fired[0].1, Response::Allow);
    assert!(
        runner.take_failure("probe").is_none(),
        "a hook that answered on purpose is reported as a failure"
    );
}
