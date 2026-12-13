mod common;

use common::Fixture;

fn write_agent_package(fixture: &Fixture, name: &str, can_message: &[&str]) -> std::path::PathBuf {
    let dir = fixture.root.join(format!("pkg-{name}"));
    std::fs::create_dir_all(&dir).unwrap();
    let access = if can_message.is_empty() {
        String::new()
    } else {
        let list = can_message
            .iter()
            .map(|a| format!("\"{a}\""))
            .collect::<Vec<_>>()
            .join(", ");
        format!("\n[access]\ncan_message = [{list}]\n")
    };
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[agent]\nname = \"{name}\"\nversion = \"1.0.0\"\n\
             summary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
             [identity]\nrole = \"researcher\"\n\
             persona = \"{name} validates every source before surfacing a claim.\"\n\n\
             [runtime]\nmodel = \"test/model\"\n\n\
             [memory]\nscope = \"agent\"\n\n\
             [schedule]\ntype = \"event-driven\"\n{access}"
        ),
    )
    .unwrap();
    dir
}

fn write_team_package(
    fixture: &Fixture,
    team: &str,
    members: &[&str],
    policy: &str,
) -> std::path::PathBuf {
    let dir = fixture.root.join(format!("team-{team}"));
    std::fs::create_dir_all(&dir).unwrap();
    let mut body = format!("[team]\nname = \"{team}\"\nsummary = \"Competitive research\"\n\n");
    for member in members {
        body.push_str(&format!(
            "[[member]]\nagent = \"{member}\"\nrole = \"researcher\"\n\n"
        ));
    }
    body.push_str(policy);
    std::fs::write(dir.join("team.toml"), body).unwrap();
    dir
}

fn tasks(fixture: &Fixture) -> Vec<serde_json::Value> {
    let path = fixture.home().join("tasks").join("tasks.jsonl");
    let text = common::reads::absent_or_read(&path);
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).expect("task index JSON"))
        .collect()
}

fn all_events(fixture: &Fixture) -> Vec<serde_json::Value> {
    let mut out = Vec::new();
    let sessions = fixture.home().join("sessions");
    for entry in common::reads::absent_or_list(&sessions) {
        let text = common::reads::absent_or_read(&entry.path().join("events.jsonl"));
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            out.push(serde_json::from_str(line).expect("event JSON"));
        }
    }
    out
}

fn two_teams(fixture: &Fixture, policy: &str) {
    for (name, can_message) in [
        ("scout", &["auditor"][..]),
        ("writer", &[][..]),
        ("auditor", &[][..]),
    ] {
        let package = write_agent_package(fixture, name, can_message);
        let installed = fixture.cli(&["agent", "install", package.to_str().unwrap()]);
        assert!(installed.ok, "agent install failed: {}", installed.all());
    }
    for (team, members) in [
        ("research-team", &["scout", "writer"][..]),
        ("audit-team", &["auditor"][..]),
    ] {
        let dir = write_team_package(fixture, team, members, policy);
        let installed = fixture.cli(&["team", "install", dir.to_str().unwrap()]);
        assert!(installed.ok, "team install failed: {}", installed.all());
    }
}

#[test]
fn gate_an_agent_can_delegate_to_a_peer_and_the_event_names_it_as_the_assigner() {
    let fixture = Fixture::new("delegpeer");
    two_teams(&fixture, "");

    let assigned = fixture.cli(&[
        "task",
        "assign",
        "writer",
        "Draft the pricing summary",
        "--from",
        "scout",
    ]);
    assert!(
        assigned.all().contains("Assigned"),
        "a peer-to-peer delegation was refused: {}",
        assigned.all()
    );
    assert!(
        assigned.stdout.contains("from scout"),
        "the operator is not told who delegated: {}",
        assigned.stdout
    );

    let recorded = tasks(&fixture);
    assert_eq!(recorded.len(), 1, "one task: {recorded:?}");
    assert_eq!(
        recorded[0]["assigner"], "scout",
        "the assigning entity is the agent, not the operator: {}",
        recorded[0]
    );
    assert_eq!(recorded[0]["assignee"], "writer");

    let events = all_events(&fixture);
    let assignment = events
        .iter()
        .find(|event| event["type"] == "task_assigned")
        .expect("a task_assigned event");
    assert_eq!(
        assignment["payload"]["assigner"], "scout",
        "the log still says the operator assigned it: {assignment}"
    );
    let start = events
        .iter()
        .find(|event| event["type"] == "session_start" && event["payload"]["agent"] == "scout")
        .expect("the assignment session belongs to scout");
    assert_eq!(start["payload"]["agent"], "scout");
}

#[test]
fn gate_cross_team_delegation_is_refused_by_default_and_the_operator_is_not() {
    let fixture = Fixture::new("delegcross");
    two_teams(&fixture, "");

    let refused = fixture.cli(&[
        "task",
        "assign",
        "auditor",
        "Audit the pricing claims",
        "--from",
        "scout",
    ]);
    assert!(
        !refused.ok,
        "cross-team delegation was allowed with the default policy: {}",
        refused.all()
    );
    assert!(
        refused.all().contains("allow_cross_team_delegation"),
        "the refusal must name the key that decided (error copy): {}",
        refused.all()
    );
    assert!(tasks(&fixture).is_empty(), "a refused task was recorded");

    let sovereign = fixture.cli(&["task", "assign", "auditor", "Audit the pricing claims"]);
    assert!(
        sovereign.all().contains("Assigned"),
        "the operator was refused a cross-team assignment: {}",
        sovereign.all()
    );
    let recorded = tasks(&fixture);
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0]["assigner"], "operator");
}

#[test]
fn gate_cross_team_delegation_needs_can_message_even_when_the_flag_allows_it() {
    let fixture = Fixture::new("delegmsg");
    two_teams(
        &fixture,
        "[task_policy]\nallow_cross_team_delegation = true\n",
    );

    let allowed = fixture.cli(&[
        "task",
        "assign",
        "auditor",
        "Audit the pricing claims",
        "--from",
        "scout",
    ]);
    assert!(
        allowed.all().contains("Assigned"),
        "scout has auditor in can_message and the flag is true: {}",
        allowed.all()
    );

    let refused = fixture.cli(&[
        "task",
        "assign",
        "auditor",
        "Audit the pricing claims again",
        "--from",
        "writer",
    ]);
    assert!(
        !refused.ok,
        "writer has an empty can_message list and was allowed out of its team: {}",
        refused.all()
    );
    assert!(
        refused.all().contains("can_message"),
        "the refusal must name the list that decided: {}",
        refused.all()
    );
    assert_eq!(tasks(&fixture).len(), 1, "only scout's task exists");
}

#[test]
fn gate_the_task_limit_stops_an_agent_flooding_a_peer_and_not_the_operator() {
    let fixture = Fixture::new("deleglimit");
    two_teams(&fixture, "[task_policy]\nmax_active_tasks_per_agent = 2\n");

    for n in 1..=2 {
        let assigned = fixture.cli(&[
            "task",
            "assign",
            "writer",
            &format!("Draft the pricing summary {n}"),
            "--from",
            "scout",
        ]);
        assert!(
            assigned.all().contains("Assigned"),
            "assignment {n} of 2 was refused below the limit: {}",
            assigned.all()
        );
    }
    assert_eq!(tasks(&fixture).len(), 2);

    let refused = fixture.cli(&[
        "task",
        "assign",
        "writer",
        "Draft the closing summary",
        "--from",
        "scout",
    ]);
    assert!(
        !refused.ok,
        "a third task was accepted over max_active_tasks_per_agent = 2: {}",
        refused.all()
    );
    assert!(
        refused.all().contains("max_active_tasks_per_agent"),
        "the refusal must name the key that decided: {}",
        refused.all()
    );
    assert_eq!(tasks(&fixture).len(), 2, "the refused task was recorded");

    let sovereign = fixture.cli(&["task", "assign", "writer", "Draft the closing summary"]);
    assert!(
        sovereign.all().contains("Assigned"),
        "the operator was held to an agent's task limit: {}",
        sovereign.all()
    );
    assert_eq!(tasks(&fixture).len(), 3);
}

#[test]
fn gate_a_task_with_no_deadline_takes_the_teams_timeout_and_can_expire() {
    let fixture = Fixture::new("delegdeadline");
    two_teams(&fixture, "[task_policy]\ntask_timeout_sec = 60\n");

    let assigned = fixture.cli(&["task", "assign", "writer", "Draft the summary"]);
    assert!(
        assigned.all().contains("Assigned"),
        "assign failed: {}",
        assigned.all()
    );

    let recorded = tasks(&fixture);
    assert_eq!(recorded.len(), 1);
    let by = recorded[0]["deadline"].as_i64().unwrap_or_else(|| {
        panic!(
            "no --deadline and no default, or a deadline not kept as a time: the `expired` \
             state is unreachable for this task: {}",
            recorded[0]
        )
    });
    let deadline = resolute::events::clock::iso8601(by);
    let deadline = deadline.as_str();
    let assigned_ts = recorded[0]["assigned_ts"].as_str().expect("assigned_ts");
    let at = resolute::events::clock::epoch_from_iso8601(assigned_ts).expect("assigned_ts parses");
    assert_eq!(
        by - at,
        60,
        "the deadline is not the team's task_timeout_sec: {assigned_ts} -> {deadline}"
    );

    let events = all_events(&fixture);
    let assignment = events
        .iter()
        .find(|event| event["type"] == "task_assigned")
        .expect("a task_assigned event");
    assert_eq!(
        assignment["payload"]["deadline"].as_str(),
        Some(deadline),
        "the event and the index disagree about the deadline: {assignment}"
    );

    let lone = write_agent_package(&fixture, "lone", &[]);
    let installed = fixture.cli(&["agent", "install", lone.to_str().unwrap()]);
    assert!(installed.ok, "agent install failed: {}", installed.all());
    let assigned = fixture.cli(&["task", "assign", "lone", "Do the thing"]);
    assert!(
        assigned.all().contains("Assigned"),
        "assign failed: {}",
        assigned.all()
    );
    let teamless = tasks(&fixture)
        .into_iter()
        .find(|task| task["assignee"] == "lone")
        .expect("the teamless task");
    assert!(
        teamless["deadline"].is_null(),
        "a deadline was manufactured for an agent with no [task_policy]: {teamless}"
    );
}

#[test]
fn gate_an_assigner_that_is_not_installed_or_not_on_a_team_is_told_which() {
    let fixture = Fixture::new("delegwho");
    two_teams(&fixture, "");

    let unknown = fixture.cli(&["task", "assign", "writer", "Draft it", "--from", "ghost"]);
    assert!(!unknown.ok, "an uninstalled assigner was accepted");
    assert!(
        unknown.all().contains("ghost") && unknown.all().contains("agent list"),
        "the refusal must name the agent and where to look: {}",
        unknown.all()
    );

    let lone = write_agent_package(&fixture, "lone", &[]);
    let installed = fixture.cli(&["agent", "install", lone.to_str().unwrap()]);
    assert!(installed.ok, "agent install failed: {}", installed.all());
    let teamless = fixture.cli(&["task", "assign", "writer", "Draft it", "--from", "lone"]);
    assert!(!teamless.ok, "an assigner on no team was accepted");
    assert!(
        teamless.all().contains("team.toml"),
        "the refusal must say what would grant it: {}",
        teamless.all()
    );
    assert!(tasks(&fixture).is_empty(), "a refused task was recorded");
}

#[test]
fn gate_the_task_limit_refuses_first_when_the_index_did_not_read_whole() {
    let fixture = Fixture::new("deleglimitpartial");
    two_teams(&fixture, "[task_policy]\nmax_active_tasks_per_agent = 2\n");

    for n in 1..=2 {
        let assigned = fixture.cli(&[
            "task",
            "assign",
            "writer",
            &format!("Draft the pricing summary {n}"),
            "--from",
            "scout",
        ]);
        assert!(
            assigned.all().contains("Assigned"),
            "assignment {n} of 2 was refused below the limit: {}",
            assigned.all()
        );
    }

    let index = fixture.home().join("tasks").join("tasks.jsonl");
    let whole = std::fs::read_to_string(&index).unwrap();
    let mut lines: Vec<&str> = whole.lines().collect();
    assert_eq!(lines.len(), 2, "the fixture did not leave two task lines");
    lines[0] = "this line is not a task record";
    std::fs::write(&index, format!("{}\n", lines.join("\n"))).unwrap();

    let refused = fixture.cli(&[
        "task",
        "assign",
        "writer",
        "Draft the closing summary",
        "--from",
        "scout",
    ]);
    assert!(
        !refused.ok,
        "PRECONDITION, not the measurement: a later check refuses a partial index too, \
         so this only establishes that some refusal happened and the message below is \
         that refusal: {}",
        refused.all()
    );
    assert!(
        refused.all().contains("delegation limit"),
        "THE MEASUREMENT: the limit is what this assignment turned on, and the refusal \
         came from a later check that speaks about task ids instead, so the count that \
         decides the limit was taken from a reading short by every line that did not \
         read: {}",
        refused.all()
    );
}

#[test]
fn gate_a_partial_index_names_the_line_the_repair_and_reports_the_fault_once() {
    let fixture = Fixture::new("partialnotice");
    two_teams(&fixture, "");

    let assigned = fixture.cli(&[
        "task",
        "assign",
        "writer",
        "Draft the pricing summary",
        "--from",
        "scout",
    ]);
    assert!(assigned.all().contains("Assigned"), "{}", assigned.all());

    let index = fixture.home().join("tasks").join("tasks.jsonl");
    let whole = std::fs::read_to_string(&index).unwrap();
    std::fs::write(&index, format!("{whole}{{\n")).unwrap();

    let listed = fixture.cli(&["task", "list"]);
    let said = listed.all();

    assert!(
        listed.stdout.contains("Draft the pricing summary"),
        "the record that reads was not listed, so the operator lost the tasks the index \
         can still answer for: {said}"
    );
    assert!(
        said.contains("line 2"),
        "the notice does not name the line the operator has to repair, so the \
         instruction to repair it cannot be followed: {said}"
    );
    assert!(
        said.contains("resolute doctor --fix"),
        "the notice names no way to rebuild the index once the line is gone: {said}"
    );
    assert!(
        !listed.ok,
        "a listing built from part of the index reported success: {said}"
    );

    assert_eq!(
        said.matches("is not a task record").count(),
        1,
        "the same fault is reported more than once in a single command, and the two \
         reports do not give the same next step: {said}"
    );

    std::fs::write(&index, &whole).unwrap();
    let healthy = fixture.cli(&["task", "list"]);
    assert!(
        healthy.ok && healthy.stdout.contains("Draft the pricing summary"),
        "the listing stopped working on an index that reads whole: {}",
        healthy.all()
    );
    assert!(
        !healthy.all().contains("could not be read whole"),
        "an index that reads whole was reported as partial: {}",
        healthy.all()
    );
}

fn install_teams(fixture: &Fixture, agents: &[&str], teams: &[(&str, &[&str])]) {
    for name in agents {
        let package = write_agent_package(fixture, name, &[]);
        let installed = fixture.cli(&["agent", "install", package.to_str().unwrap()]);
        assert!(installed.ok, "agent install failed: {}", installed.all());
    }
    for (team, members) in teams {
        let dir = write_team_package(fixture, team, members, "");
        let installed = fixture.cli(&["team", "install", dir.to_str().unwrap()]);
        assert!(installed.ok, "team install failed: {}", installed.all());
    }
}

#[test]
fn gate_an_agent_on_two_teams_delegates_through_the_one_it_shares() {
    let fixture = Fixture::new("delegtwoteams");
    install_teams(
        &fixture,
        &["scout", "writer", "auditor"],
        &[("a-team", &["scout", "auditor"]), ("z-team", &["scout", "writer"])],
    );

    let assigned = fixture.cli(&["task", "assign", "writer", "Draft it", "--from", "scout"]);
    assert!(
        assigned.ok && assigned.all().contains("Assigned"),
        "a delegation inside a team both agents share was refused: {}",
        assigned.all()
    );
    let recorded = tasks(&fixture);
    assert_eq!(recorded.len(), 1, "{recorded:?}");
    assert_eq!(recorded[0]["team"], "z-team", "{recorded:?}");
}

#[test]
fn gate_a_rebuilt_index_keeps_the_team_the_task_went_through() {
    let fixture = Fixture::new("delegteamrebuild");
    install_teams(
        &fixture,
        &["scout", "writer"],
        &[("a-team", &["writer"]), ("z-team", &["scout", "writer"])],
    );

    let assigned = fixture.cli(&["task", "assign", "writer", "Draft it", "--from", "scout"]);
    assert!(assigned.ok, "{}", assigned.all());
    let event = all_events(&fixture)
        .into_iter()
        .find(|e| e["type"] == "task_assigned")
        .expect("the assignment was logged");
    assert_eq!(event["payload"]["team"], "z-team", "{event}");

    let index = fixture.home().join("tasks").join("tasks.jsonl");
    std::fs::remove_file(&index).unwrap();
    let listed = fixture.cli(&["task", "list"]);
    assert!(listed.ok, "{}", listed.all());
    let rebuilt = tasks(&fixture);
    assert_eq!(rebuilt.len(), 1, "the index was not rebuilt: {}", listed.all());
    assert_eq!(rebuilt[0]["team"], "z-team", "{rebuilt:?}");
}

#[test]
fn gate_a_team_file_that_cannot_be_read_is_named_not_read_as_no_team() {
    let fixture = Fixture::new("delegunreadteam");
    install_teams(&fixture, &["scout", "writer"], &[]);
    let broken = fixture.home().join("teams").join("research-team");
    std::fs::create_dir_all(&broken).unwrap();
    std::fs::write(broken.join("team.toml"), "[team\nname = ").unwrap();

    let assigned = fixture.cli(&["task", "assign", "writer", "Draft it", "--from", "scout"]);
    assert!(!assigned.ok, "an assignment went ahead on a team nobody could read");
    assert!(
        assigned.all().contains("research-team") && assigned.all().contains("Nothing was assigned"),
        "the refusal must name the file it could not read: {}",
        assigned.all()
    );
    assert!(tasks(&fixture).is_empty(), "a refused task was recorded");

    let listed = fixture.cli(&["team", "list"]);
    assert!(!listed.ok, "a list missing a team it could not read claimed success");
    assert!(listed.all().contains("research-team"), "{}", listed.all());

    let shown = fixture.cli(&["team", "show", "research-team"]);
    assert!(!shown.ok, "{}", shown.all());
    assert!(shown.all().contains("cannot be shown"), "{}", shown.all());
    assert!(!shown.all().contains("No team named"), "{}", shown.all());

    use std::os::unix::fs::PermissionsExt;
    let locked = fixture.home().join("teams").join("locked-team");
    std::fs::create_dir_all(&locked).unwrap();
    let file = locked.join("team.toml");
    std::fs::write(&file, "[team]\nname = \"locked-team\"\nsummary = \"s\"\n\n[[member]]\nagent = \"scout\"\nrole = \"r\"\n").unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
    let readable_anyway = std::fs::read_to_string(&file).is_ok();
    let listed = fixture.cli(&["team", "list"]);
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(!readable_anyway, "this account reads a 0000 file, so the case cannot be staged");
    assert!(
        listed.all().contains("locked-team") && listed.all().contains("cannot be read"),
        "a team file that could not be read vanished from the list: {}",
        listed.all()
    );
}

#[test]
fn gate_a_second_team_of_one_name_is_refused_not_installed_over_the_first() {
    let fixture = Fixture::new("teamsamename");
    install_teams(&fixture, &["scout", "writer"], &[("research-team", &["scout", "writer"])]);
    let installed = fixture.home().join("teams").join("research-team").join("team.toml");
    let before = std::fs::read_to_string(&installed).unwrap();

    let again = write_team_package(&fixture, "research-team", &["scout", "writer"], "");
    let same = fixture.cli(&["team", "install", again.to_str().unwrap()]);
    assert!(same.ok && same.all().contains("already installed"), "{}", same.all());

    let other = fixture.root.join("team-research-team-2");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(
        other.join("team.toml"),
        "[team]\nname = \"research-team\"\nsummary = \"Something else\"\n\n[[member]]\nagent = \"scout\"\nrole = \"lead\"\n",
    )
    .unwrap();
    let over = fixture.cli(&["team", "install", other.to_str().unwrap()]);
    assert!(!over.ok, "a second team of the same name was installed: {}", over.all());
    assert!(over.all().contains("team uninstall research-team"), "{}", over.all());
    assert_eq!(std::fs::read_to_string(&installed).unwrap(), before, "the installed team was overwritten");
}

#[test]
fn a_deadline_is_read_as_a_time_or_refused_and_the_index_keeps_the_time() {
    let fixture = Fixture::new("delegdeadlineforms");
    two_teams(&fixture, "");

    for said in ["tomorrow", "30-09-2126", "2126-02-30", "2126-09-30T25:00"] {
        let refused = fixture.cli(&["task", "assign", "writer", "Draft the summary", "--deadline", said]);
        assert!(!refused.ok, "`--deadline {said}` was accepted: {}", refused.all());
        assert!(
            refused.all().contains(&format!("`{said}` is not a deadline this reads"))
                && refused.all().contains("YYYY-MM-DDTHH:MM")
                && refused.all().contains("No task was assigned"),
            "`--deadline {said}` was not refused in words that give the forms: {}",
            refused.all()
        );
    }
    assert!(tasks(&fixture).is_empty(), "a refused deadline still assigned a task: {:?}", tasks(&fixture));

    for (said, kept) in [
        ("2126-09-30", "2126-09-30T23:59:59Z"),
        ("2126-09-30T17:00", "2126-09-30T17:00:00Z"),
        ("2126-09-30T17:00:00+02:00", "2126-09-30T15:00:00Z"),
    ] {
        let assigned = fixture.cli(&["task", "assign", "writer", said, "--deadline", said]);
        assert!(assigned.all().contains("Assigned"), "`--deadline {said}` was refused: {}", assigned.all());
        let recorded = tasks(&fixture);
        let row = recorded.iter().find(|task| task["description"] == said).expect("the task");
        let at = row["deadline"].as_i64().unwrap_or_else(|| panic!("the deadline is not kept as a time: {row}"));
        assert_eq!(resolute::events::clock::iso8601(at), kept, "`--deadline {said}`");
    }
}

#[test]
fn gate_an_assignment_the_index_cannot_record_stops_and_wakes_no_one() {
    let fixture = Fixture::new("delegunrecorded");
    two_teams(&fixture, "");
    let lock = fixture.home().join("tasks").join(resolute::storage::lock::lock_name_of("tasks.jsonl"));
    std::fs::create_dir_all(&lock).unwrap();

    let assigned = fixture.cli(&["task", "assign", "writer", "Draft the summary"]);
    let said = assigned.all();
    assert!(
        said.contains("the task was not assigned"),
        "the refusal this row exists for was not reached, so it measured nothing:\n{said}"
    );
    assert!(!assigned.ok, "an assignment the index refused exited as a success:\n{said}");
    assert!(
        !said.contains("Assigned t_") && !said.contains("woke and worked"),
        "an assignment the index refused was announced or worked:\n{said}"
    );
    assert!(tasks(&fixture).is_empty(), "the refused assignment is in the index");

    std::fs::remove_dir(&lock).unwrap();
    let again = fixture.cli(&["task", "assign", "writer", "Draft the summary"]);
    assert!(
        again.all().contains("Assigned"),
        "the control: with the index free the same assignment is made:\n{}",
        again.all()
    );
}
