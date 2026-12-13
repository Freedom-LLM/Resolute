mod common;
use std::collections::BTreeSet;

fn surface() -> BTreeSet<Vec<String>> {
    let mut paths = BTreeSet::new();
    for group in resolute::cli::GROUPS {
        for command in group.commands { paths.insert(vec![command.to_string()]); }
    }
    for line in resolute::cli::help_cmd::COMMANDS.lines() {
        for clause in line.trim_start_matches("usage: ").split(" | ") {
            if let Some(rest) = clause.trim().strip_prefix("resolute ") {
                let words = rest.split_whitespace().take_while(|s| s.chars().all(|c| c.is_ascii_lowercase() || c == '-')).map(str::to_string).collect::<Vec<_>>();
                if !words.is_empty() { paths.insert(words); }
            }
        }
    }
    for (verb, subs) in resolute::cli::SUBCOMMANDS {
        for sub in *subs { paths.insert(vec![verb.to_string(), sub.to_string()]); }
    }
    paths
}

#[test]
fn every_command_path_refuses_a_flag_it_does_not_read() {
    let fixture = common::Fixture::new("command-flags");
    let paths = surface();
    assert!(paths.len() > 60, "the command walk must reach the declared surface");
    let mut failures = Vec::new();
    for mut path in paths {
        if path[0] == "resume" { path.push("session-fixture".into()); }
        path.push("--nonsense-flag".into());
        let args = path.iter().map(String::as_str).collect::<Vec<_>>();
        match resolute::cli::parse_globals(&args) {
            Err(why) if why.contains("--nonsense-flag") => {
                if !matches!(args[0], "run" | "resume") {
                    let result = fixture.cli(&args);
                    assert!(!result.ok && result.all().contains("--nonsense-flag"), "{}: {}", args.join(" "), result.all());
                }
            }
            other => failures.push(format!("{}: {other:?}",args.join(" "))),
        }
    }
    assert!(failures.is_empty(), "each flag must be read or named in a refusal:\n{}", failures.join("\n"));
}

#[test]
fn run_and_resume_preserve_prompt_arguments_after_the_separator() {
    let held = resolute::cli::parse_globals(&["--config", "list", "models", "--no-color", "add", "--id", "test-model", "--backend", "custom"]).unwrap();
    assert_eq!(held.config.as_deref(), Some("list"));
    assert!(held.no_color);
    for verb in ["run", "resume"] {
        let mut quoted = vec![verb];
        if verb == "resume" { quoted.push("session-fixture"); }
        quoted.extend(["--model", "test-model", "Explain --nonsense-flag and --json"]);
        let held = resolute::cli::parse_globals(&quoted).unwrap();
        assert!(!held.json);
        let offset = if verb == "resume" {2} else {1};
        let tail = held.rest[offset..].iter().map(String::as_str).collect::<Vec<_>>();
        let parsed = resolute::cli::run::parse(&tail).unwrap();
        assert_eq!(parsed.task.as_deref(), Some("Explain --nonsense-flag and --json"));
        assert_eq!(parsed.model.as_deref(), Some("test-model"));
        let mut args=vec![verb];
        if verb == "resume" { args.push("session-fixture"); }
        args.extend(["--", "--nonsense-flag", "explain --json"]);
        let globals=resolute::cli::parse_globals(&args).unwrap();
        assert!(!globals.json, "prompt text must not enable an output flag");
        let offset=if verb == "resume" {2} else {1};
        let tail=globals.rest[offset..].iter().map(String::as_str).collect::<Vec<_>>();
        let run=resolute::cli::run::parse(&tail).unwrap();
        assert_eq!(run.task.as_deref(),Some("--nonsense-flag explain --json"));
    }
}

const RUN_FLAGS_A_TEST_MAY_PUT_TO_THE_BINARY: &[&[&str]] = &[
    &["--no-setup"],
    &["--yes-fs-read", "1"],
    &["--max-turns", "1"],
    &["--timeout", "1"],
    &["--model", "test-model"],
    &["--mode", "standard"],
    &["--skill", "a-skill"],
    &["--agent", "an-agent"],
];

#[test]
fn the_binary_reads_every_flag_run_declares_it_takes() {
    let fixture = common::Fixture::new("run-flags");
    assert!(
        RUN_FLAGS_A_TEST_MAY_PUT_TO_THE_BINARY.len() >= 8,
        "the walk puts fewer flags to the binary than `run` declares"
    );
    let mut refused = Vec::new();
    for given in RUN_FLAGS_A_TEST_MAY_PUT_TO_THE_BINARY {
        let mut args = vec!["run", "--no-setup"];
        args.extend(given.iter().copied());
        args.push("say hello");
        let result = fixture.cli(&args);
        let said = result.all();
        println!("$ resolute {}\n{said}", args.join(" "));
        if said.contains("does not take") {
            refused.push(format!("{}: {said}", args.join(" ")));
        }
    }
    assert!(
        refused.is_empty(),
        "`run` declares these and the binary refuses them, so `run` refuses a flag it \
         declares:\n{}",
        refused.join("\n")
    );
}

#[test]
fn a_flag_where_a_session_id_goes_is_not_read_as_a_session_id() {
    let fixture = common::Fixture::new("resume-flags");
    let result = fixture.cli(&["resume", "--no-setup"]);
    let said = result.all();
    println!("{said}");
    assert!(!result.ok, "a resume with no session named succeeded: {said}");
    assert!(
        said.contains("usage: resolute resume"),
        "a flag standing where the session id goes was read as the name of a session: \
         {said}"
    );
}

#[test]
fn session_approve_reads_the_call_flag_it_documents() {
    let fixture = common::Fixture::new("approve-call");
    let refused = fixture.cli(&["session", "approve", "s_x", "yes", "because", "--call", "c1"]).all();
    assert!(
        !refused.contains("does not take"),
        "`session approve` documents `--call` and the binary refuses it:\n{refused}"
    );
    let bogus = fixture.cli(&["session", "approve", "s_x", "yes", "--nope"]).all();
    assert!(
        bogus.contains("does not take"),
        "the control failed: a flag session approve does not take was accepted:\n{bogus}"
    );
}
