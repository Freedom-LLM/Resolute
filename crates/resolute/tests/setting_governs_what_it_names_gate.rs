#[path = "common/source.rs"]
mod source;

use std::time::Duration;

fn a_config(body: &str) -> resolute::config::Config {
    let dir = resolute::storage::scratch::root().join(format!(
        "setting-governs-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a configuration directory");
    std::fs::write(dir.join("config.toml"), body).expect("a configuration");
    let nowhere = dir.join("nothing-here");
    let held = resolute::config::load(&resolute::config::load::Paths {
        system_dir: nowhere.clone(),
        user_dir: dir.clone(),
        project_dir: nowhere,
    })
    .unwrap_or_else(|err| panic!("the configuration must load:\n{err}"));
    let _ = std::fs::remove_dir_all(&dir);
    held
}

fn client_question_secs(config: &resolute::config::Config) -> u64 {
    let layout = resolute::storage::Layout::at(resolute::storage::scratch::root().join("setting-governs-layout"));
    resolute::mcp::provider::Settings::from_config(config, &layout).elicitation_timeout_secs
}

#[test]
fn the_time_an_operator_sets_is_the_time_a_client_holds_the_agents_question() {
    let named = "mcp_server.elicitation_timeout_secs";
    assert!(
        resolute::config::schema::is_declared(named),
        "`{named}` is not a key the loader declares, so setting it changes nothing \
         whatever this gate goes on to assert"
    );
    assert_eq!(
        client_question_secs(&a_config("[mcp_server]\nelicitation_timeout_secs = 45\n")),
        45,
        "the time an operator typed is not the time a connected client holds the question"
    );
    assert_eq!(
        client_question_secs(&a_config("[mcp_server]\nenabled = false\n")),
        resolute::mcp::elicitation::DEFAULT_TIMEOUT_SECS,
        "with the key unset the time is not the five-minute default"
    );
    assert_eq!(
        Duration::from_secs(resolute::mcp::provider::Settings::default().elicitation_timeout_secs),
        Duration::from_secs(resolute::mcp::elicitation::DEFAULT_TIMEOUT_SECS),
        "settings built without a configuration answer something other than the default"
    );
}

#[test]
fn the_class_a_plugin_declares_decides_both_the_prompt_and_the_record() {
    let source = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/session/turn.rs"),
    )
    .expect("the turn is readable");
    let source = source::strip_test_blocks(&source);

    let asked = source
        .split("if mcp.is_mcp_tool(&call.tool) {")
        .nth(2)
        .expect("the permission gate reads an MCP tool's class");
    let window = &asked[..asked.len().min(400)];
    assert!(
        window.contains("mcp_class(mcp, &call.tool)"),
        "the permission gate works out an MCP tool's class a second way, so a class \
         a plugin declares can decide what the log records and not what the \
         operator is asked:\n{window}"
    );

    let recorded = source
        .split("if mcp.is_mcp_tool(&call.tool) {")
        .nth(1)
        .expect("the recorded class reads an MCP tool's class");
    assert!(
        recorded[..recorded.len().min(200)].contains("mcp_class(mcp, &call.tool)"),
        "the recorded class works out an MCP tool's class a second way"
    );

    let rule = source
        .split("pub fn mcp_class(")
        .nth(1)
        .expect("one function answers what class an MCP tool carries");
    let body = &rule[..rule.len().min(500)];
    assert!(
        body.contains("manifest_class(tool)"),
        "the one rule does not read the class a plugin's manifest declares:\n{body}"
    );
    assert!(
        body.contains("AnnotationVerdict::RunPipeline => crate::events::ActionClass::Write"),
        "a tool that declares neither a class nor an annotation is not treated as a \
         write, which is the fail-safe for a tool that declares neither:\n{body}"
    );
}

#[test]
fn the_shell_allowlist_a_session_reads_is_the_one_it_started_with() {
    let source = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/session/turn.rs"),
    )
    .expect("the turn is readable");
    let source = source::strip_test_blocks(&source);
    assert!(
        source.contains("check_bash_in(command, redactor, grants.egress_in_force(), Some(std::path::Path::new(session.project_path())))"),
        "the shell egress check does not read the allowlist the session started \
         with, so what it permits can change under a running session"
    );
    assert!(
        source.contains("self.fenced_egress.as_ref().unwrap_or(&self.egress)")
            && source.contains(
                "crate::skills::fence::narrowed_egress(&self.skill_fences, &self.egress)"
            ),
        "the allowlist in force is not the one the session started with, or a \
         narrowing of it that a skill's fence made"
    );
    assert!(
        !source.contains("map(crate::security::egress::from_config)"),
        "the turn reads the egress allowlist off the disk, and configuration \
         is read once at session start"
    );
}

#[test]
fn the_allowlist_a_door_enforces_is_the_one_the_session_started_with() {
    let dir = resolute::storage::scratch::root().join(format!(
        "door-allowlist-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a working directory");

    let started_with =
        resolute::security::egress::Allowlist::parse(&["api.example.com:443".to_string()])
            .expect("an allowlist the session started with");
    let carried = resolute::tools::exec::egress_for(Some(&started_with), &dir);
    assert!(
        carried.permits("api.example.com", 443),
        "a tool call inside a session does not carry the allowlist that session \
         started with, so what a running process may reach can change under it"
    );
    assert!(
        !carried.permits("elsewhere.example.com", 443),
        "the allowlist a session carries permits a host it does not name"
    );

    let outside = resolute::tools::exec::egress_for(None, &dir);
    assert!(
        !outside.permits("api.example.com", 443),
        "a run with no session behind it permits a host the operator's own \
         configuration does not name"
    );

    let source = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/sandbox/run.rs"),
    )
    .expect("the spawn module is readable");
    assert!(
        !source.contains("allowlist_for"),
        "the module that opens a door names `allowlist_for`, which works an \
         allowlist out from a path rather than reading the one it was handed. A \
         door reached that way can enforce something the session never agreed to, \
         so the name does not belong in this module at all"
    );

    let dispatch = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/tools/exec.rs"),
    )
    .expect("the tool dispatch is readable");
    assert!(
        dispatch.contains("egress_for(session.map(|context| context.egress), cwd)"),
        "the tool dispatch does not hand the session's own allowlist to the one \
         rule, so the rule can be right and every tool call still get another list"
    );

    let turn = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/session/turn.rs"),
    )
    .expect("the turn is readable");
    let turn = source::strip_test_blocks(&turn);
    assert!(
        turn.contains("egress: grants.egress_in_force()"),
        "the context a tool call runs under does not carry the allowlist the \
         session started with, so the dispatch has nothing right to hand on"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_confinement_a_tool_runs_under_is_the_one_the_session_started_with() {
    let dir = resolute::storage::scratch::root().join(format!(
        "sandbox-posture-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a working directory");

    assert!(
        resolute::tools::exec::sandboxed_for(Some(true), &dir),
        "a tool call inside a session that started confined is not confined"
    );
    assert!(
        !resolute::tools::exec::sandboxed_for(Some(false), &dir),
        "a tool call inside a session that started unconfined is confined anyway, \
         so the switch the operator set before the session began is ignored"
    );

    assert!(
        resolute::sandbox::run::Sandboxed::default().confines(),
        "the value a session carries when nothing has set it means unconfined, and \
         the struct holding it derives its default, so a session built without \
         reading a configuration would run every tool with no syscall filter"
    );

    let confined = resolute::sandbox::run::Confinement::standard().for_posture(
        resolute::sandbox::run::Posture::sandboxed(resolute::sandbox::run::Waiver::None),
    );
    assert!(
        confined.seccomp && confined.no_new_privs,
        "a confined posture does not install the syscall filter"
    );

    let released = resolute::sandbox::run::Confinement::standard().for_posture(
        resolute::sandbox::run::Posture {
            waiver: resolute::sandbox::run::Waiver::None,
            sandboxed: false,
        },
    );
    assert!(
        !released.seccomp && !released.no_new_privs && !released.egress_bridge,
        "an unconfined posture leaves part of the confinement in place, so the \
         switch means one thing here and another at the spawn"
    );

    let waived = resolute::sandbox::run::Confinement::standard().for_posture(
        resolute::sandbox::run::Posture {
            waiver: resolute::sandbox::run::Waiver::SyscallFilter,
            sandboxed: true,
        },
    );
    assert!(
        !waived.seccomp && waived.no_new_privs,
        "a tool's own filter waiver inside a confined session drops more than the \
         filter, so one tool's waiver loosens the rest of the confinement"
    );

    let source = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/sandbox/run.rs"),
    )
    .expect("the spawn module is readable");
    for entry in ["pub fn confined(", "pub fn bounded_under("] {
        let body = source
            .split(entry)
            .nth(1)
            .unwrap_or_else(|| panic!("{entry} is in the spawn module"))
            .split("\npub fn ")
            .next()
            .expect("a function body");
        for derived in ["load_for_cwd", "enabled_at", "for_cwd"] {
            assert!(
                !body.contains(derived),
                "{entry} names `{derived}`, which works the posture out from a path \
                 rather than using the one it was handed. A spawn reached that way \
                 confines by whatever the file says at that moment, so a file edited \
                 after a session began decides what a running session's tool \
                 processes are confined by"
            );
        }
    }

    let dispatch = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/tools/exec.rs"),
    )
    .expect("the tool dispatch is readable");
    assert!(
        dispatch.contains("sandboxed_for(session.map(|context| context.sandbox), cwd)"),
        "the tool dispatch does not hand the session's own switch to the one rule, \
         so the rule can be right and every tool call still get another answer"
    );

    let turn = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/session/turn.rs"),
    )
    .expect("the turn is readable");
    let turn = source::strip_test_blocks(&turn);
    assert!(
        turn.contains("sandbox: grants.sandbox.confines()"),
        "the context a tool call runs under does not carry the switch the session \
         started with, so the dispatch has nothing right to hand on"
    );

    let start = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/cli/agent.rs"),
    )
    .expect("the session start is readable");
    assert!(
        start.contains("grants.sandbox =") && start.contains("enabled_in_config(cfg)"),
        "the session never reads the switch at start, so what it carries is a \
         default rather than what the operator set"
    );
    let shipped = source::strip_test_blocks(&start);
    assert!(
        shipped.matches("announce_sandbox_posture(").count()
            > shipped.matches("fn announce_sandbox_posture(").count(),
        "nothing tells the operator which posture the session started under, and \
         a posture fixed at start is only honest if it is the one announced"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_turns_an_operator_caps_are_the_turns_a_session_takes() {
    let named = "max_turns";
    assert!(
        resolute::config::schema::is_declared(named),
        "`{named}` is not a key the loader declares, so setting it changes nothing \
         whatever this gate goes on to assert"
    );

    let capped = a_config("max_turns = 2\n");
    assert_eq!(
        resolute::session::turn::configured_turns(Some(&capped)),
        Some(2),
        "the cap an operator typed is not the cap the session carries, so a session \
         runs on past the number of turns they chose"
    );

    let silent = a_config("default_mode = \"none\"\n");
    assert_eq!(
        resolute::session::turn::configured_turns(Some(&silent)),
        None,
        "a configuration that caps nothing reads as one that caps something"
    );

    let unlimited = a_config("max_turns = 0\n");
    assert_eq!(
        resolute::session::turn::configured_turns(Some(&unlimited)),
        Some(resolute::session::turn::AS_MANY_AS_IT_TAKES),
        "the zero the schema declares as unlimited is read as a cap of something else"
    );

}
