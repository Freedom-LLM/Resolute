mod common;

use common::{Fixture, processes, reads};
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn wait_for(mut condition: impl FnMut() -> bool, seconds: u64) -> bool {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    while Instant::now() < deadline {
        if condition() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

fn a_model_that_never_answers() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let port = listener.local_addr().expect("its address").port();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for stream in listener.incoming().flatten() {
            held.push(stream);
        }
    });
    port
}

#[test]
fn an_automation_fires_on_time_while_a_scheduled_agent_waits_on_its_model() {
    let port = a_model_that_never_answers();
    let fixture = Fixture::new("cron-agent-holds-nothing");
    fixture.write_config(&format!(
        "model_timeout_sec = 600\nmodel_max_retries = 0\n\n[model]\nbackend = \"custom\"\nid = \"test/model\"\n\
         base_url = \"http://127.0.0.1:{port}/v1\"\napi_key = \"test-key\"\n\n\
         [daemon]\nmax_concurrent_sessions = 4\nshutdown_grace_secs = 0\n\n[dashboard]\nport = 0\n"
    ));

    let package = fixture.root.join("pkg-scout");
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(
        package.join("resolute.toml"),
        "[agent]\nname = \"scout\"\nversion = \"1.0.0\"\nsummary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
         [identity]\nrole = \"researcher\"\npersona = \"scout validates every source before surfacing a claim.\"\n\n\
         [runtime]\nmodel = \"test/model\"\n\n[memory]\nscope = \"agent\"\n\n[schedule]\ntype = \"event-driven\"\n",
    )
    .unwrap();
    let installed = fixture.cli(&["agent", "install", package.to_str().unwrap()]);
    assert!(installed.ok, "agent install failed: {}", installed.all());
    let manifest = resolute::agents::identity::install_dir(&resolute::storage::Layout::at(fixture.home()), "scout")
        .expect("an agent directory")
        .join(resolute::agents::identity::MANIFEST_FILE);
    let body = reads::must_read(&manifest).replace("type = \"event-driven\"", "type = \"cron\"\ncron = \"* * * * *\"");
    std::fs::write(&manifest, &body).unwrap();
    assert!(fixture.cli(&["agent", "activate", "scout"]).ok);

    let store = resolute::storage::automations::Automations::at(
        fixture.home().join("automations"),
        resolute::storage::perms::Policy::default(),
    )
    .expect("automation store");
    let id = store
        .create(&resolute::storage::automations::Draft {
            name: "Every minute".into(),
            enabled: true,
            cron: "* * * * *".into(),
            instructions: "Say hello.".into(),
            delivery: "dashboard".into(),
            ..Default::default()
        })
        .expect("an automation");

    let daemon = processes::Owned::adopt(
        Command::new(common::BIN)
            .args(["daemon", "start"])
            .env("RESOLUTE_HOME", fixture.home())
            .current_dir(fixture.project())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("daemon start"),
    );
    let log = || reads::absent_or_read(&fixture.home().join("daemon.log"));
    assert!(wait_for(|| UnixStream::connect(fixture.home().join("resolute.sock")).is_ok(), 15), "{}", log());

    let woken_by_cron = || {
        reads::absent_or_list(&fixture.home().join("sessions")).iter().any(|session| {
            reads::absent_or_read(&session.path().join("events.jsonl")).contains("\"wake_reason\":\"cron_fired\"")
        })
    };
    let agent_woke = wait_for(woken_by_cron, 20);
    let fired = wait_for(|| store.runs(Some(id), 1).map(|runs| runs.into_iter().next()).ok().flatten().is_some(), 25);
    let runs = store.runs(Some(id), 10).unwrap_or_default();
    let said = log();
    store.set_enabled(id, false).ok();
    let _ = fixture.cli(&["daemon", "stop"]);
    drop(daemon);

    assert!(agent_woke, "the control: the scheduled agent never woke, so nothing was waiting on its model\n{said}");
    assert!(
        fired,
        "no automation run was opened in 25s while a scheduled agent waited on a model that never answers\n{said}"
    );
    assert!(
        runs.iter().all(|run| !run.detail.contains("was not running")),
        "a running daemon wrote its own automation fire down as missed: {:?}",
        runs.iter().map(|run| run.detail.clone()).collect::<Vec<_>>()
    );
}
