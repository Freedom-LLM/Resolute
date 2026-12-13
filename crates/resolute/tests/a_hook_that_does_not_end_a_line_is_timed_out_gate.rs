use std::time::{Duration, Instant};

use resolute::hooks::Response;
use resolute::hooks::runner::{Hook, HookConfig};
use resolute::plugin::supervisor::Policy;

const FLOODING_HOOK: &str = r#"import sys
out = sys.stdout.buffer
for line in sys.stdin:
    try:
        while True:
            out.write(b"x" * 65536)
            out.flush()
    except Exception:
        sys.exit(0)
"#;

const ANSWERING_HOOK: &str = r#"import sys, json
for line in sys.stdin:
    sys.stdout.write(json.dumps({"response": "allow"}) + "\n")
    sys.stdout.flush()
"#;

fn fired_against(tag: &str, body: &str, timeout: Duration) -> (Response, Duration, Option<String>) {
    let dir = resolute::storage::scratch::root()
        .join(format!("hook-line-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a directory");
    std::fs::write(dir.join("hook.py"), body).expect("a script");
    let command = format!("python3 {}", dir.join("hook.py").display());
    let (done, heard) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut hook = Hook::under_policy_and_timeout(
            HookConfig {
                name: "probe".to_string(),
                event: "pre_tool_call".to_string(),
                command,
                scope: "user".to_string(),
                milestones: Vec::new(),
                fail_open: false,
            },
            Policy::default(),
            timeout,
        );
        let started = Instant::now();
        let response = hook.fire("pre_tool_call", &serde_json::json!({"tool": "Read"}));
        let _ = done.send((response, started.elapsed(), hook.last_error.clone()));
    });
    let heard = heard.recv_timeout(Duration::from_secs(40));
    let _ = std::fs::remove_dir_all(&dir);
    heard.unwrap_or_else(|_| panic!("a hook that never ended a line held its caller for 40s"))
}

#[test]
fn a_hook_that_writes_without_a_newline_is_ended_and_the_turn_goes_on() {
    let (response, took, failure) = fired_against("flood", FLOODING_HOOK, Duration::from_secs(2));
    assert_eq!(response, Response::Allow);
    assert!(took < Duration::from_secs(10), "{took:?}");
    let failure = failure.expect("the failure was not recorded");
    assert!(failure.contains("newline"), "{failure}");
}

#[test]
fn control_a_hook_that_answers_is_heard() {
    let (response, _, failure) = fired_against("answers", ANSWERING_HOOK, Duration::from_secs(5));
    assert_eq!(response, Response::Allow);
    assert_eq!(failure, None);
}
