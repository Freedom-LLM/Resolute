use resolute::{sandbox::{self, grants}, security::{bridge, egress}};

#[test]
fn a_missing_loaded_configuration_never_opens_the_session_door() {
    let root = resolute::storage::scratch::root().join(format!("network-config-failure-{}", std::process::id()));
    std::fs::create_dir_all(root.join("user")).unwrap();
    let paths = resolute::config::load::Paths { system_dir: root.join("system"), user_dir: root.join("user"), project_dir: root.join("project") };
    let fresh = resolute::config::load(&paths).unwrap();
    let _held = resolute::config::held::hold_for_this_session(&root, fresh.clone());
    std::fs::write(root.join("user/config.toml"), "[network]\negress_allowlist = \"8.8.8.8:443\"\n").unwrap();
    assert!(resolute::config::load(&paths).is_err());
    assert!(egress::from_config(&fresh).permits_full_egress("8.8.8.8", 443));
    let session = resolute::session::turn::Grants::default();
    assert!(!session.egress.permits_full_egress("8.8.8.8", 443));
    assert!(matches!(bridge::verdict(&session.egress, "CONNECT 8.8.8.8:443 HTTP/1.1"), bridge::Verdict::Refuse(_)));
    let args = serde_json::json!({"url":"https://8.8.8.8/"});
    assert!(resolute::tools::web::fetch_under(args.as_object().unwrap(), &root, Some(&session.egress)).is_err());
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut client = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (server, _) = listener.accept().unwrap();
    client.write_all(b"CONNECT 8.8.8.8:443 HTTP/1.1\r\nHost: 8.8.8.8\r\n\r\n").unwrap();
    bridge::answer_one_connection(server, &session.egress).unwrap();
    let mut response = String::new();
    client.read_to_string(&mut response).unwrap();
    assert!(response.starts_with("HTTP/1.1 403"), "{response}");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn only_non_executing_programs_and_options_receive_or_reuse_a_scope() {
    let scope = grants::Scope::new("bash_programs", "git");
    assert!(grants::bash_programs_covered(&scope, "git log --oneline"));
    let control = grants::bash_program_scope("ls").unwrap();
    assert!(grants::bash_programs_covered(&control, "ls -l"));
    for command in ["git -c core.pager='touch x' log", "git rebase -x 'touch x' HEAD~1", "git submodule foreach touch x", "git --config-env=core.pager=PAGER log", "git bisect run touch x", "git difftool --extcmd=cat", "git config core.pager cat"] {
        assert!(!grants::bash_programs_covered(&scope, command), "{command}");
        assert!(grants::bash_program_scope(command).is_none(), "{command}");
    }
    for command in ["rm build.log", "cp app out", "python3.12 -c pass", "node20 -e true", "watch date", "make", "build.sh", "less file", "tar --use-compress-program cat -cf archive ."] {
        assert!(grants::bash_program_scope(command).is_none(), "{command}");
    }
    assert!(grants::bash_program_scope("ls | sort | uniq").is_some());
    assert!(sandbox::classifier::runs_interpreter_code("python3.12 -c pass"));
    assert!(sandbox::classifier::runs_interpreter_code("node20 -e true"));
    assert!(sandbox::classifier::runs_interpreter_code("perl5.38 -e 1"));
    assert!(sandbox::classifier::runs_interpreter_code("bash5.2 -c true"));
}

#[test]
fn the_model_gets_the_cause_and_operator_setup_but_no_sysctl() {
    let full = sandbox::Degradation::Full.as_the_model_reads_it();
    assert!(!full.contains("sysctl"));
    let degraded = sandbox::Degradation::SeccompOnly.as_the_model_reads_it();
    assert!(!degraded.contains("sysctl"), "{degraded}");
    if sandbox::spawn::unavailable_reason().is_some() {
        assert!(degraded.contains("resolute setup"));
        assert!(degraded.contains("operator"));
    }
}

#[test]
fn displayed_defaults_explain_absence_and_explicit_empty() {
    let listing = resolute::config::schema::declared_listing();
    let row = listing.lines().find(|line| line.contains("network.egress_allowlist")).unwrap();
    assert!(row.contains("absent") && row.contains("[] closes"), "{row}");
    assert!(!row.contains("= []"), "{row}");
    assert!(!include_str!("../src/setup/silent.rs").contains("WebFetch has no destinations"));
}
