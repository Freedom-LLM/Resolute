mod common;

use common::Fixture;
use resolute::agents::tasks::{Priority, TaskRecord};

fn epoch_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

fn record(task_id: &str, assignee: &str, assigned: i64) -> TaskRecord {
    TaskRecord {
        task_id: task_id.into(),
        assigner: "operator".into(),
        assignee: assignee.into(),
        description: format!("work for {task_id}"),
        priority: Priority::Normal,
        deadline: None,
        assigned_ts: resolute::events::clock::iso8601(assigned),
        completed_ts: None,
        success: None,
        result: None,
        results_after_cancel: Vec::new(),
        team: None,
        expired: false,
        assigner_session: None,
        assignee_session: None,
    }
}

fn with_tasks(fixture: &Fixture, records: &[TaskRecord]) {
    let dir = resolute::storage::Layout::at(fixture.home()).tasks();
    std::fs::create_dir_all(&dir).unwrap();
    let body: String = records.iter().map(|record| format!("{}\n", record.to_json())).collect();
    std::fs::write(dir.join(resolute::agents::tasks::INDEX_FILE), body).unwrap();
}

#[test]
fn gate_task_list_since_reads_a_span_and_a_date_and_refuses_what_it_cannot_read() {
    let fixture = Fixture::new("task-since");
    fixture.write_config("[dashboard]\nenabled = false\n");
    let now = epoch_now();
    with_tasks(
        &fixture,
        &[record("t_0000aaaa", "scout", now - 86_400), record("t_0000bbbb", "scout", now - 30 * 86_400)],
    );

    let week = fixture.cli(&["task", "list", "--since", "7d"]);
    println!("{}", week.all());
    assert!(
        week.stdout.contains("t_0000aaaa") && !week.stdout.contains("t_0000bbbb"),
        "`--since 7d` did not list the task from yesterday alone: {}",
        week.all()
    );

    let ten_days_ago = resolute::events::clock::iso8601(now - 10 * 86_400);
    let day = &ten_days_ago[..10];
    let from_a_date = fixture.cli(&["task", "list", "--since", day]);
    assert!(
        from_a_date.stdout.contains("t_0000aaaa") && !from_a_date.stdout.contains("t_0000bbbb"),
        "`--since {day}` did not list from that day: {}",
        from_a_date.all()
    );

    let unread = fixture.cli(&["task", "list", "--since", "yesterday"]);
    assert!(
        !unread.ok && unread.all().contains("yesterday") && unread.all().contains("7d"),
        "a `--since` value that does not read was compared as text instead of refused: {}",
        unread.all()
    );
}

#[test]
fn gate_team_tasks_completed_leaves_out_what_expired_undone() {
    let fixture = Fixture::new("team-completed");
    fixture.write_config("[dashboard]\nenabled = false\n");
    let agent = fixture.root.join("pkg-scout");
    std::fs::create_dir_all(&agent).unwrap();
    std::fs::write(
        agent.join("resolute.toml"),
        "[agent]\nname = \"scout\"\nversion = \"1.0.0\"\n\
         summary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
         [identity]\nrole = \"researcher\"\npersona = \"It checks.\"\n\n\
         [memory]\nscope = \"agent\"\n\n\
         [schedule]\ntype = \"event-driven\"\n",
    )
    .unwrap();
    assert!(fixture.cli(&["agent", "install", agent.to_str().unwrap()]).ok);
    let team = fixture.root.join("team-research");
    std::fs::create_dir_all(&team).unwrap();
    std::fs::write(
        team.join("team.toml"),
        "[team]\nname = \"research\"\nsummary = \"Competitive research\"\n\n\
         [[member]]\nagent = \"scout\"\nrole = \"researcher\"\n",
    )
    .unwrap();
    let installed = fixture.cli(&["team", "install", team.to_str().unwrap()]);
    assert!(installed.ok, "{}", installed.all());

    let now = epoch_now();
    let mut done = record("t_0000d0e0", "scout", now - 3_600);
    done.completed_ts = Some(resolute::events::clock::iso8601(now - 60));
    done.success = Some(true);
    done.result = Some("done".into());
    let mut lapsed = record("t_00001a95", "scout", now - 7_200);
    lapsed.deadline = Some(now - 600);
    with_tasks(&fixture, &[done, lapsed]);

    let completed = fixture.cli(&["team", "tasks", "research", "--completed"]);
    println!("{}", completed.all());
    assert!(completed.stdout.contains("t_0000d0e0"), "the fixture: the finished task is not listed: {}", completed.all());
    assert!(
        !completed.stdout.contains("t_00001a95"),
        "a task that expired undone is listed under --completed: {}",
        completed.all()
    );
}
