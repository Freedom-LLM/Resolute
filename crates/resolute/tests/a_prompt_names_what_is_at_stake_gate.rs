mod common;

use resolute::tools::call::{path_args, summary_args};

const EVERY_TOOL: &[&str] = &[
    "Bash", "Read", "Write", "Edit", "Grep", "Glob", "WebSearch", "WebFetch", "AskUser", "memory",
    "Spawn", "SendMessage", "Retrieve", "Patch", "Tree", "Diff", "Git", "Process", "Notebook",
    "CodeExec", "Todo", "Snapshot", "Convert", "Scan", "Orchestrate", "Canary", "Report",
    "Project", "Schedule", "Offer", "FindTools",
];

#[test]
fn every_tool_says_what_an_operator_needs_to_see_before_approving_it() {
    let silent: Vec<&str> = EVERY_TOOL
        .iter()
        .filter(|tool| summary_args(tool).is_empty())
        .copied()
        .collect();
    assert!(
        silent.is_empty(),
        "these tools name nothing for a permission prompt to summarize, so the \
         prompt falls back to whatever is left - and an operator approves a word \
         chosen by accident rather than the thing at stake: {silent:?}"
    );
}

#[test]
fn control_the_list_is_the_tools_this_build_has() {
    let declared: Vec<&str> = resolute::tools::NATIVE.iter().map(|tool| tool.name).collect();
    let missing: Vec<&&str> = declared
        .iter()
        .filter(|name| !EVERY_TOOL.contains(name))
        .collect();
    assert!(
        missing.is_empty(),
        "this gate checks a list of tools that is no longer the build's list, so a \
         new tool with no summary would pass unseen: {missing:?}"
    );
    assert_eq!(
        declared.len(),
        EVERY_TOOL.len(),
        "the build declares {} tools and this gate names {}",
        declared.len(),
        EVERY_TOOL.len()
    );
}

#[test]
fn what_is_at_stake_for_a_container_is_the_host_it_touches() {
    let named = summary_args("Orchestrate");
    for must in ["volumes", "ports", "image"] {
        assert!(
            named.contains(&must),
            "an Orchestrate prompt does not name `{must}`. The model chooses the \
             host path a container mounts, and an operator who is not shown it is \
             approving something they cannot see: {named:?}"
        );
    }
    assert_eq!(
        named.first(),
        Some(&"volumes"),
        "the host paths a container mounts are not the first thing the operator is \
         shown: {named:?}"
    );
}

#[test]
fn a_tool_whose_risk_is_a_path_still_leads_with_the_path() {
    for tool in ["Read", "Write", "Edit", "Patch", "Notebook", "Scan"] {
        let declared = path_args(tool);
        assert!(
            !declared.is_empty(),
            "{tool} declares no path argument at all, so the comparison below is \
             two empty lists agreeing with each other. `summary_args` has no arm \
             for any of these six and falls through to `path_args`, which makes \
             that comparison a tautology on its own - deleting the arm satisfies \
             it"
        );
        assert_eq!(
            summary_args(tool),
            declared,
            "{tool} declares path arguments and its prompt summary no longer uses \
             them"
        );
        assert!(
            !resolute::session::turn::keeps_the_front_of(tool, &serde_json::Map::new()),
            "{tool}'s prompt keeps the front of its one path, so a deep path is \
             shown as the directories above the file rather than the file that is \
             about to be written"
        );
    }
}

#[test]
fn a_long_summary_keeps_what_matters_most_and_drops_the_rest() {
    use resolute::session::turn::shortened;
    let host = "/a/very/long/host/path/that/an/operator/needs/to/see/before/approving";
    let summary = format!("volumes {{\"{host}\": \"/data\"}}, ports {{\"18080\": \"8080\"}}, image fixture-image:local");
    assert!(
        summary.chars().count() > 60,
        "the fixture is not long enough to be truncated, so this proves nothing"
    );

    use resolute::session::turn::keeps_the_front_of;
    let said = shortened(&summary, keeps_the_front_of("Orchestrate", &serde_json::Map::new()));
    assert!(
        said.contains("/a/very/long/host/path"),
        "a summary longer than the prompt's budget dropped the host path it leads \
         with. Cutting from the START removes exactly what the ordering put first: \
         {said}"
    );
    assert!(
        !said.contains("fixture-image:local"),
        "nothing was dropped, so this is not measuring a truncation: {said}"
    );
    assert!(
        said.ends_with("..."),
        "a truncated summary does not say it was truncated: {said}"
    );
}

#[test]
fn a_canary_target_that_is_not_a_path_keeps_its_head() {
    use resolute::session::turn::{keeps_the_front_of, shortened};

    let mut on_a_file = serde_json::Map::new();
    on_a_file.insert("target_type".into(), serde_json::Value::from("file"));
    on_a_file.insert("target".into(), serde_json::Value::from("/a/deep/path/notes.md"));
    assert!(
        !keeps_the_front_of("Canary", &on_a_file),
        "a canary watching a FILE is identified by the file, so the prompt keeps          the tail"
    );

    let mut on_a_url = serde_json::Map::new();
    on_a_url.insert("target_type".into(), serde_json::Value::from("http"));
    on_a_url.insert(
        "target".into(),
        serde_json::Value::from("https://status.example.com/health?token=abc&verbose=1"),
    );
    assert!(
        keeps_the_front_of("Canary", &on_a_url),
        "a canary watching an http target is not watching a path, and cutting the          front takes the scheme and the host off and leaves the query string"
    );

    let long = "https://status.example.com/health".to_string() + &"?q=1".repeat(30);
    let said = shortened(&long, keeps_the_front_of("Canary", &on_a_url));
    assert!(
        said.starts_with("https://status.example.com"),
        "the host the canary watches was cut off the prompt: {said}"
    );

    assert!(
        !keeps_the_front_of("Canary", &serde_json::Map::new()),
        "the argument-free form has no target_type to read, so it answers for the          path case; the caller that has the arguments is the one that must be used"
    );
}

#[test]
fn a_command_is_identified_by_its_head_and_a_path_by_its_tail() {
    use resolute::session::turn::{keeps_the_front_of, shortened};

    for tool in ["Bash", "Git", "CodeExec", "WebFetch", "Glob", "Spawn"] {
        assert!(
            keeps_the_front_of(tool, &serde_json::Map::new()),
            "{tool} names one argument that is not a path, and its prompt is cut from \
             the front - so what an operator reads is the tail of a command rather \
             than the verb and the first thing it acts on"
        );
    }
    for tool in ["Read", "Write", "Edit", "Patch", "Notebook", "Scan", "Tree"] {
        assert!(
            !keeps_the_front_of(tool, &serde_json::Map::new()),
            "{tool} names a path and its prompt keeps the front, so a deep path is \
             shown as the directories above the file rather than the file"
        );
    }

    let command = format!("rm -rf {}/build", "/a/deep/project".repeat(8));
    let said = shortened(&command, keeps_the_front_of("Bash", &serde_json::Map::new()));
    assert!(
        said.starts_with("rm -rf"),
        "the verb a command starts with was cut off the prompt: {said}"
    );
    assert!(said.ends_with("..."), "{said}");
}

#[test]
fn control_a_single_argument_tool_is_still_cut_from_the_front() {
    use resolute::session::turn::{keeps_the_front_of, shortened};
    let deep = format!("/{}/notes.md", "nested".repeat(30));
    let said = shortened(&deep, keeps_the_front_of("Read", &serde_json::Map::new()));
    assert!(
        said.ends_with("notes.md"),
        "a path whose end identifies it was cut from the end instead of the front: \
         {said}"
    );
    assert!(
        said.starts_with("..."),
        "a truncated path does not say it was truncated: {said}"
    );
}

#[test]
fn a_container_prompt_is_shortened_from_the_end_and_a_path_from_the_front() {
    use resolute::session::turn::keeps_the_front_of;
    assert!(
        keeps_the_front_of("Orchestrate", &serde_json::Map::new()),
        "a container prompt is cut from the front, which removes the host mounts \
         the ordering put first"
    );
    assert!(
        !keeps_the_front_of("Read", &serde_json::Map::new()),
        "a path is cut from the end, which removes the file name that identifies it"
    );
}
