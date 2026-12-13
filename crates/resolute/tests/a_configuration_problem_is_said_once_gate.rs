mod common;

use common::Fixture;

const UNEXPORTED: &str = "RESOLUTE_A_VARIABLE_NOTHING_EXPORTS";

fn said(run: &common::Run, needle: &str) -> usize {
    run.all().matches(needle).count()
}

#[test]
fn a_configuration_problem_is_said_once_by_every_command_that_reads_it() {
    let fixture = Fixture::new("saidonce");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"probe/model\"\n\
         api_key = \"${{{UNEXPORTED}}}\"\n\n\
         [secrets]\nservice_token = \"a-configured-value\"\n"
    ));

    for args in [
        vec!["config", "check"],
        vec!["config", "show"],
        vec!["config", "get", "secrets.service_token"],
        vec!["config", "show", "--secrets"],
        vec!["mcp", "list"],
    ] {
        let run = fixture.cli(&args);
        assert_eq!(
            said(&run, UNEXPORTED),
            1,
            "`resolute {}` names the same configuration problem {} times, so an \
             operator counting problems counts one problem twice:\n{}",
            args.join(" "),
            said(&run, UNEXPORTED),
            run.all()
        );
    }
}

#[test]
fn a_command_that_cannot_read_the_configuration_still_refuses() {
    let fixture = Fixture::new("saidoncecode");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"probe/model\"\n\
         api_key = \"${{{UNEXPORTED}}}\"\n"
    ));

    for args in [
        vec!["config", "show"],
        vec!["config", "get", "model.id"],
        vec!["mcp", "list"],
    ] {
        let run = fixture.cli(&args);
        assert!(
            run.code() != 0,
            "`resolute {}` reports a configuration it could not read as success:\n{}",
            args.join(" "),
            run.all()
        );
    }
}

#[test]
fn a_secrets_file_that_is_not_there_yet_holds_no_secrets_and_still_loads() {
    let fixture = Fixture::new("secretsnotyet");
    let elsewhere = fixture.home().join("keys").join("mine.toml");
    fixture.write_config(&format!(
        "secrets_file = \"{}\"\n\n[model]\nbackend = \"custom\"\nid = \"probe/model\"\n",
        elsewhere.display()
    ));
    assert!(
        !elsewhere.exists(),
        "the file is already there, so nothing here is about a file that is not"
    );

    let shown = fixture.cli(&["config", "show"]);
    assert_eq!(
        shown.code(),
        0,
        "an operator who names where their keys will live cannot read their own \
         configuration until they have put a key in it:\n{}",
        shown.all()
    );
    assert!(
        shown.stdout.contains("probe/model"),
        "the configuration did not load, so the first key could never be written \
         into the file it names:\n{}",
        shown.all()
    );

    let checked = fixture.cli(&["config", "check"]);
    assert!(
        checked.code() != 0 && checked.all().contains("secrets_file"),
        "`config check` passes over a secrets file that is not there:\n{}",
        checked.all()
    );
    let lines = checked
        .all()
        .lines()
        .filter(|line| line.contains("secrets_file"))
        .count();
    assert_eq!(
        lines,
        1,
        "`config check` reports the secrets file on {lines} lines:\n{}",
        checked.all()
    );
    assert!(
        checked.all().contains(&elsewhere.display().to_string()),
        "`config check` does not say which file is not there:\n{}",
        checked.all()
    );
}

#[test]
fn a_secrets_file_that_is_there_and_will_not_parse_is_refused_once() {
    let fixture = Fixture::new("secretsbroken");
    let elsewhere = fixture.home().join("keys").join("mine.toml");
    std::fs::create_dir_all(elsewhere.parent().expect("a parent directory"))
        .expect("a directory for the secrets file");
    std::fs::write(&elsewhere, "service_token = \n").expect("a secrets file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&elsewhere, std::fs::Permissions::from_mode(0o600))
            .expect("a secrets file only its owner can read");
    }
    fixture.write_config(&format!(
        "secrets_file = \"{}\"\n\n[model]\nbackend = \"custom\"\nid = \"probe/model\"\n",
        elsewhere.display()
    ));

    let run = fixture.cli(&["config", "check"]);
    assert!(
        run.code() != 0,
        "a secrets file that is there and cannot be read is accepted:\n{}",
        run.all()
    );
    let named = said(&run, &elsewhere.display().to_string());
    assert_eq!(
        named,
        1,
        "the unreadable secrets file is named {named} times, so one problem reads \
         as several:\n{}",
        run.all()
    );
}

#[test]
fn an_unknown_table_is_named_once_and_its_fate_is_said_once() {
    let fixture = Fixture::new("saidoncetable");
    fixture.write_config("[a_table_this_binary_does_not_read]\nfoo = 1\n");

    let run = fixture.cli(&["config", "check"]);
    assert_eq!(
        said(&run, "a_table_this_binary_does_not_read"),
        1,
        "the same unrecognized table is named {} times:\n{}",
        said(&run, "a_table_this_binary_does_not_read"),
        run.all()
    );
    assert!(
        run.all().contains("Nothing under it is read."),
        "an unrecognized table is not a setting with a default, and nothing says \
         what becomes of what it holds:\n{}",
        run.all()
    );
    assert!(
        !run.all().contains("Using the built-in default"),
        "an unrecognized table has no built-in default to fall back to:\n{}",
        run.all()
    );
    assert_eq!(
        said(&run, "Nothing under it is read."),
        1,
        "an operator reads {} accounts of what became of an unrecognized table:\n{}",
        said(&run, "Nothing under it is read."),
        run.all()
    );
}

#[test]
fn a_row_of_an_unknown_array_of_tables_is_told_the_same_thing() {
    let fixture = Fixture::new("saidoncerows");
    fixture.write_config(
        "[[an_array_of_tables_this_binary_does_not_read]]\nfoo = 1\n\
         [[an_array_of_tables_this_binary_does_not_read]]\nfoo = 2\n",
    );

    let run = fixture.cli(&["config", "check"]);
    assert_eq!(
        said(&run, "an_array_of_tables_this_binary_does_not_read"),
        1,
        "the same unrecognized array of tables is named {} times:\n{}",
        said(&run, "an_array_of_tables_this_binary_does_not_read"),
        run.all()
    );
    assert!(
        run.all().contains("Nothing under it is read."),
        "rows an operator writes under a heading this binary does not read hold no \
         setting with a default, and nothing says what becomes of them:\n{}",
        run.all()
    );
    assert!(
        !run.all().contains("Using the built-in default"),
        "an unrecognized array of tables has no built-in default to fall back \
         to:\n{}",
        run.all()
    );
}

#[test]
fn an_unknown_key_under_a_known_table_falls_back_to_the_default() {
    let fixture = Fixture::new("saidoncescalar");
    fixture.write_config("[dashboard]\na_key_this_binary_does_not_read = 3\n");

    let run = fixture.cli(&["config", "check"]);
    assert_eq!(
        said(&run, "a_key_this_binary_does_not_read"),
        1,
        "the same unrecognized key is named {} times:\n{}",
        said(&run, "a_key_this_binary_does_not_read"),
        run.all()
    );
    assert!(
        run.all().contains("dashboard.a_key_this_binary_does_not_read"),
        "an unrecognized key is named without the table it sits under:\n{}",
        run.all()
    );
    assert!(
        run.all().contains("Using the built-in default"),
        "a key that stands where a setting stands is dropped and nothing says the \
         default is what is in force:\n{}",
        run.all()
    );
}

#[test]
fn a_hook_that_will_not_load_is_named_by_config_check_and_the_file_is_not_called_current() {
    let fixture = Fixture::new("checkhook");
    fixture.write_config("[hooks.custom.notify]\nscope = \"project\"\n");
    let run = fixture.cli(&["config", "check"]);
    assert!(
        said(&run, "hook `notify`") == 1 && run.all().contains("`event`") && run.all().contains("`command`"),
        "config check does not name, once, the hook that will not load and what it lacks:\n{}",
        run.all()
    );
    assert!(
        !run.all().contains("up to date") && !run.ok,
        "config check calls a file current while a hook in it will not load:\n{}",
        run.all()
    );
    fixture.write_config("[hooks.custom.notify]\nevent = \"session_end\"\ncommand = \"/bin/true\"\n");
    let fine = fixture.cli(&["config", "check"]);
    assert!(
        !fine.all().contains("hook `notify`") && fine.ok,
        "the control failed: a hook that loads is named as a fault, or the check fails:\n{}",
        fine.all()
    );
}

#[test]
fn a_server_block_that_cannot_start_is_named_by_config_check() {
    let fixture = Fixture::new("checkmcp");
    fixture.write_config("[mcp.servers.nocmd]\ntransport = \"stdio\"\n");
    let run = fixture.cli(&["config", "check"]);
    assert!(
        said(&run, "MCP server `nocmd`") == 1 && run.all().contains("no `command`"),
        "config check does not name, once, the server block that has nothing to start:\n{}",
        run.all()
    );
    assert!(!run.all().contains("up to date") && !run.ok, "config check calls the file current:\n{}", run.all());
    fixture.write_config("[mcp.servers.fine]\ntransport = \"stdio\"\ncommand = \"/bin/true\"\n");
    let fine = fixture.cli(&["config", "check"]);
    assert!(
        !fine.all().contains("MCP server `fine`") && fine.ok,
        "the control failed: a server block with a command is named as a fault:\n{}",
        fine.all()
    );
}

#[test]
fn a_standing_grant_that_grants_nothing_is_named_by_config_check() {
    let fixture = Fixture::new("checkgrants");
    fixture.write_config("[[grants]]\ntool = \"Read\"\n\n[[grants]]\ntool = \"NoSuchTool\"\nscope = \"evidence:./**\"\n");
    let run = fixture.cli(&["config", "check"]);
    assert!(
        run.all().contains("row 1 for `Read` names no `scope`") && run.all().contains("row 2 names `NoSuchTool`"),
        "config check does not name the standing grants that grant nothing:\n{}",
        run.all()
    );
    assert!(!run.ok, "config check passes a file whose standing grants grant nothing:\n{}", run.all());
    fixture.write_config("[[grants]]\ntool = \"Read\"\nscope = \"evidence:./**\"\n\n[[grants]]\ntool = \"mcp__ledger__read\"\nscope = \"evidence:./**\"\n");
    let fine = fixture.cli(&["config", "check"]);
    assert!(
        !fine.all().contains("[[grants]]") && fine.ok,
        "the control failed: a native and an MCP tool grant were named as faults:\n{}",
        fine.all()
    );
}

#[test]
fn a_standing_grant_whose_tool_is_spelled_in_the_wrong_case_is_named_with_the_right_spelling() {
    let fixture = Fixture::new("checkgrantcase");
    fixture.write_config("[[grants]]\ntool = \"bash\"\nscope = \"evidence:./**\"\n");
    let run = fixture.cli(&["config", "check"]);
    assert!(
        run.all().contains("row 1 names `bash`") && run.all().contains("tool = \"Bash\""),
        "a standing grant for `bash` passed config check, and it grants nothing because tools are matched by their exact name:\n{}",
        run.all()
    );
    assert!(!run.ok, "config check passes a standing grant that grants nothing:\n{}", run.all());
    fixture.write_config("[[grants]]\ntool = \"Bash\"\nscope = \"evidence:./**\"\n");
    let fine = fixture.cli(&["config", "check"]);
    assert!(!fine.all().contains("[[grants]]") && fine.ok, "the control failed: a grant for `Bash` was named as a fault:\n{}", fine.all());
}

#[test]
fn a_provider_with_no_address_this_build_can_call_is_named_by_config_check() {
    let fixture = Fixture::new("checkproviders");
    fixture.write_config("[providers.mybox]\nlabel = \"My box\"\n\n[providers.other]\nbase_url = \"ftp://x.example\"\n");
    let run = fixture.cli(&["config", "check"]);
    assert!(
        run.all().contains("`providers.mybox` names no `base_url`") && run.all().contains("`providers.other.base_url`"),
        "config check does not name the providers that have nowhere to send a request:\n{}",
        run.all()
    );
    assert!(!run.ok, "config check passes providers that cannot be reached:\n{}", run.all());
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"x/y\"\nbase_url = \"ftp://x.example\"\n");
    let model = fixture.cli(&["config", "check"]);
    assert!(
        model.all().contains("`model.base_url`") && !model.ok,
        "config check passes a model whose endpoint this build cannot call:\n{}",
        model.all()
    );
    fixture.write_config("[providers.mybox]\nbase_url = \"http://127.0.0.1:9/v1\"\n\n[providers.ollama]\nlabel = \"Local\"\n");
    let fine = fixture.cli(&["config", "check"]);
    assert!(
        !fine.all().contains("providers.") && fine.ok,
        "the control failed: a provider with an address, or a catalog one without, was named as a fault:\n{}",
        fine.all()
    );
}

#[test]
fn a_relay_rule_between_servers_that_are_not_configured_is_named() {
    let fixture = Fixture::new("checkrelay");
    fixture.write_config("[[mcp_relay]]\nid = \"r1\"\nsource = \"ghost\"\ntarget = \"phantom\"\nallowed_tools = [\"read\"]\nenabled = true\n");
    let checked = fixture.cli(&["config", "check"]);
    let listed = fixture.cli(&["mcp", "relay", "list"]);
    for (what, run) in [("config check", &checked), ("relay list", &listed)] {
        assert!(
            run.all().contains("names `ghost` as its source") && run.all().contains("names `phantom` as its target"),
            "{what} does not name the relay ends that are no configured server:\n{}",
            run.all()
        );
    }
    assert!(!checked.ok, "config check passes a relay that relays nothing:\n{}", checked.all());
    fixture.write_config("[mcp.servers.ghost]\ncommand = \"/bin/true\"\n\n[mcp.servers.phantom]\ncommand = \"/bin/true\"\n\n[[mcp_relay]]\nid = \"r1\"\nsource = \"ghost\"\ntarget = \"phantom\"\nallowed_tools = [\"read\"]\nenabled = true\n");
    let fine = fixture.cli(&["mcp", "relay", "list"]);
    assert!(
        !fine.all().contains("relays nothing"),
        "the control failed: a relay between two configured servers was named as a fault:\n{}",
        fine.all()
    );
}
