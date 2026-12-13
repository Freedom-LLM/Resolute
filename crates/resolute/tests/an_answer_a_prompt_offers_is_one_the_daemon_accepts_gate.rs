#[path = "common/reads.rs"]
mod reads;

#[path = "common/source.rs"]
mod source;

use resolute::daemon::perm::{Broker, Pending};
use resolute::daemon::protocol::Answer;

const PROMPT: &str = "crates/resolute/src/cli/ui/permission.rs";
const PAGE: &str = "dashboard/src/components/PermissionAsk.tsx";

fn repository_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate sits two directories below the repository root")
        .to_path_buf()
}

fn read(rel: &str) -> String {
    reads::must_read(&repository_root().join(rel))
}

fn a_pending_call(grant_scope: &str, confirm: bool) -> Pending {
    Pending {
        needs_user_password: false,
        session_id: "s_offered".to_string(),
        call_id: "c1".to_string(),
        tool: "Bash".to_string(),
        summary: "echo one >> kept.txt".to_string(),
        whole: "echo one >> kept.txt".to_string(),
        classification: "write".to_string(),
        sandbox: "kept.txt".to_string(),
        grant_scope: grant_scope.to_string(),
        folder_scope: String::new(),
        facts: vec!["Bash  echo one >> kept.txt".to_string()],
        details: Vec::new(),
        kind: "single".to_string(),
        heading: String::new(),
        confirm,
        answer: None,
        operator: None,
        reach: None,
    }
}

fn refusal_for(grant_scope: &str, confirm: bool, answer: Answer) -> Option<String> {
    let broker = Broker::new();
    let pending = a_pending_call(grant_scope, confirm);
    let asking = broker.clone();
    let raised = std::thread::spawn(move || asking.request(pending));
    let began = std::time::Instant::now();
    while broker.outstanding("s_offered").is_empty() {
        assert!(
            began.elapsed() < std::time::Duration::from_secs(10),
            "the question was never raised"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let question_id = broker.outstanding("s_offered")[0].call_id.clone();
    let said = broker
        .decide_with_phrase(
            "s_offered",
            &question_id,
            answer,
            "terminal",
            Some(resolute::sandbox::catastrophic::CONFIRM_PHRASE),
        )
        .err();
    if said.is_some() {
        broker.cancel("s_offered", "the gate is finished with it");
    }
    let _ = raised.join();
    said
}

#[test]
fn a_call_with_no_scope_refuses_a_session_answer_naming_the_missing_scope() {
    let said = refusal_for("", false, Answer::Session)
        .expect("a call with no scope cannot be granted for the session");
    assert!(
        said.contains("no scope to keep"),
        "the refusal does not name the scope that is missing, so the operator cannot \
         tell why the session answer was not taken: {said}"
    );
}

#[test]
fn a_call_that_carries_a_scope_takes_a_session_answer() {
    assert_eq!(
        refusal_for("write:./**", false, Answer::Session),
        None,
        "a call that carries a scope was refused a session answer, so the option the \
         prompt offers cannot be taken"
    );
}

#[test]
fn neither_surface_offers_an_answer_the_daemon_would_refuse() {
    let prompt = read(PROMPT);
    assert!(
        prompt.contains("if !grant_scope.is_empty() {"),
        "the terminal prompt offers a session answer without asking whether there is a \
         scope to keep, so it offers an answer the daemon refuses"
    );
    let page = read(PAGE);
    assert!(
        page.contains("const grantable = ask.grantScope.length > 0"),
        "the page does not read whether there is a scope to keep"
    );
    assert!(
        page.contains("ask.confirm || !grantable"),
        "the page offers a session answer for a call that carries no scope, or for one \
         that cannot be undone, and the daemon refuses both"
    );
}

#[test]
fn control_a_call_that_cannot_be_undone_refuses_a_session_answer() {
    let said = refusal_for("write:./**", true, Answer::Session)
        .expect("a call that cannot be undone is answered once or not at all");
    assert!(
        said.contains("cannot be undone"),
        "the refusal does not say why: {said}"
    );
}
