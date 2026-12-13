mod common;
use resolute::storage::{
    Layout,
    automations::{Automations, Draft, RunState},
    perms::{Class, Policy},
};
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
fn daemon(fixture: &common::Fixture) -> common::processes::Owned {
    let mut held = common::processes::Owned::adopt(
        Command::new(common::BIN)
            .args(["daemon", "start"])
            .env("RESOLUTE_HOME", fixture.home())
            .current_dir(fixture.project())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let until = Instant::now() + Duration::from_secs(10);
    while Instant::now() < until {
        assert!(
            held.try_wait().unwrap().is_none(),
            "daemon exited before binding its socket"
        );
        if std::os::unix::net::UnixStream::connect(fixture.home().join("resolute.sock")).is_ok() {
            return held;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("daemon did not bind its isolated socket");
}
#[test]
fn removing_an_automation_removes_its_recorded_results_through_the_binary() {
    let fixture = common::Fixture::new("automation-results");
    fixture.write_config("[dashboard]\nenabled=false\n");
    let layout = Layout::at(fixture.home());
    let store = Automations::at(layout.automations(), Policy::default()).unwrap();
    let id = store
        .create(&Draft {
            name: "Read notes".into(),
            cron: "* * * * *".into(),
            instructions: "Read".into(),
            delivery: "dashboard".into(),
            enabled: false,
            ..Draft::default()
        })
        .unwrap();
    let run = store.open_run(id, 1_800_000_000, false).unwrap();
    let path = store
        .write_audit_copy(&store.get(id).unwrap(), 1_800_000_000, "A recorded result")
        .unwrap();
    store
        .close_run(run, RunState::Delivered, "done", path.to_str().unwrap())
        .unwrap();
    let _daemon = daemon(&fixture);
    let result = fixture.cli(&["automations", "remove", &id.to_string()]);
    println!("$ resolute automations remove {id}\n{}", result.all());
    assert!(result.ok, "{}", result.all());
    assert!(
        !path.exists(),
        "removed automation left unreachable result file at {}",
        path.display()
    );
    assert!(
        result.all().contains("1 result file"),
        "removal must count result files: {}",
        result.all()
    );
    assert!(
        result
            .all()
            .contains(&store.results_dir().display().to_string()),
        "removal must name the result directory: {}",
        result.all()
    );
    assert!(store.get(id).is_err());
    assert!(store.runs(Some(id), 10).unwrap().is_empty());
}
#[test]
fn first_run_configuration_is_private_before_the_daemon_sweeps_it() {
    let fixture = common::Fixture::new("first-config");
    let layout = Layout::at(fixture.home());
    resolute::setup::silent::run(&layout, Policy::default()).unwrap();
    let mode = std::fs::metadata(layout.config())
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    println!("silent::run config mode: {mode:04o}");
    assert_eq!(mode, 0o600, "first-run configuration is operator data");
}
#[test]
fn setup_markers_are_private_operator_configuration() {
    let fixture = common::Fixture::new("setup-marker");
    let layout = Layout::at(fixture.home());
    resolute::setup::cadence::Marker::default()
        .write(&layout, Policy::default())
        .unwrap();
    let mode = std::fs::metadata(layout.setup_marker())
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    println!("Marker::write mode: {mode:04o}");
    assert_eq!(mode, 0o600, "setup progress is operator configuration");
}
#[test]
fn a_configuration_is_private_even_without_a_credential() {
    let fixture = common::Fixture::new("config-class");
    let path = fixture.home().join("config.toml");
    std::fs::write(&path, "sandbox = true\n").unwrap();
    assert_eq!(
        resolute::storage::perms::class_for_a_configuration(&path),
        Class::Private,
        "configuration authority was treated as shareable"
    );
    std::fs::write(&path, "[model]\napi_key = \"sk-kept-private-0001\"\n").unwrap();
    assert_eq!(
        resolute::storage::perms::class_for_a_configuration(&path),
        Class::Private,
        "a configuration holding a credential is not kept private"
    );
}

#[test]
fn prompt_editing_starts_private_and_removes_the_finished_draft() {
    let fixture = common::Fixture::new("prompt-mode");
    let output = Command::new(common::BIN)
        .args(["prompt", "new", "Notebook", "--category", "General"])
        .env("RESOLUTE_HOME", fixture.home())
        .env(
            "EDITOR",
            "sh -c 'stat -c MODE=%a \"$1\"; printf written > \"$1\"' editor",
        )
        .current_dir(fixture.project())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    println!(
        "$ resolute prompt new Notebook --category General\n{text}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.status.success());
    assert!(
        text.contains("MODE=600"),
        "editor saw a broad initial mode: {text}"
    );
    let copies = std::fs::read_dir(fixture.home().join("drafts"))
        .unwrap()
        .map(|entry| entry.expect("draft directory entry must be readable"))
        .filter(|p| p.path().extension().and_then(|s| s.to_str()) == Some("txt"))
        .count();
    assert_eq!(copies, 0, "finished editor draft must be removed");
}

#[test]
fn cleanup_preserves_an_editor_after_its_parent_exits() {
    let fixture = common::Fixture::new("prompt-editor-lease");
    let editor = "sh -c 'printf %s \"$1\" > \"$DRAFT_NOTICE\"; sleep 2; printf written > \"$1\"; touch \"$DRAFT_FINISHED\"' editor";
    let notice = fixture.root.join("notice");
    let finished = fixture.root.join("finished");
    let child = common::processes::Owned::adopt(
        Command::new(common::BIN)
            .args(["prompt", "new", "Notebook", "--category", "General"])
            .env("RESOLUTE_HOME", fixture.home())
            .env("EDITOR", editor)
            .env("DRAFT_NOTICE", &notice)
            .env("DRAFT_FINISHED", &finished)
            .current_dir(fixture.project())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let until = Instant::now() + Duration::from_secs(5);
    while !notice.exists() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    let path = std::path::PathBuf::from(
        std::fs::read_to_string(&notice).expect("editor did not announce its draft"),
    );
    child.kill_hard();
    resolute::storage::drafts::sweep(path.parent().unwrap()).unwrap();
    assert!(
        path.exists(),
        "cleanup erased text still owned by a live editor"
    );
    while !finished.exists() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        finished.exists(),
        "editor did not finish within the bounded probe"
    );
    std::thread::sleep(Duration::from_millis(100));
    resolute::storage::drafts::sweep(path.parent().unwrap()).unwrap();
    assert!(
        !path.exists(),
        "abandoned editor text survived after its lease ended"
    );
}

#[test]
fn a_collapsed_paste_is_private_and_lives_until_its_owner_releases_it() {
    let fixture = common::Fixture::new("paste-lease");
    let paste = resolute::cli::ui::paste::collapse(
        "one\ntwo\nthree\nfour\nfive\nsix",
        1,
        &fixture.home(),
        "120000",
    )
    .unwrap();
    let path = paste.path.clone();
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "collapsed paste must begin private");
    resolute::storage::drafts::sweep(path.parent().unwrap()).unwrap();
    assert_eq!(
        resolute::cli::ui::paste::expand(&paste.placeholder(), std::slice::from_ref(&paste)),
        "one\ntwo\nthree\nfour\nfive\nsix"
    );
    drop(paste);
    assert!(
        !path.exists(),
        "released paste must have a bounded lifetime"
    );
}

fn socket_call(fixture: &common::Fixture, message: serde_json::Value) -> serde_json::Value {
    use std::io::{BufRead, Write};
    let mut socket =
        std::os::unix::net::UnixStream::connect(fixture.home().join("resolute.sock")).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    writeln!(socket, "{message}").unwrap();
    let mut reader = std::io::BufReader::new(socket);
    for _ in 0..20 {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let value: serde_json::Value = serde_json::from_str(&line).unwrap();
        if value["type"] == "reply" || value["type"] == "error" {
            println!("socket {message} -> {value}");
            return value;
        }
    }
    panic!("control socket did not answer the request");
}

#[test]
fn socket_started_automations_have_distinct_removable_result_files() {
    use serde_json::json;
    let fixture = common::Fixture::new("automation-copy-identity");
    let provider = common::FakeProvider::start(vec![common::Reply::text("Read the note.")]);
    fixture.write_config(&format!("[model]\nbackend=\"openai\"\nid=\"probe-model\"\nbase_url=\"{}\"\n[dashboard]\nenabled=false\n",provider.base_url()));
    let _daemon = daemon(&fixture);
    let mut paths = Vec::new();
    for name in ["Clashing/path", "Clashing-path"] {
        let made = socket_call(
            &fixture,
            json!({"type":"store","store":"automations","action":"create","args":{"name":name,"cron":"* * * * *","enabled":false,"instructions":"Read a note","delivery":"dashboard"}}),
        );
        let id = made["data"]["id"].as_i64().unwrap();
        let fired = socket_call(&fixture, json!({"type":"automation.test","id":id}));
        assert_eq!(fired["type"], "reply");
        let rows = socket_call(
            &fixture,
            json!({"type":"store","store":"automations","action":"runs","args":{"id":id}}),
        );
        let path =
            std::path::PathBuf::from(rows["data"]["runs"][0]["result_path"].as_str().unwrap());
        assert!(path.exists(), "the run must write the result it names");
        paths.push((id, path));
    }
    assert_ne!(
        paths[0].1, paths[1].1,
        "different automations must not overwrite each other's result"
    );
    for (id, path) in paths {
        let removed = fixture.cli(&["automations", "remove", &id.to_string()]);
        println!("$ resolute automations remove {id}\n{}", removed.all());
        assert!(removed.ok, "{}", removed.all());
        assert!(
            !path.exists(),
            "removing the socket-started automation must remove its result"
        );
    }
}

#[test]
fn termination_stops_a_running_session_before_its_next_model_turn() {
    let fixture = common::Fixture::new("agent-stop-copy");
    let provider = common::FakeProvider::start_concurrent(
        vec![
            common::Reply::tool("Read", "{\"path\":\"note.txt\"}"),
            common::Reply::text("The note was read."),
        ],
        Duration::from_millis(800),
    );
    fixture.write_config(&format!(
        "[model]\nbackend=\"openai\"\nid=\"probe-model\"\nbase_url=\"{}\"\n",
        provider.base_url()
    ));
    let source = fixture.root.join("source");
    std::fs::create_dir(&source).unwrap();
    let body = format!(
        "[agent]\nname=\"reader\"\nversion=\"{}\"\nsummary=\"Reads a note\"\nlicense=\"AGPL-3.0\"\n[identity]\nrole=\"reader\"\npersona=\"Read the note.\"\n[runtime]\nmodel=\"probe-model\"\n[memory]\nscope=\"agent\"\n[schedule]\ntype=\"event-driven\"\n",
        env!("CARGO_PKG_VERSION")
    );
    std::fs::write(source.join("resolute.toml"), body).unwrap();
    let install = fixture.cli(&["agent", "install", source.to_str().unwrap()]);
    assert!(install.ok, "{}", install.all());
    let activate = fixture.cli(&["agent", "activate", "reader"]);
    assert!(activate.ok, "{}", activate.all());
    let mut child = common::processes::Owned::adopt(
        Command::new(common::BIN)
            .args(["task", "assign", "reader", "Read the note"])
            .env("RESOLUTE_HOME", fixture.home())
            .current_dir(fixture.project())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let until = Instant::now() + Duration::from_secs(5);
    while provider.requests().is_empty() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        !provider.requests().is_empty(),
        "the operator command did not reach the fake provider"
    );
    let result = fixture.cli(&["agent", "terminate", "reader"]);
    println!("$ resolute agent terminate reader\n{}", result.all());
    assert!(result.ok, "{}", result.all());
    assert!(
        result.all().contains("its open sessions are killed"),
        "termination must describe what happens to a running session: {}",
        result.all()
    );
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        assert!(
            Instant::now() < until,
            "the task outlived the bounded probe"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        provider.requests().len(),
        1,
        "a terminated agent's session asked the model again"
    );
    let mut logged = String::new();
    for entry in common::reads::absent_or_list(&fixture.home().join("sessions")) {
        logged.push_str(&common::reads::absent_or_read(&entry.path().join("events.jsonl")));
    }
    let ended_killed = logged
        .lines()
        .any(|line| line.contains("\"session_end\"") && line.contains("\"final_state\":\"killed\""));
    let by_the_operator = logged
        .lines()
        .any(|line| line.contains("\"session_state_change\"") && line.contains("operator_kill"));
    assert!(
        ended_killed && by_the_operator,
        "the agent's session did not end killed by the operator:\n{logged}"
    );
}

#[test]
fn the_prompt_drawer_edits_a_private_copy_and_releases_it() {
    if let Ok(home) = std::env::var("DRAWER_PROBE_HOME") {
        struct Choices {
            choices: std::collections::VecDeque<usize>,
        }
        impl resolute::cli::settings::Ask for Choices {
            fn choice(
                &mut self,
                _title: &str,
                _options: &[String],
            ) -> std::io::Result<Option<usize>> {
                Ok(self.choices.pop_front())
            }
            fn line(
                &mut self,
                _prompt: &str,
                _default: Option<&str>,
                _mask: bool,
            ) -> std::io::Result<Option<String>> {
                Ok(Some("Notebook".into()))
            }
            fn say(&mut self, text: &str) -> std::io::Result<()> {
                println!("{text}");
                Ok(())
            }
        }
        let layout = Layout::at(home);
        let mut ask = Choices {
            choices: [0, 0, 1].into(),
        };
        let outcome = resolute::cli::promptdrawer::open(&mut ask, &layout, &std::env::current_dir().expect("a directory")).unwrap();
        assert!(
            matches!(outcome, resolute::cli::promptdrawer::Outcome::Changed(_)),
            "{outcome:?}"
        );
        return;
    }
    let fixture = common::Fixture::new("drawer-mode");
    let layout = Layout::at(fixture.home());
    resolute::storage::prompts::Library::open(&layout, Policy::default())
        .unwrap()
        .create_prompt("Notebook", "General", "Private paragraphs")
        .unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "the_prompt_drawer_edits_a_private_copy_and_releases_it",
            "--nocapture",
        ])
        .env("DRAWER_PROBE_HOME", fixture.home())
        .env("EDITOR", "/usr/bin/stat")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    println!("promptdrawer::open with scripted choices and stat as editor\n{text}");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        text.contains("(0600/"),
        "the drawer editor must receive a private copy: {text}"
    );
    let files = std::fs::read_dir(fixture.home().join("drafts"))
        .unwrap()
        .map(|entry| entry.expect("drawer directory must be readable"))
        .filter(|entry| entry.path().extension().and_then(|s| s.to_str()) == Some("txt"))
        .count();
    assert_eq!(files, 0, "closed drawer must release its copy");
}
