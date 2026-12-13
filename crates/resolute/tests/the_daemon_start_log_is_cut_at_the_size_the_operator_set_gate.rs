mod common;

use common::{FakeProvider, Fixture, Reply};

fn a_run_that_starts_the_daemon(tag: &str, daemon_log: &str) -> (bool, String) {
    let provider = FakeProvider::start(vec![Reply::text("On it.")]);
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"tk-gate-startlog-01\"\n\n{daemon_log}[daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    std::fs::create_dir_all(fixture.project().join(".resolute")).unwrap();
    std::fs::write(fixture.home().join("daemon-start.log"), vec![b'x'; 3 * 512 * 1024]).unwrap();
    let run = fixture.cli(&["run", "--detach", "hello"]);
    let _ = fixture.cli(&["daemon", "stop"]);
    (fixture.home().join("daemon-start.log.1").exists(), run.all())
}

#[test]
fn the_log_of_a_daemon_a_run_starts_is_cut_at_the_operators_size() {
    let (cut, said) = a_run_that_starts_the_daemon("startlog-default", "");
    assert!(!cut, "the control failed: a 1.5 MB start log was cut under the 10 MB default:\n{said}");
    let (cut, said) = a_run_that_starts_the_daemon("startlog-one", "[daemon_log]\nmax_size_mb = 1\n\n");
    assert!(cut, "daemon_log.max_size_mb = 1 was set and a 1.5 MB daemon-start.log was not cut:\n{said}");
}
