#[path = "common/source.rs"]
mod source;

const SITES: &[(&str, &str, &str)] = &[
    ("src/tools/web.rs", "The operator runs `resolute config check` to see what is wrong with it; say the fetch was refused", "Run `resolute config check` to see what is wrong with it."),
    ("src/security/egress.rs", "The operator may deliberately add it to [network] egress_allowlist to permit it.", "Add it to the egress allowlist yourself."),
    ("src/tools/web.rs", "the operator can add \\\n             `{}:{port}` to `[network] egress_allowlist`; say so and do not retry", "If {ip} is where you mean this to go, add"),
    ("src/tools/web.rs", "The operator points it at a secrets entry", "Point it at a secrets entry"),
    ("src/tools/web.rs", "The operator enters it with \\\n             `/web-config`", "Run `/web-config` in the CLI \\\n             to enter it"),
    ("src/tools/canary/actions.rs", "The operator runs `resolute config check`; say the canary was refused", "not being applied. Run `resolute config check`.\""),
    ("src/tools/canary/actions.rs", "The operator can add `\\\"{host}:{port}\\\"` to \\\n             it; say which host the canary needs", "Add `\\\"{host}:{port}\\\"` to \\\n             it to permit this canary."),
    ("src/mcp/stdio.rs", "The operator restarts it with `{}`; its tools are unusable until then, so say so and stop", "Nothing was returned. Restart it with `{}`.\""),
    ("src/mcp/stdio.rs", "until the operator runs `{reconnect}`", "nothing more can go to this server until `{reconnect}`.\""),
    ("src/mcp/stdio.rs", "The operator reconnects it with `{reconnect}`; say so and stop", "holds half a message. Reconnect with `{reconnect}`.\""),
    ("src/mcp/stdio.rs", "Only the operator can change that; do not call its tools again this session", "cannot run: {reason}\""),
    ("src/plugin/supervisor.rs", "restarts in {wait_secs} s; its tools cannot be called before then. Call it again after that: the call restarts it and says when it is back", "until a result says it is back"),
    ("src/tools/snapshot.rs", "is not a snapshot index. The operator removes it to start over; say so.", "is not a snapshot index. Delete it to start over."),
    ("src/tools/patch.rs", "Name a regular text file within the size limit.", "format!(\"Patch: {}: {e}\", full.display())"),
    ("src/tools/notebook.rs", "Name a regular notebook file within the size limit.", "is not readable: {e}\", path.display())"),
    ("src/tools/inspect.rs", "super::said_for_io(\"Diff\", path, &e)", "format!(\"Diff: {}: {e}\", path.display())"),
    ("src/memory/tool.rs", "The operator repairs the file in the memory partition; say so and do not retry.", "format!(\"memory: {}: {e}\", path.display())"),
    ("src/security/outbound.rs", "The input is not a regular file.\"", "The operator must select a regular input file."),
    ("src/agents/identity.rs", "Reinstall the agent to replace its manifest.", "why: err.to_string(),"),
    ("src/tools/orchestrate.rs", "The operator installs one; say so and do not retry", "neither docker nor podman is installed.\";"),
    ("src/tools/orchestrate.rs", "The operator restores access to the runtime", "Restore access to the runtime or choose a confirmed unused tag."),
    ("src/tools/orchestrate.rs", "The operator adds this account to the runtime's group", "Add the user to the runtime's group, or use rootless podman."),
    ("src/tools/orchestrate.rs", "The operator starts it; say so and do not retry", "Start it and try again."),
    ("src/tools/todo.rs", "The operator backs up and repairs the file; keep the list in your reply until then", "Back up the file before editing it."),
    ("src/tools/todo.rs", "The operator removes it to start over; keep the list in your reply until then", "Delete it to start over."),
    ("src/tools/snapshot.rs", "The operator makes its directory writable by \\\n             this account; Snapshot cannot run until then", "Make its directory writable by your \\\n             account."),
    ("src/memory/mod.rs", "The operator checks its original ownership and restores the matching registered project and memory shelf while Resolute is stopped; project memory is unavailable this session. Do not retry.", "Verify which project owns it, then move it to {} while Resolute is stopped."),
    ("src/session/subagent.rs", "the limit is `max_concurrent_children` in the operator's configuration", "complete or raise the limit."),
    ("src/skills/invoke.rs", "The operator's `/skills refresh` takes up the new one; this skill cannot run this session", "run. `/skills refresh` takes up the new one.\""),
    ("src/session/turn.rs", "The operator's `/skills refresh` takes it up, and a new session has it; it cannot run in this one", "did not run. `/skills refresh` takes it up; a new session has it.\""),
    ("src/tools/notebook.rs", "the operator inspects the jupyter install. Do not retry.", "restore the executor and retry."),
    ("src/tools/notebook.rs", "the operator inspects the jupyter install. Do not retry.", "inspect the executor before retrying."),
    ("src/tools/pending.rs", "Outcome::fail(crate::sandbox::kill::past_the_operators_ceiling(cap), started)", "run it as a background Bash job and poll it"),
    ("src/sandbox/kill.rs", "The call ran past `limits.tool_wall_time_max_secs` ({} s), the operator's ceiling, and was canceled; split the work into shorter calls.", "daemon's background limit"),
    ("src/tools/exec.rs", "Outcome::fail(crate::sandbox::kill::past_the_operators_ceiling(cap), started).with_result(out)", "let base = if done.timed_out {"),
    ("src/tools/message.rs", "The operator preserves this session log and reports the missing execution context to the Resolute maintainer. Changing tool arguments cannot repair it; do not retry", "The operator must restart the sending session; an integrator must pass its session ID"),
    ("src/tools/inspect.rs", "unknown.message.trim_start_matches(\"Git: \")", "before it answered. {}\",\n                        unknown.message\n"),
];

#[test]
fn a_refusal_the_model_reads_hands_the_operators_job_to_the_operator_and_tells_the_model_to_stop() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut wrong = Vec::new();
    for (file, must, must_not) in SITES {
        let text = std::fs::read_to_string(root.join(file)).unwrap_or_else(|err| panic!("{file}: {err}"));
        let production = source::strip_test_blocks(&text);
        if !production.contains(must) {
            wrong.push(format!("{file}: the model is not told whose job it is and to stop; expected `{}`", must.replace('\n', "\\n")));
        }
        if production.contains(must_not) {
            wrong.push(format!("{file}: the model is still told to do the operator's job: `{}`", must_not.replace('\n', "\\n")));
        }
    }
    assert!(SITES.len() >= 25, "the census shrank");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_plugin_that_died_in_a_call_tells_the_model_why_beside_the_token() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let turn = source::strip_test_blocks(&std::fs::read_to_string(root.join("src/session/turn.rs")).unwrap());
    assert!(turn.contains("result.insert(\"reason\".into(), serde_json::Value::from(reason.clone()));"), "the supervisor's reason is dropped and the model gets a bare token");
    assert!(!turn.contains(".map_or_else(|| reason.clone(), str::to_string)"), "the token replaces the reason instead of standing beside it");
}

#[test]
fn the_daemon_commands_say_what_was_asked_of_systemd_not_what_systemd_did() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let main = std::fs::read_to_string(root.join("src/main.rs")).unwrap();
    assert!(main.contains("systemd was asked to restart {service}, and no daemon was running 30s later."), "the restart sentence asserts systemd restarted the service when only the request succeeded");
    assert!(!main.contains("systemd restarted {service}"), "{}", "the restart sentence claims an outcome nobody observed");
    assert!(main.contains("systemd was asked to stop {service} and {socket}, and no daemon is running now."), "the stop sentence must say what was asked");
    assert!(!main.contains("are stopped, so no \\\n                     command starts it again"), "the stop sentence claims nothing starts the daemon again, while `resolute run` does");
    let isolation = std::fs::read_to_string(root.join("src/setup/isolation.rs")).unwrap();
    assert!(isolation.contains("AppArmor profile: installed. After a daemon restart, check: resolute doctor"), "the AppArmor sentence claims namespace isolation is enabled on the strength of an exit status");
    assert!(!isolation.contains("Restart the daemon to enable namespace isolation."));
    let doctor = std::fs::read_to_string(root.join("src/setup/doctor.rs")).unwrap();
    assert!(doctor.contains("GB RAM, under the {}GB minimum") && !doctor.contains("Resolute recommends {}GB minimum"), "the minimum tier is presented as a recommendation");
}

#[test]
fn a_tool_that_hits_the_filesystem_says_whose_repair_the_error_is() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let exec = source::strip_test_blocks(&std::fs::read_to_string(root.join("src/tools/exec.rs")).unwrap());
    assert!(!exec.contains("format!(\"{}: {err}\", full.display())") && !exec.contains("format!(\"{path}: {err}\")") && !exec.contains("format!(\"{}: {err}\", root.display())"), "a tool hands the model a bare errno it cannot tell its own mistake from the operator's");
    assert!(exec.matches("said_for_io(").count() >= 7, "the exec sites do not go through the one helper that branches on the error kind");
    let memory = source::strip_test_blocks(&std::fs::read_to_string(root.join("src/memory/tool.rs")).unwrap());
    assert!(!memory.contains("format!(\"{}: {e}\", dir.display())") && !memory.contains("format!(\"{}: {e}\", path.display())"), "a memory partition error names nobody");
    let canary = source::strip_test_blocks(&std::fs::read_to_string(root.join("src/tools/canary/state.rs")).unwrap());
    assert!(!canary.contains("format!(\"cannot read {}: {err}\", path.display())"), "a canary state read error names nobody");
}
