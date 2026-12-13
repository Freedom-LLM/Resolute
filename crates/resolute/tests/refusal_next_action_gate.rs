use resolute::{security::injection::BashRefusal, tools::budget::{Exceeded, LimitType}};
use serde_json::json;

#[test]
fn a_credential_refusal_leaves_placement_to_the_operator() {
    assert_eq!(BashRefusal::Secret("private value".into()).message(), "Refused: this command carries something shaped like a credential (private value) in its process arguments, which other local accounts can read. Nothing ran. Do not place the credential yourself, in a file, a variable or another call. Ask the operator to supply it through the program's own private configuration, and tell them which program needs it. The manual explains credential protection under \"When a credential would be exposed\".");
}

#[test]
fn a_denial_keeps_the_denied_effect_closed() {
    assert_eq!(resolute::sandbox::grants::DENIED_TO_THE_AGENT, "The operator denied this call. This was a person's decision, not a fault to retry. Do not reach the same result by another tool, command or form. Ask them what they would prefer, or continue with other work. The manual explains the repair under \"When a permission decision stops a call\".");
}

#[test]
fn a_session_budget_does_not_send_work_to_another_tool() {
    let exceeded = Exceeded { tool: "Write".into(), limit_type: LimitType::Session, limit_value: 3, current_count: 3 };
    assert_eq!(exceeded.message(), "The Write call budget is spent (3 of 3). Do not move this work to another tool to get around the budget. Finish what does not need Write, or ask the operator to raise it. The manual explains tool limits under \"Tool call budgets\".");
}

#[test]
fn a_turn_budget_names_the_next_turn() {
    let exceeded = Exceeded { tool: "Write".into(), limit_type: LimitType::Turn, limit_value: 3, current_count: 3 };
    assert_eq!(exceeded.message(), "This turn's tool budget is spent (3 of 3). End the turn; the next turn starts a fresh budget. The manual explains tool limits under \"Tool call budgets\".");
}

fn git_refusal(command: &str, arg: &str) -> String {
    let args = json!({"command":command,"args":[arg]}).as_object().unwrap().clone();
    resolute::tools::inspect::git(&args, std::path::Path::new("/project"), resolute::sandbox::run::Posture::default(), &resolute::security::egress::Allowlist::default()).unwrap_err().message
}

#[test]
fn an_outside_git_write_names_the_operator() {
    assert_eq!(git_refusal("add", "/etc/hosts"), "Refused: `/etc/hosts` is outside the project this session works in (/project), and `git add` would change files there. Name a path inside the project, or ask the operator to open a session at that repository's root. Do not reach outside the project by another command.");
}

#[test]
fn a_git_read_with_a_write_flag_describes_permission_honestly() {
    assert_eq!(git_refusal("diff", "--output=report"), "Refused: `git diff --output=report` writes a file or runs an external reader through a reading action. Use the Git tool's add/commit/checkout/merge/stash or a branch mutation for repository changes; for this output or reader, use Bash with a project-local path; whether Bash asks the operator depends on this session's permissions.");
}

#[test]
fn a_git_output_file_stays_inside_the_project() {
    let args = json!({"command":"diff","args":["--output=report"]}).as_object().unwrap().clone();
    assert_eq!(resolute::tools::paths::git_project_write_refusal(&args, std::path::Path::new("/project")).unwrap(), "Refused: `git diff` writes an output file the Git tool does not place. Write it with Bash to a path inside the project; whether the operator is asked depends on this session's permissions.");
}

#[test]
fn a_read_of_something_that_is_not_a_file_names_it_and_the_repair() {
    let root = resolute::storage::scratch::root().join(format!("not-a-file-read-{}", resolute::session::live::new_id()));
    std::fs::create_dir_all(root.join("held")).unwrap();
    let refused = resolute::tools::beneath::read_beneath_within(&root, &root.join("held"), 1024).unwrap_err().to_string();
    std::fs::remove_dir_all(&root).unwrap();
    assert_eq!(refused, format!("{} is not a regular file, so nothing was read. Replace it with a regular file.", root.join("held").display()));
}
