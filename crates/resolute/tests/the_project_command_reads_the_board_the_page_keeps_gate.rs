mod common;
#[path = "common/enforcement.rs"]
mod enforcement;
#[path = "common/terminal.rs"]
mod terminal;

use std::io::{BufRead, BufReader, Write};

use common::Fixture;
use serde_json::{Value, json};

const THE_USER_PASSWORD: &str = "correct horse battery";

fn removed_by_id_on_a_terminal(fixture: &Fixture, id: &str, password: &str) -> (bool, String) {
    use std::os::unix::process::CommandExt;
    let (leader, follower) = terminal::a_terminal();
    let follower = std::fs::File::from(follower);
    let mut command = std::process::Command::new(common::BIN);
    command
        .args(["project", "remove", "--id", id])
        .current_dir(fixture.project())
        .env("RESOLUTE_HOME", fixture.home())
        .env("NO_COLOR", "1")
        .env_remove("RESOLUTE_TOOL_OWNER")
        .stdin(follower.try_clone().unwrap())
        .stdout(follower.try_clone().unwrap())
        .stderr(follower);
    // SAFETY: setsid and the TIOCSCTTY ioctl are async-signal-safe and run in the child between fork and exec, so the terminal opened here becomes its controlling terminal.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = common::processes::Owned::adopt(command.spawn().expect("the binary did not run"));
    drop(command);
    let mut screen = terminal::Screen::on(leader);
    let asked = screen.wait_for("User password", std::time::Duration::from_secs(20));
    if asked {
        screen.type_in(password);
    }
    let finished = child.wait().unwrap().success();
    screen.wait_for("the end of what it said", std::time::Duration::from_secs(1));
    (asked && finished, screen.said)
}

fn listed_by_id(fixture: &Fixture, id: &str) -> bool {
    let listed = fixture.cli(&["project", "list", "--json"]);
    let rows: Value = serde_json::from_str(listed.stdout.trim()).unwrap_or_else(|_| panic!("one JSON document: {}", listed.all()));
    rows["not_its_folder"].as_array().is_some_and(|rows| rows.iter().any(|row| row["id"] == id))
}

fn ask(socket: &std::path::Path, message: Value) -> Value {
    let stream = std::os::unix::net::UnixStream::connect(socket).expect("the daemon socket");
    stream.set_read_timeout(Some(std::time::Duration::from_secs(20))).unwrap();
    (&stream).write_all(format!("{message}\n").as_bytes()).unwrap();
    for line in BufReader::new(&stream).lines() {
        let frame: Value = serde_json::from_str(&line.expect("a frame")).expect("json");
        if frame["type"] == "reply" || frame["type"] == "error" {
            return frame;
        }
    }
    panic!("the daemon closed without answering {message}");
}

#[test]
fn a_project_made_on_the_page_is_the_one_the_command_line_lists_and_shows() {
    let fixture = Fixture::new("project-command-board");
    fixture.write_config(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key = \"tk-board-0002\"\n",
    );
    let project = fixture.project().canonicalize().expect("the project folder");
    let elsewhere = fixture.home().parent().expect("the fixture has a parent").join("not-a-project");
    std::fs::create_dir_all(&elsewhere).unwrap();

    let before = fixture.cli(&["project", "show", &elsewhere.display().to_string()]);
    assert!(
        !before.ok && before.all().contains("is not a project"),
        "control: a folder with no board and no project.toml was shown as a project: {}",
        before.all()
    );

    {
        let _daemon = fixture.start_daemon();
        let socket = fixture.home().join("resolute.sock");
        let path = project.display().to_string();
        let made = ask(&socket, json!({"type": "project.create", "path": path}));
        assert_eq!(made["type"], "reply", "{made}");
        let goal = ask(&socket, json!({"type": "project.add", "project_path": path, "title": "Ship the page"}));
        let goal_id = goal["data"]["card"].as_str().unwrap_or_else(|| panic!("a goal id: {goal}")).to_string();
        let card = ask(
            &socket,
            json!({"type": "project.add", "project_path": path, "title": "Draw the board", "parent": goal_id, "checks": ["renders"]}),
        );
        assert_eq!(card["type"], "reply", "{card}");
        let question = ask(
            &socket,
            json!({"type": "project.note", "project_path": path, "kind": "ask", "text": "Which color for the header?"}),
        );
        assert_eq!(question["type"], "reply", "{question}");
        fixture.stop_daemon();
    }

    let listed = fixture.cli(&["project", "list"]);
    assert!(listed.ok, "{}", listed.all());
    assert!(
        listed.all().contains(&project.display().to_string()),
        "a project made on the page is missing from `resolute project list`: {}",
        listed.all()
    );
    assert!(
        listed.all().contains("1 goal(s), 1 card(s) under them, 0 done, 1 open question(s)"),
        "`resolute project list` does not say what is on the board: {}",
        listed.all()
    );
    assert!(
        !listed.all().contains("No project"),
        "`resolute project list` says there is no project while one is listed: {}",
        listed.all()
    );

    let shown = fixture.cli(&["project", "show", &project.display().to_string()]);
    assert!(shown.ok, "a project made on the page is refused by `resolute project show`: {}", shown.all());
    assert!(shown.all().contains("board: 1 goal(s)"), "{}", shown.all());

    let document = fixture.cli(&["--json", "project", "list"]);
    let parsed: Value = serde_json::from_str(document.stdout.trim()).unwrap_or_else(|_| panic!("one JSON document: {}", document.all()));
    let row = parsed["projects"]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["path"] == project.display().to_string()))
        .unwrap_or_else(|| panic!("the project is not in the JSON list: {parsed}"));
    assert_eq!(row["board"]["goals"], 1, "{row}");
    assert_eq!(row["board"]["open_questions"], 1, "{row}");
}

#[test]
fn a_listed_project_whose_manifest_cannot_be_read_is_named_and_the_list_fails() {
    let fixture = Fixture::new("project-command-unreadable");
    fixture.write_config(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key = \"tk-board-0003\"\n",
    );
    let elsewhere = fixture.home().parent().expect("the fixture has a parent").join("listed-elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let elsewhere = elsewhere.canonicalize().unwrap();
    {
        let _daemon = fixture.start_daemon();
        let made = ask(&fixture.home().join("resolute.sock"), json!({"type": "project.create", "path": elsewhere.display().to_string()}));
        assert_eq!(made["type"], "reply", "{made}");
        fixture.stop_daemon();
    }
    let manifest = elsewhere.join(".resolute").join("project.toml");
    std::fs::write(&manifest, "[project\nname = \"half written").unwrap();

    let listed = fixture.cli(&["project", "list"]);
    assert!(
        !listed.ok,
        "`resolute project list` exited 0 with a listed project's project.toml it could not read, so a script takes a short list for a whole one: {}",
        listed.all()
    );
    assert!(
        listed.stderr.contains(&elsewhere.display().to_string()) && listed.stderr.contains("project.toml"),
        "the unreadable manifest of a project listed from elsewhere is not named: {}",
        listed.all()
    );

    std::fs::write(&manifest, "[project]\nname = \"whole\"\nsummary = \"A project whose manifest reads\"\n").unwrap();
    let readable = fixture.cli(&["project", "list"]);
    assert!(readable.ok && readable.all().contains("whole"), "control: a readable project.toml is not listed: {}", readable.all());
}

#[test]
fn a_projects_list_that_cannot_be_read_is_said_on_the_page_and_on_the_command_line() {
    let fixture = Fixture::new("project-list-unreadable");
    fixture.write_config(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key = \"tk-board-0004\"\n",
    );
    let path = fixture.project().canonicalize().unwrap().display().to_string();
    {
        let _daemon = fixture.start_daemon();
        let socket = fixture.home().join("resolute.sock");
        assert_eq!(ask(&socket, json!({"type": "project.create", "path": path}))["type"], "reply");
        let whole = ask(&socket, json!({"type": "projects"}));
        assert!(whole["data"]["projects_file"].is_null(), "control: a readable list is said to be unreadable: {whole}");
        std::fs::write(fixture.home().join("projects.json"), "this is not a list").unwrap();
        let broken = ask(&socket, json!({"type": "projects"}));
        assert!(
            broken["data"]["projects_file"].as_str().is_some_and(|said| said.contains("projects.json") && said.contains("does not read")),
            "the page is told nothing when the list of its projects cannot be read: {broken}"
        );
        fixture.stop_daemon();
    }
    let listed = fixture.cli(&["project", "list"]);
    assert!(!listed.ok && listed.stderr.contains("projects.json"), "{}", listed.all());
}

#[test]
fn a_project_shown_as_json_says_whether_its_folder_exists_as_its_list_row_does() {
    let fixture = common::Fixture::new("project-show-exists");
    let dir = fixture.project().join(".resolute");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("project.toml"), "[project]\nname = \"fixture\"\nsummary = \"a project\"\n[[metric]]\nname = \"count\"\nreporter = \"worker\"\ntype = \"number\"\nsummary = \"a count\"\n").unwrap();
    fixture.made_a_project(&fixture.project());
    let shown = fixture.cli(&["project", "show", &fixture.project().display().to_string(), "--json"]);
    assert!(shown.ok, "the control failed: the project was not shown: {}", shown.all());
    let shown: Value = serde_json::from_str(&shown.stdout).unwrap_or_else(|err| panic!("project show --json is not JSON: {err}: {}", shown.stdout));
    assert_eq!(shown["name"], "fixture", "the control failed: the project shown is not the one written: {shown}");
    assert_eq!(shown["exists"], Value::Bool(true), "project show --json leaves out whether the project's folder exists, which its row in project list --json carries: {shown}");
}

#[test]
fn a_project_closed_on_the_command_line_leaves_the_list_and_a_removed_one_stays_gone_with_its_folder() {
    let fixture = Fixture::new("project-lifecycle");
    fixture.write_config(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key = \"tk-lifecycle-0005\"\n",
    );
    let made = |name: &str| {
        let folder = fixture.home().parent().expect("the fixture has a parent").join(name);
        std::fs::create_dir_all(folder.join(".resolute")).unwrap();
        std::fs::write(folder.join("notes.txt"), "kept").unwrap();
        folder.canonicalize().unwrap()
    };
    let kept = made("lifecycle-kept");
    let gone = made("lifecycle-work");
    let plain = made("lifecycle-plain");
    std::fs::remove_dir_all(plain.join(".resolute")).unwrap();
    let path = kept.display().to_string();
    let doomed = gone.display().to_string();
    std::fs::write(fixture.home().join("projects.json"), json!([path, doomed]).to_string()).unwrap();
    let row = |fixture: &Fixture| -> Option<Value> {
        let listed = fixture.cli(&["--json", "project", "list"]);
        let parsed: Value = serde_json::from_str(listed.stdout.trim()).unwrap_or_else(|_| panic!("one JSON document: {}", listed.all()));
        parsed["projects"].as_array().and_then(|rows| rows.iter().find(|row| row["path"] == path.as_str()).cloned())
    };
    assert_eq!(row(&fixture).map(|row| row["closed"].clone()), Some(Value::Bool(false)), "control: the listed project is not in the list, or reads as closed");

    let closed = fixture.cli(&["project", "close", &path]);
    assert!(closed.ok && closed.all().contains("reopen"), "{}", closed.all());
    assert_eq!(row(&fixture).map(|row| row["closed"].clone()), Some(Value::Bool(true)), "a closed project is not marked closed in the list");
    let text = fixture.cli(&["project", "list"]);
    let under = text.stdout.find("Closed projects").unwrap_or_else(|| panic!("the list has no Closed projects part: {}", text.all()));
    assert!(text.stdout[under..].contains(&path), "a closed project is not listed under Closed projects: {}", text.all());

    let reopened = fixture.cli(&["project", "reopen", &path]);
    assert!(reopened.ok, "{}", reopened.all());
    assert_eq!(row(&fixture).map(|row| row["closed"].clone()), Some(Value::Bool(false)), "a reopened project still reads as closed");

    let removed = fixture.cli(&["project", "remove", &path]);
    assert!(removed.ok, "{}", removed.all());
    assert!(row(&fixture).is_none(), "a removed project is still listed");
    assert_eq!(common::reads::must_read(&kept.join("notes.txt")), "kept", "removing a project touched its folder");

    let no_daemon = fixture.cli(&["project", "delete", &doomed, "--name", "lifecycle-work"]);
    assert!(!no_daemon.ok && no_daemon.all().contains("resolute daemon start") && gone.exists(), "a delete with no daemon to check the open sessions went ahead: {}", no_daemon.all());

    let _daemon = fixture.start_daemon();
    let plain_path = plain.display().to_string();
    let not_one = fixture.cli(&["project", "delete", &plain_path, "--name", "lifecycle-plain"]);
    assert!(!not_one.ok && not_one.all().contains("is not a project Resolute lists") && plain.join("notes.txt").exists(), "a folder that is no project was deleted with its name typed: {}", not_one.all());
    let unnamed = fixture.cli(&["project", "delete", &doomed]);
    assert!(!unnamed.ok && unnamed.all().contains("--name lifecycle-work") && gone.exists(), "a delete with no terminal and no name went ahead or did not say how to name it: {}", unnamed.all());
    let wrong = fixture.cli(&["project", "delete", &doomed, "--name", "lifecycle"]);
    assert!(!wrong.ok && gone.exists(), "a mistyped name deleted the folder: {}", wrong.all());
    let deleted = fixture.cli(&["project", "delete", &doomed, "--name", "lifecycle-work"]);
    assert!(deleted.ok && !gone.exists(), "the typed name did not delete the folder: {}", deleted.all());
    assert!(deleted.stderr.contains("1 file(s), 4 byte(s)") && deleted.stderr.contains("beneath it, or in any folder that holds it"), "the delete did not say what it would take: {}", deleted.all());
    fixture.stop_daemon();
}

#[test]
fn a_live_session_in_an_unlisted_folder_holding_a_project_stops_its_delete_but_not_its_close_or_remove() {
    let fixture = Fixture::new("project-held-by-a-session");
    fixture.write_config(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key = \"tk-held-0011\"\n",
    );
    let holder = fixture.project().canonicalize().expect("the folder the session runs in");
    let inner = holder.join("held-work");
    std::fs::create_dir_all(&inner).unwrap();
    std::fs::write(inner.join("notes.txt"), "kept").unwrap();
    fixture.made_a_project(&inner);
    let path = inner.canonicalize().unwrap().display().to_string();
    let _daemon = fixture.start_daemon();
    let listed = fixture.cli(&["--json", "project", "list"]);
    let rows: Value = serde_json::from_str(listed.stdout.trim()).unwrap_or_else(|_| panic!("one JSON document: {}", listed.all()));
    let listed_paths: Vec<&str> = rows["projects"].as_array().map(|rows| rows.iter().filter_map(|row| row["path"].as_str()).collect()).unwrap_or_default();
    assert!(listed_paths.contains(&path.as_str()) && !listed_paths.contains(&holder.display().to_string().as_str()), "control: the project is not listed, or the folder holding it is: {}", listed.all());
    let run = fixture.cli(&["run", "--detach", "--no-setup"]);
    let id = run.stdout.lines().map(str::trim).find(|line| line.starts_with("s_")).unwrap_or_else(|| panic!("run --detach named no session: {}", run.all())).to_string();
    let meta = fixture.home().join("sessions").join(&id).join("meta.json");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !common::reads::absent_or_read(&meta).contains("waiting_user_input") {
        assert!(std::time::Instant::now() < deadline, "the session never waited for its operator: {}", common::reads::absent_or_read(&meta));
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    std::fs::remove_file(&meta).unwrap();
    let deleted = fixture.cli(&["project", "delete", &path, "--name", "held-work"]);
    let closed = fixture.cli(&["project", "close", &path]);
    let reopened = fixture.cli(&["project", "reopen", &path]);
    let removed = fixture.cli(&["project", "remove", &path]);
    let killed = fixture.cli(&["kill", &id]);
    fixture.stop_daemon();
    assert!(!deleted.ok && deleted.all().contains("1 open now") && deleted.all().contains(&id) && inner.join("notes.txt").exists(), "a project was deleted while a live session ran in an unlisted folder holding it: {}", deleted.all());
    assert!(closed.ok, "a session in a folder holding the project stopped its close, which changes nothing that session uses: {}", closed.all());
    assert!(reopened.ok, "the control failed: the closed project was not reopened: {}", reopened.all());
    assert!(removed.ok && inner.join("notes.txt").exists(), "a session in a folder holding the project stopped its remove, which takes away nothing that session uses: {}", removed.all());
    assert!(killed.ok, "the control failed: `resolute kill` did not end the session: {}", killed.all());
}

#[test]
fn a_live_session_the_daemon_runs_in_an_unlisted_folder_holding_a_held_one_stops_the_command_line_accept_before_the_prompt() {
    use std::os::unix::process::CommandExt;
    let fixture = Fixture::new("project-accept-held-by-a-session");
    fixture.write_config(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key = \"tk-held-0012\"\n",
    );
    resolute::daemon::credentials::set_the_password(&fixture.home(), "correct horse battery").unwrap();
    let holder = fixture.project().canonicalize().expect("the folder the session runs in");
    let folder = holder.join("work");
    std::fs::create_dir_all(&folder).unwrap();
    fixture.made_a_project(&folder);
    let original = fixture.root.join("the-original");
    std::fs::rename(&folder, &original).unwrap();
    a_board_copied_into_a_new_folder_at(&original, &folder);
    let rows: Value = serde_json::from_str(&fixture.cli(&["project", "list", "--json"]).stdout).expect("project list --json is JSON");
    let held = &rows["needs_the_operator"][0];
    let held_id = held["id"].as_str().unwrap_or_else(|| panic!("the control failed: no project is held: {rows}")).to_string();
    let token = held["identity"].as_str().unwrap().to_string();
    let _daemon = fixture.start_daemon();
    let run = fixture.cli(&["run", "--detach", "--no-setup"]);
    let id = run.stdout.lines().map(str::trim).find(|line| line.starts_with("s_")).unwrap_or_else(|| panic!("run --detach named no session: {}", run.all())).to_string();
    let meta = fixture.home().join("sessions").join(&id).join("meta.json");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !common::reads::absent_or_read(&meta).contains("waiting_user_input") {
        assert!(std::time::Instant::now() < deadline, "the session never waited for its operator: {}", common::reads::absent_or_read(&meta));
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    std::fs::remove_file(&meta).unwrap();
    let accept = || {
        let mut command = std::process::Command::new(common::BIN);
        command
            .args(["project", "accept", &held_id, "--folder", &folder.display().to_string(), "--identity", &token])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        // SAFETY: setsid is async-signal-safe and runs in the child between fork and exec, so the child has no controlling terminal.
        unsafe {
            command.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        let out = common::processes::Owned::adopt(command.spawn().expect("the binary did not run")).output().unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    let (accepted, refused) = accept();
    let killed = fixture.cli(&["kill", &id]);
    let (_, without_the_session) = accept();
    fixture.stop_daemon();
    assert!(!accepted && refused.contains(&id) && refused.contains("resolute kill") && !refused.contains("User password"), "the command line accept did not count a live session in an unlisted folder holding the held one before the prompt: {refused}");
    assert!(killed.ok, "control: `resolute kill` did not end the session: {}", killed.all());
    assert!(!without_the_session.contains(&id) && without_the_session.contains("no terminal"), "control: with the session ended the accept does not reach the password step, so the refusal above may not be the session's: {without_the_session}");
}

#[test]
fn with_the_daemon_socket_configured_elsewhere_close_remove_and_delete_reach_the_daemon_and_count_its_sessions() {
    let fixture = Fixture::new("project-configured-socket");
    let model = "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key = \"tk-socket-0013\"\n";
    fixture.write_config(model);
    let inner = fixture.project().canonicalize().expect("the project folder the session runs in");
    std::fs::write(inner.join("notes.txt"), "kept").unwrap();
    fixture.made_a_project(&inner);
    let path = inner.canonicalize().unwrap().display().to_string();
    let socket = fixture.home().join("other.sock");
    fixture.write_config(&format!("{model}\n[daemon]\nsocket_path = \"other.sock\"\n"));
    let _daemon = common::processes::Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(["daemon", "start"])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("the daemon did not start"),
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while std::os::unix::net::UnixStream::connect(&socket).is_err() {
        assert!(std::time::Instant::now() < deadline, "the control failed: the daemon did not open the configured socket {}", socket.display());
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let default_socket_absent = !fixture.home().join("resolute.sock").exists();
    let run = fixture.cli(&["run", "--detach", "--no-setup"]);
    let id = run.stdout.lines().map(str::trim).find(|line| line.starts_with("s_")).unwrap_or_else(|| panic!("the control failed: run --detach named no session: {}", run.all())).to_string();
    let meta = fixture.home().join("sessions").join(&id).join("meta.json");
    while !common::reads::absent_or_read(&meta).contains("waiting_user_input") {
        assert!(std::time::Instant::now() < deadline, "the session never waited for its operator: {}", common::reads::absent_or_read(&meta));
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    std::fs::remove_file(&meta).unwrap();
    let closed = fixture.cli(&["project", "close", &path]);
    let removed = fixture.cli(&["project", "remove", &path]);
    let deleted = fixture.cli(&["project", "delete", &path, "--name", "project"]);
    let killed = fixture.cli(&["kill", &id]);
    let closed_after = fixture.cli(&["project", "close", &path]);
    fixture.stop_daemon();
    assert!(default_socket_absent, "the control failed: a socket is at the default path too, so the configured one is not what is measured");
    assert!(!closed.ok && closed.all().contains(&id), "with the socket configured elsewhere, close did not reach the daemon and went ahead while its session ran in the project: {}", closed.all());
    assert!(!removed.ok && removed.all().contains(&id), "with the socket configured elsewhere, remove did not reach the daemon: {}", removed.all());
    assert!(!deleted.all().contains("no daemon answers") && !deleted.ok && deleted.all().contains(&id) && inner.join("notes.txt").exists(), "with the socket configured elsewhere, delete said no daemon runs or went ahead: {}", deleted.all());
    assert!(killed.ok && closed_after.ok, "control: with the session ended the project cannot be closed through the configured socket: {} {}", killed.all(), closed_after.all());
}

#[test]
fn with_no_daemon_a_session_record_left_open_in_a_project_stops_its_close_and_says_how_to_end_it() {
    let fixture = Fixture::new("project-close-left-open");
    fixture.write_config(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key = \"tk-left-0014\"\n",
    );
    let holder = fixture.project().canonicalize().expect("the folder the record names");
    let inner = holder.join("left-open-work");
    std::fs::create_dir_all(&inner).unwrap();
    fixture.made_a_project(&inner);
    let path = inner.canonicalize().unwrap().display().to_string();
    let record = fixture.home().join("sessions").join("s_left_open");
    std::fs::create_dir_all(&record).unwrap();
    let meta = |state: &str| json!({"session_id": "s_left_open", "state": state, "project_path": inner.canonicalize().unwrap().display().to_string(), "model_id": "test/model", "last_seq": 1, "log_version": 1, "min_reader": 1}).to_string();
    let started = json!({"project_path": inner.canonicalize().unwrap().display().to_string()}).as_object().unwrap().clone();
    std::fs::write(record.join("events.jsonl"), format!("{}\n", resolute::events::Event::new(1, resolute::events::clock::iso8601(1_000), "s_left_open", "session_start", started).to_json())).unwrap();
    std::fs::write(record.join("meta.json"), meta("running")).unwrap();
    let left_open = fixture.cli(&["project", "close", &path]);
    std::fs::write(record.join("meta.json"), meta("killed")).unwrap();
    let ended = fixture.cli(&["project", "close", &path]);
    assert!(!left_open.ok && left_open.all().contains("s_left_open") && left_open.all().contains("resolute daemon start") && left_open.all().contains("resolute kill <session>"), "with no daemon, a record left open in the project did not stop its close, or the refusal does not say how to end it: {}", left_open.all());
    assert!(ended.ok, "control: with the record ended the project is not closed: {}", ended.all());
}

#[test]
fn a_project_is_named_by_its_definition_on_the_command_line_the_page_list_and_the_scoreboard() {
    let fixture = Fixture::new("project-named-by-definition");
    fixture.write_config(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key = \"tk-board-0006\"\n",
    );
    let parent = fixture.home().parent().expect("the fixture has a parent").to_path_buf();
    let named = parent.join("notes-folder");
    let plain = parent.join("plain-folder");
    std::fs::create_dir_all(named.join(".resolute")).unwrap();
    std::fs::create_dir_all(&plain).unwrap();
    std::fs::write(
        named.join(".resolute").join("project.toml"),
        "[project]\nname = \"field-notes\"\nsummary = \"notes from the field\"\n[[metric]]\nname = \"count\"\nreporter = \"worker\"\ntype = \"number\"\nsummary = \"a count\"\n",
    )
    .unwrap();
    let named = named.canonicalize().unwrap();
    let plain = plain.canonicalize().unwrap();
    let (named_path, plain_path) = (named.display().to_string(), plain.display().to_string());
    let page_name = |rows: &Value, path: &str| rows.as_array().and_then(|rows| rows.iter().find(|row| row["path"] == path)).map(|row| row["name"].clone());
    let (page_named, page_plain) = {
        let _daemon = fixture.start_daemon();
        let socket = fixture.home().join("resolute.sock");
        for path in [&named_path, &plain_path] {
            assert_eq!(ask(&socket, json!({"type": "project.create", "path": path}))["type"], "reply");
        }
        std::fs::remove_file(plain.join(".resolute").join("project.toml")).unwrap();
        let listed = ask(&socket, json!({"type": "projects"}));
        let found = (page_name(&listed["data"]["projects"], &named_path), page_name(&listed["data"]["projects"], &plain_path));
        fixture.stop_daemon();
        found
    };
    assert_eq!(page_named, Some(json!("field-notes")), "the page's list card names the folder, not the project's definition");
    assert_eq!(page_plain, Some(json!("plain-folder")), "control: a project with no definition is not named by its folder on the page's list");

    let document = fixture.cli(&["--json", "project", "list"]);
    let parsed: Value = serde_json::from_str(document.stdout.trim()).unwrap_or_else(|_| panic!("one JSON document: {}", document.all()));
    assert_eq!(page_name(&parsed["projects"], &named_path), Some(json!("field-notes")), "`project list --json` does not name the project by its definition: {parsed}");
    assert_eq!(page_name(&parsed["projects"], &plain_path), Some(json!("plain-folder")), "control: `project list --json` does not name a project with no definition by its folder: {parsed}");
    let text = fixture.cli(&["project", "list"]);
    assert!(text.stdout.lines().any(|line| line.trim() == "field-notes"), "`project list` does not name the project by its definition: {}", text.all());
    assert!(text.stdout.lines().any(|line| line.trim() == "plain-folder"), "control: `project list` does not name a project with no definition by its folder: {}", text.all());

    let shown = fixture.cli(&["project", "show", &named_path]);
    assert_eq!(shown.stdout.lines().next().map(str::trim), Some("field-notes"), "`project show` does not open with the project's defined name: {}", shown.all());
    let shown_plain = fixture.cli(&["project", "show", &plain_path, "--json"]);
    let shown_plain: Value = serde_json::from_str(shown_plain.stdout.trim()).unwrap_or_else(|_| panic!("one JSON document: {}", shown_plain.all()));
    assert_eq!(shown_plain["name"], "plain-folder", "control: `project show --json` does not name a project with no definition by its folder: {shown_plain}");

    let scored = fixture.cli(&["scoreboard", "show", &named_path, "--json"]);
    let scored: Value = serde_json::from_str(scored.stdout.trim()).unwrap_or_else(|_| panic!("one JSON document: {}", scored.all()));
    assert_eq!(scored["project"], "field-notes", "the scoreboard header does not name the project by its definition: {scored}");
}

#[test]
fn a_project_shared_on_the_command_line_is_held_ready_and_a_folder_that_is_not_one_is_refused() {
    let fixture = Fixture::new("project-share");
    fixture.write_config(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key = \"tk-share-0007\"\n",
    );
    let parent = fixture.home().parent().expect("the fixture has a parent").to_path_buf();
    let made = |name: &str, records: bool| {
        let folder = parent.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        if records {
            std::fs::create_dir_all(folder.join(".resolute")).unwrap();
        }
        std::fs::write(folder.join("notes.txt"), "kept").unwrap();
        folder.canonicalize().unwrap()
    };
    let shared = made("share-plain", true);
    let elsewhere = made("share-not-a-project", false);
    let with_history = made("share-with-history", true);
    let git = |args: &[&str]| {
        let done = std::process::Command::new("/usr/bin/git")
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgSign=false"])
            .args(args)
            .current_dir(&with_history)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(done.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&done.stderr));
    };
    git(&["init", "-q"]);
    git(&["add", "notes.txt"]);
    git(&["commit", "-qm", "first"]);
    std::fs::write(with_history.join("notes.txt"), "kept and changed").unwrap();
    git(&["commit", "-qam", "second"]);
    std::fs::write(fixture.home().join("projects.json"), json!([shared.display().to_string(), with_history.display().to_string()]).to_string()).unwrap();

    let refused = fixture.cli(&["project", "share", &elsewhere.display().to_string()]);
    assert!(
        !refused.ok && refused.all().contains("is not a project") && !elsewhere.join(".resolute").exists(),
        "a folder that is not a project was shared, or its refusal does not say why: {}",
        refused.all()
    );

    let shares = fixture.home().join("shares");
    let held = || common::reads::absent_or_list(&shares).into_iter().filter(|entry| entry.path().extension().is_none()).count();
    let from_a_tool = std::process::Command::new(common::BIN)
        .args(["project", "share", &shared.display().to_string()])
        .current_dir(fixture.project())
        .env("RESOLUTE_HOME", fixture.home())
        .env("NO_COLOR", "1")
        .env("RESOLUTE_TOOL_OWNER", "s_a_session")
        .stdin(std::process::Stdio::null())
        .output()
        .expect("the binary did not run");
    let said_to_the_tool = String::from_utf8_lossy(&from_a_tool.stderr).into_owned();
    assert!(
        !from_a_tool.status.success() && said_to_the_tool.contains("session's tool tree") && said_to_the_tool.contains("nothing was shared") && held() == 0 && !shared.join(".resolute").join("repository").exists(),
        "a process in a session's tool tree shared a project, or was not told why it was refused: {said_to_the_tool}"
    );

    let said = fixture.cli(&["project", "share", &shared.display().to_string()]);
    let in_the_project = shared.join(".resolute").join("repository");
    if !std::path::Path::new("/usr/bin/git-lfs").is_file() {
        assert!(
            !said.ok && said.all().contains("sudo apt install git git-lfs") && held() == 0 && !in_the_project.exists() && !shared.join(".gitattributes").exists(),
            "with git-lfs missing the share went ahead, left something behind, or did not name the install command: {}",
            said.all()
        );
        enforcement::stood_down("a project shared on the command line", Some("git-lfs is not installed on this host"), "a host with git-lfs installed");
        return;
    }
    assert!(said.ok && said.stdout.contains("held ready to share") && said.stdout.contains("2 files") && held() == 1, "{}", said.all());
    assert!(!in_the_project.exists(), "the share's repository was made inside the project, where its tools can write");
    let again = fixture.cli(&["project", "share", &shared.display().to_string()]);
    assert!(!again.ok && again.all().contains("already held"), "a second share was not refused: {}", again.all());

    let taken = fixture.cli(&["project", "share", &with_history.display().to_string(), "--with-history"]);
    assert!(taken.ok && taken.stdout.contains("2 earlier versions"), "the history was not taken: {}", taken.all());
    let before = taken.stdout.find("Taking the earlier history").unwrap_or_else(|| panic!("the history's size was not shown before it was taken: {}", taken.all()));
    let after = taken.stdout.find("held ready to share").expect("the share was not reported");
    assert!(before < after, "the history's size was shown only after it was taken: {}", taken.stdout);
    let shown = &taken.stdout[before..after];
    assert!(shown.contains("B)"), "the line before the take does not say how large the history is: {shown}");
}

#[test]
fn a_folder_resolute_does_not_list_is_not_listed_shown_or_scored_whatever_it_holds() {
    let fixture = Fixture::new("project-only-what-is-listed");
    let manifest = |name: &str| format!("[project]\nname = \"{name}\"\nsummary = \"a ledger\"\n[[role]]\nagent = \"bookkeeper\"\nrole = \"Bookkeeper\"\n[[metric]]\nname = \"ledger_lines\"\nreporter = \"bookkeeper\"\ntype = \"number\"\nsummary = \"Ledger lines\"\n");
    let mut folders = Vec::new();
    for name in ["registered", "stray"] {
        let folder = fixture.root.join(name);
        std::fs::create_dir_all(folder.join(".resolute")).unwrap();
        std::fs::write(folder.join(".resolute/project.toml"), manifest(&format!("{name}-ledger"))).unwrap();
        if name == "stray" {
            std::fs::write(folder.join(".resolute/project-log.jsonl"), "").unwrap();
        }
        folders.push(std::fs::canonicalize(&folder).unwrap());
    }
    let (registered, stray) = (&folders[0], &folders[1]);
    fixture.made_a_project(registered);
    for (n, folder) in folders.iter().enumerate() {
        let session = fixture.home().join(format!("sessions/s_ran{n}"));
        std::fs::create_dir_all(&session).unwrap();
        let event = json!({"seq": 1, "ts": resolute::events::clock::now_iso8601(), "session": format!("s_ran{n}"), "type": "session_start", "payload": {"project_path": folder, "model_id": "test/model", "config_snapshot": {}, "pid": 1}});
        std::fs::write(session.join("events.jsonl"), format!("{event}\n")).unwrap();
    }

    let listed = fixture.cli(&["project", "list", "--json"]);
    let rows: Value = serde_json::from_str(&listed.stdout).unwrap_or_else(|err| panic!("project list --json is not JSON: {err}: {}", listed.all()));
    let paths: Vec<String> = rows["projects"].as_array().into_iter().flatten().filter_map(|row| row["path"].as_str().map(str::to_string)).collect();
    assert!(paths.contains(&registered.display().to_string()), "the control failed: the folder made a project is not listed: {}", listed.all());
    assert!(!paths.contains(&stray.display().to_string()), "a folder Resolute does not list was listed as a project because a session ran in it and it holds a board and a project file: {}", listed.all());

    let shown = fixture.cli(&["project", "show", &registered.display().to_string()]);
    assert!(shown.ok, "the control failed: the folder made a project is not shown: {}", shown.all());
    let refused = fixture.cli(&["project", "show", &stray.display().to_string()]);
    assert!(!refused.ok && refused.stderr.contains("Resolute does not list it") && refused.stderr.contains("New project"), "a folder Resolute does not list was shown as a project, or refused without saying how to make it one: {}", refused.all());

    let scored = fixture.cli(&["scoreboard", "--all"]);
    assert!(scored.all().contains("registered-ledger"), "the control failed: the project made is not on the scoreboard: {}", scored.all());
    assert!(!scored.all().contains("stray-ledger"), "a folder Resolute does not list was scored as a project because a session ran in it: {}", scored.all());
}

#[test]
fn a_listed_project_whose_folder_is_not_its_own_is_named_until_it_is_moved_back_or_dropped() {
    let fixture = Fixture::new("project-not-its-folder");
    let folder = fixture.root.join("work");
    std::fs::create_dir_all(&folder).unwrap();
    fixture.made_a_project(&folder);
    let folder = std::fs::canonicalize(&folder).unwrap();
    let control = fixture.cli(&["project", "list"]);
    assert!(control.ok && control.stdout.contains(&folder.display().to_string()), "the control failed: the project made is not listed: {}", control.all());
    std::fs::rename(&folder, fixture.root.join("the-original")).unwrap();
    std::fs::create_dir_all(&folder).unwrap();
    let listed = fixture.cli(&["project", "list"]);
    assert!(
        !listed.ok && listed.stderr.contains(&folder.display().to_string()) && listed.stderr.contains("not the one Resolute recorded") && listed.stderr.contains("project remove --id"),
        "a listed project whose folder is not its own dropped out of the list without a word: {}",
        listed.all()
    );
    let rows: Value = serde_json::from_str(&fixture.cli(&["project", "list", "--json"]).stdout).expect("project list --json is JSON");
    let id = rows["not_its_folder"][0]["id"].as_str().unwrap_or_else(|| panic!("the entry is not named in --json: {rows}")).to_string();
    std::fs::remove_dir_all(&folder).unwrap();
    std::fs::rename(fixture.root.join("the-original"), &folder).unwrap();
    let still_its_own = fixture.cli(&["project", "remove", "--id", &id]);
    assert!(!still_its_own.ok && still_its_own.stderr.contains("is removed by its path"), "a project in its own folder was dropped by id: {}", still_its_own.all());
    std::fs::rename(&folder, fixture.root.join("the-original")).unwrap();
    std::fs::create_dir_all(&folder).unwrap();
    resolute::daemon::credentials::set_the_password(&fixture.home(), THE_USER_PASSWORD).unwrap();
    let (dropped, said) = removed_by_id_on_a_terminal(&fixture, &id, THE_USER_PASSWORD);
    assert!(dropped, "the entry whose folder is not its own was not dropped by its id: {said}");
    let after = fixture.cli(&["project", "list"]);
    assert!(after.ok && !after.stderr.contains("not the one Resolute recorded"), "the dropped entry is still named: {}", after.all());
}

#[test]
fn a_sessions_folder_that_cannot_be_read_is_said_once() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new("project-list-sessions-unreadable");
    let sessions = fixture.home().join("sessions");
    std::fs::create_dir_all(sessions.join("s_one")).unwrap();
    std::fs::set_permissions(&sessions, std::fs::Permissions::from_mode(0o000)).unwrap();
    let listed = fixture.cli(&["project", "list"]);
    std::fs::set_permissions(&sessions, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(!listed.ok, "project list succeeded while the sessions folder could not be read: {}", listed.all());
    assert_eq!(listed.stderr.matches("cannot be read").count(), 1, "the unreadable sessions folder was not said exactly once: {}", listed.all());
}

#[test]
fn removing_by_id_asks_for_the_user_password_on_the_operators_own_terminal_and_never_from_a_tool_or_a_pipe() {
    use std::os::unix::process::CommandExt;
    let fixture = Fixture::new("project-remove-by-id-password");
    fixture.write_config(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key = \"tk-by-id-0015\"\n",
    );
    resolute::daemon::credentials::set_the_password(&fixture.home(), THE_USER_PASSWORD).unwrap();
    let folder = fixture.root.join("work");
    std::fs::create_dir_all(&folder).unwrap();
    fixture.made_a_project(&folder);
    std::fs::rename(&folder, fixture.root.join("the-original")).unwrap();
    std::fs::create_dir_all(&folder).unwrap();
    let rows: Value = serde_json::from_str(&fixture.cli(&["project", "list", "--json"]).stdout).expect("project list --json is JSON");
    let id = rows["not_its_folder"][0]["id"].as_str().unwrap_or_else(|| panic!("the control failed: the entry is not named in --json: {rows}")).to_string();
    let from_a_tool = common::processes::Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(["project", "remove", "--id", &id])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .env("RESOLUTE_TOOL_OWNER", "s_a_session")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the binary did not run"),
    )
    .output()
    .unwrap();
    let said_to_the_tool = String::from_utf8_lossy(&from_a_tool.stderr).into_owned();
    let after_the_tool = listed_by_id(&fixture, &id);
    let mut piped = std::process::Command::new(common::BIN);
    piped
        .args(["project", "remove", "--id", &id])
        .current_dir(fixture.project())
        .env("RESOLUTE_HOME", fixture.home())
        .env("NO_COLOR", "1")
        .env_remove("RESOLUTE_TOOL_OWNER")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    // SAFETY: setsid is async-signal-safe and runs in the child between fork and exec, so the child has no controlling terminal.
    unsafe {
        piped.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let from_a_pipe = common::processes::Owned::adopt(piped.spawn().expect("the binary did not run")).typed_output(&format!("{THE_USER_PASSWORD}\n")).unwrap();
    let said_to_the_pipe = String::from_utf8_lossy(&from_a_pipe.stderr).into_owned();
    let after_the_pipe = listed_by_id(&fixture, &id);
    let (wrong_removed, said_to_a_wrong_one) = removed_by_id_on_a_terminal(&fixture, &id, "not the user password");
    let after_a_wrong_one = listed_by_id(&fixture, &id);
    let (removed, said_with_it) = removed_by_id_on_a_terminal(&fixture, &id, THE_USER_PASSWORD);
    let after = listed_by_id(&fixture, &id);
    assert!(!from_a_tool.status.success() && said_to_the_tool.contains("session's tool tree") && said_to_the_tool.contains("runs only from the operator's own terminal") && !said_to_the_tool.contains("User password"), "a process in a session's tool tree was not refused before the prompt: {said_to_the_tool}");
    assert!(after_the_tool, "a refused removal from a tool dropped the entry");
    assert!(!from_a_pipe.status.success() && said_to_the_pipe.contains("no terminal") && said_to_the_pipe.contains("never reads it from a pipe"), "the removal read the password from a pipe, or did not say why it refused: {said_to_the_pipe}");
    assert!(after_the_pipe, "a refused removal from a pipe dropped the entry");
    assert!(!wrong_removed && said_to_a_wrong_one.contains("User password") && said_to_a_wrong_one.contains("password entered for it was refused") && said_to_a_wrong_one.contains("Nothing was removed"), "a wrong user password removed the project by its id, or the refusal does not say so: {said_to_a_wrong_one}");
    assert!(after_a_wrong_one, "a refused removal with a wrong password dropped the entry");
    assert!(removed && said_with_it.contains("Removed the project with the id"), "control: the user password on the operator's own terminal did not remove the project by its id: {said_with_it}");
    assert!(!after, "the entry is still listed after its removal by id");
}

#[test]
fn removing_by_id_deletes_the_share_held_for_that_project() {
    let fixture = Fixture::new("project-remove-by-id-share");
    let folder = fixture.root.join("work");
    std::fs::create_dir_all(&folder).unwrap();
    fixture.made_a_project(&folder);
    std::fs::rename(&folder, fixture.root.join("the-original")).unwrap();
    std::fs::create_dir_all(&folder).unwrap();
    let rows: Value = serde_json::from_str(&fixture.cli(&["project", "list", "--json"]).stdout).expect("project list --json is JSON");
    let id = rows["not_its_folder"][0]["id"].as_str().unwrap_or_else(|| panic!("the entry is not named in --json: {rows}")).to_string();
    let share = fixture.home().join("shares").join(&id);
    std::fs::create_dir_all(share.join("objects")).unwrap();
    std::fs::write(share.join("objects").join("held"), "a copy of the project's files").unwrap();
    assert!(share.exists(), "the control failed: no share is held for the project, so its deletion is not measured");
    resolute::daemon::credentials::set_the_password(&fixture.home(), THE_USER_PASSWORD).unwrap();
    let (dropped, said) = removed_by_id_on_a_terminal(&fixture, &id, THE_USER_PASSWORD);
    assert!(dropped, "the entry whose folder is not its own was not dropped by its id: {said}");
    assert!(!share.exists(), "removing a project by its id left the copy held ready to share it at {}, where nothing can reach it any more: {said}", share.display());
    assert!(said.contains("deleted"), "the share's deletion was not said: {said}");
}

#[test]
fn a_sessions_folder_that_cannot_be_read_is_said_once_when_notes_are_marked_read() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new("project-list-notes-read-unreadable");
    let sessions = fixture.home().join("sessions");
    std::fs::create_dir_all(sessions.join("s_one")).unwrap();
    std::fs::set_permissions(&sessions, std::fs::Permissions::from_mode(0o000)).unwrap();
    let listed = fixture.cli(&["project", "list", "--notes-read"]);
    std::fs::set_permissions(&sessions, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(!listed.ok, "project list --notes-read succeeded while the sessions folder could not be read: {}", listed.all());
    assert_eq!(listed.stderr.matches("cannot be read").count(), 1, "the unreadable sessions folder was not said exactly once: {}", listed.all());
}

#[test]
fn removing_by_id_is_refused_while_a_share_of_that_project_runs_and_works_once_it_ends() {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    let fixture = Fixture::new("project-remove-by-id-share-running");
    let folder = fixture.root.join("work");
    std::fs::create_dir_all(&folder).unwrap();
    fixture.made_a_project(&folder);
    std::fs::rename(&folder, fixture.root.join("the-original")).unwrap();
    std::fs::create_dir_all(&folder).unwrap();
    let rows: Value = serde_json::from_str(&fixture.cli(&["project", "list", "--json"]).stdout).expect("project list --json is JSON");
    let id = rows["not_its_folder"][0]["id"].as_str().unwrap_or_else(|| panic!("the entry is not named in --json: {rows}")).to_string();
    let share = fixture.home().join("shares").join(&id);
    std::fs::create_dir_all(share.join("objects")).unwrap();
    std::fs::write(share.join("objects").join("held"), "a copy of the project's files").unwrap();
    let lock = resolute::storage::lock::lock_file_of(&share).expect("the share's lock folder");
    std::fs::create_dir_all(&lock).unwrap();
    let running = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW).open(&lock).expect("the lock folder opens");
    // SAFETY: a valid descriptor for the folder just opened, which `running` keeps open.
    assert_eq!(unsafe { libc::flock(running.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) }, 0, "the control failed: the share's lock could not be taken, so a running share is not simulated");
    resolute::daemon::credentials::set_the_password(&fixture.home(), THE_USER_PASSWORD).unwrap();
    let (removed_while_running, refused) = removed_by_id_on_a_terminal(&fixture, &id, THE_USER_PASSWORD);
    assert!(!removed_while_running && refused.contains("is running now"), "removing by id went ahead while a share of the project runs: {refused}");
    assert!(share.join("objects").join("held").exists(), "a refused removal deleted the share: {refused}");
    let after_refusal = fixture.cli(&["project", "list", "--json"]);
    assert!(after_refusal.stdout.contains(&id), "a refused removal dropped the entry: {}", after_refusal.all());
    drop(running);
    let (dropped, said) = removed_by_id_on_a_terminal(&fixture, &id, THE_USER_PASSWORD);
    assert!(dropped, "the control failed: removal by id is refused once the share has ended: {said}");
    assert!(!share.exists(), "the share was not deleted once it had ended: {said}");
}

fn a_board_copied_into_a_new_folder_at(original: &std::path::Path, folder: &std::path::Path) {
    std::fs::create_dir_all(folder.join(".resolute")).unwrap();
    let mut copied = 0;
    for entry in common::reads::absent_or_list(&original.join(".resolute")) {
        if entry.file_type().unwrap().is_file() && entry.file_name() != "project.toml" {
            std::fs::copy(entry.path(), folder.join(".resolute").join(entry.file_name())).unwrap();
            copied += 1;
        }
    }
    assert!(copied > 0, "the control failed: the project's board was not copied, so the rows below measure nothing");
}

#[test]
fn a_project_whose_board_was_copied_into_a_new_folder_at_its_path_is_held_for_the_operator_and_named() {
    let fixture = Fixture::new("project-held-for-the-operator");
    let folder = fixture.root.join("work");
    std::fs::create_dir_all(&folder).unwrap();
    fixture.made_a_project(&folder);
    let folder = std::fs::canonicalize(&folder).unwrap();
    let original = fixture.root.join("the-original");
    std::fs::rename(&folder, &original).unwrap();
    a_board_copied_into_a_new_folder_at(&original, &folder);
    let listed = fixture.cli(&["project", "list"]);
    assert!(
        !listed.ok && listed.stderr.contains(&folder.display().to_string()) && listed.stderr.contains("does not decide which folder is the project") && listed.stderr.contains("aside, then moves the original folder back") && listed.stderr.contains("refuses a held project"),
        "a project whose board was copied into a new folder at its path was not held and named: {}",
        listed.all()
    );
    let rows: Value = serde_json::from_str(&fixture.cli(&["project", "list", "--json"]).stdout).expect("project list --json is JSON");
    let held = &rows["needs_the_operator"][0];
    assert_eq!(held["path"], folder.display().to_string(), "the held project is not named in --json: {rows}");
    assert!(held["identity"].as_str().is_some_and(|said| said.split(':').count() == 3), "the folder's identity is not given for the operator to check: {rows}");
    assert!(rows["projects"].as_array().is_some_and(|listed| listed.iter().all(|row| row["path"] != folder.display().to_string())), "the held folder is listed as a project: {rows}");
    let shown = fixture.cli(&["project", "show", &folder.display().to_string()]);
    assert!(!shown.ok && shown.all().contains("does not decide which folder is the project"), "a held folder was shown as a project: {}", shown.all());
    let id = held["id"].as_str().unwrap().to_string();
    std::fs::remove_dir_all(&folder).unwrap();
    std::fs::rename(&original, &folder).unwrap();
    let back = fixture.cli(&["project", "list"]);
    assert!(back.ok && !back.stderr.contains("does not decide"), "moving the original back did not end the hold: {}", back.all());
    std::fs::rename(&folder, &original).unwrap();
    a_board_copied_into_a_new_folder_at(&original, &folder);
    let refused = fixture.cli(&["project", "remove", "--id", &id]);
    assert!(!refused.ok && refused.stderr.contains("held for the operator") && refused.stderr.contains("aside, then moves the original folder back"), "a held project was removed by its id, or the refusal names no way out: {}", refused.all());
    let after = fixture.cli(&["project", "list"]);
    assert!(!after.ok && after.stderr.contains("does not decide"), "a refused removal ended the hold: {}", after.all());
    let reopened = fixture.cli(&["project", "reopen", &folder.display().to_string()]);
    assert!(!reopened.ok && reopened.stderr.contains("does not decide which folder is the project") && !reopened.stderr.contains("is not closed"), "reopening a held folder said it is not closed: {}", reopened.all());
}

#[test]
fn accepting_a_held_folder_never_reads_the_password_from_a_pipe_and_with_no_terminal_changes_nothing() {
    use std::os::unix::process::CommandExt;
    const PASSWORD: &str = "correct horse battery";
    let fixture = Fixture::new("project-accept-no-terminal");
    resolute::daemon::credentials::set_the_password(&fixture.home(), PASSWORD).unwrap();
    let folder = fixture.root.join("work");
    std::fs::create_dir_all(&folder).unwrap();
    fixture.made_a_project(&folder);
    let folder = std::fs::canonicalize(&folder).unwrap();
    let original = fixture.root.join("the-original");
    std::fs::rename(&folder, &original).unwrap();
    a_board_copied_into_a_new_folder_at(&original, &folder);
    let rows: Value = serde_json::from_str(&fixture.cli(&["project", "list", "--json"]).stdout).expect("project list --json is JSON");
    let held = &rows["needs_the_operator"][0];
    let id = held["id"].as_str().unwrap_or_else(|| panic!("the control failed: no project is held: {rows}")).to_string();
    let token = held["identity"].as_str().unwrap().to_string();
    assert!(held["said"].as_str().is_some_and(|said| said.contains("project accept") && said.contains(&token)), "the hold does not print the command that accepts the folder, with its identity: {held}");
    let from_a_tool = common::processes::Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(["project", "accept", &id, "--folder", &folder.display().to_string(), "--identity", &token])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .env("RESOLUTE_TOOL_OWNER", "s_a_session")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the binary did not run"),
    )
    .output()
    .unwrap();
    let said_to_the_tool = String::from_utf8_lossy(&from_a_tool.stderr).into_owned();
    assert!(
        !from_a_tool.status.success() && !said_to_the_tool.contains("User password") && (said_to_the_tool.contains("session's tool tree") || said_to_the_tool.contains("session's tool sandbox")),
        "a process in a session's tool tree was not refused before the prompt: {said_to_the_tool}"
    );
    let mut command = std::process::Command::new(common::BIN);
    command
        .args(["project", "accept", &id, "--folder", &folder.display().to_string(), "--identity", &token])
        .current_dir(fixture.project())
        .env("RESOLUTE_HOME", fixture.home())
        .env("NO_COLOR", "1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    // SAFETY: setsid is async-signal-safe and runs in the child between fork and exec, so the child has no controlling terminal.
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let child = common::processes::Owned::adopt(command.spawn().expect("the binary did not run"));
    let out = child.typed_output(&format!("{PASSWORD}\n")).unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(!out.status.success() && stderr.contains("no terminal") && stderr.contains("never reads it from a pipe"), "the act read the password from a pipe, or did not say why it refused: {stderr}");
    let after = fixture.cli(&["project", "list"]);
    assert!(!after.ok && after.stderr.contains("does not decide which folder is the project"), "a refused act ended the hold: {}", after.all());
}

struct APage {
    surface: std::sync::Arc<resolute::daemon::browser::Surface>,
    page: std::sync::Arc<resolute::daemon::browser::Browser>,
}

impl APage {
    fn on(home: &std::path::Path) -> APage {
        let layout = resolute::storage::Layout::at(home);
        let registry = resolute::daemon::registry::Registry::new(home.to_path_buf(), resolute::daemon::perm::Broker::new());
        let mcp = std::sync::Arc::new(resolute::mcp::listen::Control::new(registry.clone(), resolute::storage::Layout::at(home), resolute::mcp::provider::Settings::default(), resolute::storage::perms::Policy::default()));
        let surface = std::sync::Arc::new(resolute::daemon::browser::Surface {
            registry,
            mcp,
            stores: std::sync::Arc::new(resolute::storage::stores::Roots::under_home(&layout)),
            policy: resolute::storage::perms::Policy::default(),
            access: std::sync::Arc::new(resolute::daemon::browser::Access::new("a-launch-token-for-this-test".to_string(), std::time::Duration::from_secs(30))),
        });
        let token = surface.access.exchange_launch_token(&surface.access.launch_token(), String::new()).expect("a launch link exchanges for a page token");
        let page = surface.access.find(&token).expect("the daemon knows the token it just minted");
        page.now_from(Some(std::net::IpAddr::from([127, 0, 0, 1])));
        page.unlock_this_page();
        APage { surface, page }
    }

    fn ask(&self, message: Value) -> Value {
        let answered = self.surface.handle_one_message(&self.page, &message.to_string());
        answered["messages"].as_array().and_then(|frames| frames.iter().find(|frame| frame["type"] == "reply" || frame["type"] == "error").cloned()).unwrap_or_else(|| panic!("the page was given no answer to {message}: {answered}"))
    }
}

#[test]
fn the_page_accepts_a_held_folder_with_the_identity_it_showed_and_the_user_password_and_refuses_a_removed_id_and_a_folder_not_its_own() {
    const PASSWORD: &str = "correct horse battery";
    let fixture = Fixture::new("project-accept-on-the-page");
    resolute::daemon::credentials::set_the_password(&fixture.home(), PASSWORD).unwrap();
    let made = |name: &str| {
        let folder = fixture.root.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        fixture.made_a_project(&folder);
        std::fs::canonicalize(&folder).unwrap()
    };
    let folder = made("work");
    let gone = made("gone");
    let replaced = made("replaced");
    std::fs::rename(&folder, fixture.root.join("the-original")).unwrap();
    a_board_copied_into_a_new_folder_at(&fixture.root.join("the-original"), &folder);
    let path = folder.display().to_string();
    let rows: Value = serde_json::from_str(&fixture.cli(&["project", "list", "--json"]).stdout).expect("project list --json is JSON");
    let id = rows["needs_the_operator"][0]["id"].as_str().unwrap_or_else(|| panic!("the control failed: no project is held: {rows}")).to_string();
    let token = rows["needs_the_operator"][0]["identity"].as_str().expect("an identity").to_string();
    let accept = |id: &str, folder: &str, identity: &str, password: &str| json!({"type": "project.accept", "project_id": id, "project_path": folder, "identity": identity, "password": password});
    let refused = |frame: &Value, said: &str| frame["type"] == "error" && frame["message"].as_str().is_some_and(|message| message.contains(said) && message.contains("Nothing was changed"));

    {
        let _daemon = fixture.start_daemon();
        let socket = fixture.home().join("resolute.sock");
        let on_the_socket = ask(&socket, accept(&id, &path, &token, PASSWORD));
        assert!(refused(&on_the_socket, "the control socket does not take a password"), "the control socket took the user password for the act: {on_the_socket}");
        let moved_on_the_socket = ask(&socket, json!({"type": "project.move", "project_path": path, "to": fixture.root.join("elsewhere").display().to_string(), "password": PASSWORD}));
        assert!(refused(&moved_on_the_socket, "the control socket does not take a password"), "the control socket took the user password for a move: {moved_on_the_socket}");
        let still = ask(&socket, json!({"type": "projects"}));
        assert_eq!(still["data"]["needs_the_operator"].as_array().map(Vec::len), Some(1), "a refused act on the socket ended the hold: {still}");
        fixture.stop_daemon();
    }

    let page = APage::on(&fixture.home());
    let listed = page.ask(json!({"type": "projects"}));
    let held = &listed["data"]["needs_the_operator"][0];
    assert_eq!((held["id"].as_str(), held["identity"].as_str(), held["path"].as_str()), (Some(id.as_str()), Some(token.as_str()), Some(path.as_str())), "the control failed: the page is not told of the held project as the command line is: {listed}");
    let id_of = |folder: &std::path::Path| {
        listed["data"]["projects"].as_array().and_then(|rows| rows.iter().find(|row| row["path"] == folder.display().to_string())).and_then(|row| row["project_id"].as_str()).map(str::to_string).unwrap_or_else(|| panic!("the control failed: {} has no id on the page: {listed}", folder.display()))
    };
    let (gone_id, replaced_id) = (id_of(&gone), id_of(&replaced));
    assert_eq!(page.ask(json!({"type": "project.remove", "project_path": gone.display().to_string()}))["type"], "reply", "the control failed: the project to be removed was not");
    std::fs::remove_dir_all(&replaced).unwrap();
    std::fs::create_dir_all(&replaced).unwrap();
    let still_held = || page.ask(json!({"type": "projects"}))["data"]["needs_the_operator"].as_array().map(Vec::len);

    let wrong = page.ask(accept(&id, &path, &token, "incorrect horse battery"));
    assert!(refused(&wrong, "password entered for it was refused"), "a wrong user password was not refused: {wrong}");
    let none = page.ask(accept(&id, &path, &token, ""));
    assert!(refused(&none, "needs the user password"), "no user password was not refused: {none}");
    let stale = page.ask(accept(&id, &path, "f0000000000000000:1:-", PASSWORD));
    assert!(refused(&stale, "was replaced") && stale["message"].as_str().is_some_and(|said| said.contains("Projects page")), "an identity the folder does not have was accepted, or the refusal points only at the command line: {stale}");
    let removed = page.ask(accept(&gone_id, &gone.display().to_string(), &token, PASSWORD));
    assert!(refused(&removed, "was removed from Resolute"), "a removed project's id was not refused for being removed: {removed}");
    let not_its_own = page.ask(accept(&replaced_id, &replaced.display().to_string(), &token, PASSWORD));
    assert!(refused(&not_its_own, "is not shown as that project"), "a folder that is not the project's own was not refused as such: {not_its_own}");
    assert_eq!(still_held(), Some(1), "a refused act ended the hold");

    let accepted = page.ask(accept(&id, &path, &token, PASSWORD));
    assert_eq!(accepted["type"], "reply", "the identity the page showed and the right password did not accept the folder: {accepted}");
    assert_eq!((accepted["data"]["project_id"].as_str(), accepted["data"]["project_path"].as_str(), accepted["data"]["accepted"].as_bool()), (Some(id.as_str()), Some(path.as_str()), Some(true)), "{accepted}");
    assert_eq!(still_held(), Some(0), "the accepted project is still held");
    let after = page.ask(json!({"type": "projects"}));
    assert!(
        after["data"]["projects"].as_array().is_some_and(|rows| rows.iter().any(|row| row["project_id"] == id.as_str() && row["path"] == path.as_str())),
        "the accepted folder is not listed as the project: {after}"
    );
    let again = page.ask(accept(&id, &path, &token, PASSWORD));
    assert!(refused(&again, "not held for the operator"), "an accepted folder was accepted again: {again}");
}

#[test]
fn accept_with_a_word_more_than_it_takes_is_refused_with_its_usage_and_changes_nothing() {
    let fixture = Fixture::new("project-accept-extra-words");
    let id = "0123456789abcdef0123456789abcdef";
    let split = fixture.cli(&["project", "accept", id, "--folder", "/home/u/my", "work", "--identity", "f1:2:-"]);
    assert!(!split.ok && split.stderr.contains("takes exactly the id") && split.stderr.contains("usage: resolute project accept"), "a folder split at its space was taken in part and the rest ignored: {}", split.all());
    let whole = fixture.cli(&["project", "accept", id, "--folder", "/home/u/the work", "--identity", "f1:2:-"]);
    assert!(!whole.ok && !whole.stderr.contains("takes exactly the id"), "control: the four words the command takes were refused as too many: {}", whole.all());
}
