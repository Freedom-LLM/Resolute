mod common;

use common::{BIN, FakeProvider, Fixture, Reply, processes};
use std::os::unix::ffi::OsStrExt;
use std::process::{Command, Stdio};

#[test]
fn a_session_is_refused_in_a_folder_whose_name_is_not_utf8_rather_than_started_on_another_name() {
    let provider = FakeProvider::start(vec![Reply::text("Done."), Reply::text("Done.")]);
    let fixture = Fixture::new("latin1-folder");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
    let control = fixture.cli(&["run", "--no-setup", "say done"]);
    assert!(control.all().contains("Done."), "the control: a session in an ordinary folder did not run:\n{}", control.all());
    let asked_before = provider.requests().len();

    let folder = fixture.root.join(std::ffi::OsStr::from_bytes(b"caf\xe9"));
    std::fs::create_dir_all(&folder).unwrap();
    let held = processes::Owned::adopt(
        Command::new(BIN)
            .args(["run", "--no-setup", "say done"])
            .current_dir(&folder)
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the binary did not run"),
    );
    let out = held.output().expect("the binary did not finish");
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    println!("{said}");
    assert!(!out.status.success(), "a session started in a folder whose name is not UTF-8:\n{said}");
    assert!(said.contains("not valid UTF-8"), "the refusal does not say why:\n{said}");
    assert_eq!(provider.requests().len(), asked_before, "the model was asked something for a session that should not have started");
}
