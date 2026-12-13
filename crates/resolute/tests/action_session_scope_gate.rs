use resolute::sandbox::grants::{self,Decision,Grant,Scope};

#[test]
fn action_grants_keep_their_tool_project_action_and_restrictions() {
    let project=std::path::Path::new("/project");
    for (tool,action) in [("Git",Some("commit")),("Orchestrate",Some("run")),("Project",Some("assign")),("SendMessage",None),("Snapshot",Some("restore")),("Snapshot",Some("undo"))] {
        let scope=grants::session_action_scope(tool,action,project).unwrap();
        assert!(matches!(grants::check_session_scope(tool,scope.clone(),&[]),Decision::Prompt { scope:Some(_),folder:None }));
        let grant=Grant::session(tool,scope.clone(),0,"operator");
        assert!(matches!(grants::check_session_scope(tool,scope.clone(),std::slice::from_ref(&grant)),Decision::AllowedBySession { .. }));
        assert!(matches!(grants::check_session_scope("Read",scope.clone(),std::slice::from_ref(&grant)),Decision::Prompt { .. }));
        let elsewhere=grants::session_action_scope(tool,action,std::path::Path::new("/another-project")).unwrap();
        assert!(matches!(grants::check_session_scope(tool,elsewhere.clone(),std::slice::from_ref(&grant)),Decision::Prompt { .. }));
        let mut restricted=grant.clone();restricted.restrictions.push(vec![Grant::session(tool,elsewhere,0,"operator")]);
        assert!(matches!(grants::check_session_scope(tool,scope.clone(),&[restricted]),Decision::Prompt { .. }));
        assert!(grants::paths_granted_to(tool,std::iter::once(&grant)).is_empty());
        assert!(grants::session_action_question(tool,&scope).contains("for this session"));
    }
    let commit=grants::session_action_scope("Git",Some("commit"),project).unwrap();
    let merge=grants::session_action_scope("Git",Some("merge"),project).unwrap();
    assert!(matches!(grants::check_session_scope("Git",merge,&[Grant::session("Git",commit,0,"operator")]),Decision::Prompt { .. }));
    assert!(grants::session_action_scope("Snapshot",Some("capture"),project).is_none());
    assert!(grants::session_action_scope("Schedule",Some("delete"),project).is_none());
    assert!(grants::session_action_scope("Bash",Some("ls"),project).is_none());
}

#[test]
fn action_scopes_treat_pattern_characters_as_literal_text() {
    let scope=Scope::new("tool_action","commit*");
    assert!(scope.covers("tool_action","commit*"));
    assert!(!scope.covers("tool_action","commit anything"));
    assert!(!scope.covers("write","commit*"));
}

#[test]
fn exact_runner_and_job_grants_do_not_lend_paths_or_match_another_target() {
    let project=std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    for command in ["cargo test --lib","pytest -q","npm test","make test","go test ./..."] {
        let scope=grants::test_command_scope(command,project).unwrap();
        assert!(scope.covers("bash_command",&scope.glob));
        assert!(grants::test_command_question(&scope).contains("runs project code"));
        let grant=Grant::session("Bash",scope.clone(),0,"operator");
        assert!(grants::paths_granted_to("Bash",std::iter::once(&grant)).is_empty());
        assert_eq!(Grant::from_json(&serde_json::Value::Object(grant.to_json()),grants::Duration::Session).unwrap(),grant);
        let different=grants::test_command_scope(&format!("{command} -v"),project).unwrap();
        assert!(!scope.covers("bash_command",&different.glob));
    }
    for command in ["cargo test; true","cargo test $ARGS","cargo test --manifest-path /etc/Cargo.toml","pytest\ntrue","python -c pass","cargo build","./test-runner"] { assert!(grants::test_command_scope(command,project).is_none(),"{command}"); }
    let job=grants::job_input_scope("session","job");
    assert!(job.covers("process_job",&job.glob));
    assert!(!job.covers("process_job",&grants::job_input_scope("other-session","job").glob));
    assert!(!job.covers("process_job",&grants::job_input_scope("session","other-job").glob));
    let question=grants::job_input_question(&job);
    assert!(question.contains("checked as shell text") && question.contains("not read in the language of the program") && question.contains("the sandbox holds"),"{question}");
    assert!(!question.contains("every line is still checked"),"{question}");
}
