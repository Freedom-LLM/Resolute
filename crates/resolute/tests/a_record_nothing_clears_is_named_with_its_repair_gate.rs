mod common;

use common::{BIN, Fixture};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn set_aside(record: &Path) -> String {
    format!("mv '{}' '{}.damaged'", record.display(), record.display())
}

fn installed_copy(fixture: &Fixture) -> PathBuf {
    let folder = fixture.root.join("installed");
    std::fs::create_dir_all(&folder).unwrap();
    let copy = folder.join("resolute");
    std::fs::copy(BIN, &copy).unwrap();
    copy
}

fn run_installed(fixture: &Fixture, installed: &Path, args: &[&str]) -> (bool, String, String) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let spawned = loop {
        let started = Command::new(installed)
            .args(args)
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        match started {
            Err(why) if why.kind() == std::io::ErrorKind::ExecutableFileBusy && std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(20)),
            other => break other.expect("the installed copy did not run"),
        }
    };
    let held = common::processes::Owned::adopt(spawned);
    let out = held.output().expect("the installed copy did not finish");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    (out.status.success(), format!("{stdout}{}", String::from_utf8_lossy(&out.stderr)), stdout)
}

fn stuck_row(fixture: &Fixture, installed: &Path) -> String {
    let (_, said, stdout) = run_installed(fixture, installed, &["doctor", "--json"]);
    let value: serde_json::Value = serde_json::from_str(&stdout).unwrap_or_else(|why| panic!("doctor --json printed no JSON ({why}): {said}"));
    let row = value["checks"].as_array().unwrap().iter().find(|row| row["check"] == "Stuck records").cloned();
    let row = row.unwrap_or_else(|| panic!("doctor has no row for records nothing clears:\n{said}"));
    format!("{} {}", row["status"].as_str().unwrap_or_default(), row["current"].as_str().unwrap_or_default())
}

fn install_scout(fixture: &Fixture) {
    let dir = fixture.root.join("pkg-scout");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        "[agent]\nname = \"scout\"\nversion = \"1.0.0\"\nsummary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
         [identity]\nrole = \"researcher\"\npersona = \"scout checks each source.\"\n\n\
         [runtime]\nmodel = \"test/model\"\n\n[memory]\nscope = \"agent\"\n\n[schedule]\ntype = \"event-driven\"\n",
    )
    .unwrap();
    let installed = fixture.cli(&["agent", "install", dir.to_str().unwrap()]);
    assert!(installed.ok, "the control: the agent did not install: {}", installed.all());
}

#[test]
fn doctor_names_each_stuck_record_with_the_step_that_clears_it() {
    let fixture = Fixture::new("stuck-records-doctor");
    let installed = installed_copy(&fixture);
    let tool_record = fixture.home().join("tool-lifetimes").join("cut-short.json");
    std::fs::create_dir_all(tool_record.parent().unwrap()).unwrap();
    std::fs::write(&tool_record, "{\"boot\":").unwrap();
    let uninstall_record = fixture.home().join(".agent-uninstall-scout.json");
    std::fs::write(&uninstall_record, "{\"agent\":").unwrap();
    let update_record = fixture.root.join("installed").join("resolute.unconfirmed");
    std::fs::write(&update_record, "{\"version\":").unwrap();
    let row = stuck_row(&fixture, &installed);
    for record in [&tool_record, &uninstall_record, &update_record] {
        assert!(row.contains(&record.display().to_string()), "doctor does not name the stuck record {}:\n{row}", record.display());
        assert!(row.contains(&set_aside(record)), "doctor names {} without the step that clears it:\n{row}", record.display());
    }
    assert!(row.contains("resolute agent uninstall scout"), "doctor does not say what finishes the held-out removal:\n{row}");
    for record in [&tool_record, &uninstall_record, &update_record] {
        let mut aside = record.as_os_str().to_owned();
        aside.push(".damaged");
        std::fs::rename(record, &aside).unwrap();
    }
    let row = stuck_row(&fixture, &installed);
    assert!(row.starts_with("GREEN"), "the step doctor named did not clear what it named:\n{row}");
}

#[test]
fn an_update_record_that_stops_a_start_is_named_where_it_is() {
    let fixture = Fixture::new("stuck-update-record");
    let installed = installed_copy(&fixture);
    let record = fixture.root.join("installed").join("resolute.unconfirmed");
    std::fs::write(&record, "{\"version\":").unwrap();
    let (ok, said, _) = run_installed(&fixture, &installed, &["update", "check"]);
    assert!(!ok, "the control: an unreadable update record did not stop the command: {said}");
    assert!(said.contains(&record.display().to_string()), "the refusal does not say where the record is: {said}");
    assert!(said.contains(&set_aside(&record)), "the refusal names no step that clears the record: {said}");
    assert!(!said.contains("/proc/"), "the refusal names a path the operator cannot use: {said}");
}

#[test]
fn a_damaged_uninstall_record_names_a_step_that_clears_it() {
    let fixture = Fixture::new("stuck-uninstall-record");
    install_scout(&fixture);
    let record = fixture.home().join(".agent-uninstall-scout.json");
    std::fs::write(&record, "{\"agent\":").unwrap();
    let refused = fixture.cli(&["agent", "uninstall", "scout"]);
    assert!(!refused.ok, "the control: a damaged uninstall record did not stop the uninstall: {}", refused.all());
    assert!(refused.all().contains(&set_aside(&record)), "the refusal names no step that clears the record: {}", refused.all());
    let mut aside = record.as_os_str().to_owned();
    aside.push(".damaged");
    std::fs::rename(&record, &aside).unwrap();
    let finished = fixture.cli(&["agent", "uninstall", "scout"]);
    assert!(finished.ok, "the step the refusal named did not let the uninstall finish: {}", finished.all());
    let listed = fixture.cli(&["agent", "list"]);
    assert!(!listed.all().contains("scout"), "the agent is still installed after the named step: {}", listed.all());
}
