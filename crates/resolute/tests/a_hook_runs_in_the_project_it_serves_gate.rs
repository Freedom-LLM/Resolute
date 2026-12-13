mod common;
#[path = "common/enforcement.rs"]
mod enforcement;

use common::{FakeProvider, Fixture, Reply, processes};

#[test]
fn a_hook_of_a_daemon_session_uses_the_safe_default_and_an_explicit_project() {
    if enforcement::free_bytes(&resolute::storage::scratch::root()) < (11 * 1024 + 512) * 1024 * 1024 {
        enforcement::stood_down("daemon hook directory fixtures", Some("the fixture disk is below the test write floor; the operator must free space before measuring"), "this target after the operator frees fixture space");
        return;
    }
    for explicit in [false, true] {
        let provider = FakeProvider::start(vec![Reply::text("On it.")]);
        let fixture = Fixture::new(&format!("hook-works-in-{explicit}"));
        let elsewhere = fixture.root.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let said = fixture.root.join("hook-cwd.txt");
        let script = fixture.root.join("where-hook.py");
        std::fs::write(
            &script,
            format!(
                "import os, sys, json\nopen({:?}, 'w').write(os.getcwd())\n\
                 for line in sys.stdin:\n    sys.stdout.write(json.dumps({{\"response\": \"allow\"}}) + chr(10)); sys.stdout.flush()\n",
                said.display().to_string()
            ),
        )
        .unwrap();
        fixture.write_config(&format!(
            "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"tk-gate-hookcwd-01\"\n\n\
             [daemon]\nshutdown_grace_secs = 1\n\n\
             [hooks]\n{}\n[hooks.custom]\nwhere = {{ event = \"pre_user_msg\", command = \"python3 {}\", scope = \"global\" }}\n",
            provider.base_url(),
            if explicit { format!("working_directory = {:?}", fixture.project().display().to_string()) } else { String::new() },
            script.display()
        ));

        let _daemon = processes::Owned::adopt(
            std::process::Command::new(env!("CARGO_BIN_EXE_resolute"))
                .args(["daemon", "start"])
                .current_dir(&elsewhere)
                .env("RESOLUTE_HOME", fixture.home())
                .env("NO_COLOR", "1")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("the daemon did not start"),
        );
        let socket = fixture.home().join("resolute.sock");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while std::os::unix::net::UnixStream::connect(&socket).is_err() {
            assert!(std::time::Instant::now() < deadline, "the daemon did not open its socket");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }

        let run = fixture.cli(&["run", "--detach", "say where you are"]);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while !said.exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let ran_in = common::reads::absent_or_read(&said);
        let stopped = fixture.cli(&["daemon", "stop"]);

        assert!(!ran_in.is_empty(), "the hook never ran.\nrun: {}\nstop: {}", run.all(), stopped.all());
        assert_ne!(
            std::path::Path::new(&ran_in).canonicalize().ok(),
            elsewhere.canonicalize().ok(),
            "the hook ran where the daemon was started, not in the session's project"
        );
        assert_eq!(
            std::path::Path::new(&ran_in).canonicalize().ok(),
            if explicit { fixture.project().canonicalize().ok() } else { std::path::Path::new("/").canonicalize().ok() },
            "the hook ran in {ran_in:?}, ignoring its selected directory (explicit={explicit})"
        );
    }
}
