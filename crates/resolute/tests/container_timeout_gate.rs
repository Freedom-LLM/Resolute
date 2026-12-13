mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

fn model_config(provider: &FakeProvider) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url()
    )
}

fn fake_runtime(fixture: &Fixture, body: &str) -> FakeRuntime {
    use std::os::unix::fs::PermissionsExt;
    let dir=fixture.home().join("fakebin");
    std::fs::create_dir_all(&dir).unwrap();
    let path=dir.join("docker");let sleeper=dir.join("sleep");
    let sessions=fixture.home().join("sessions");
    let pids=fixture.home().join("runtime-pids");
    let live=fixture.home().join("runtime-live");
    std::fs::write(&live,b"").unwrap();
    let register=format!(r#"start=$(awk '{{print $22}}' "/proc/$$/stat") || exit 1
printf '%s %s\n' "$$" "$start" >> '{}' || exit 1
[ -f '{}' ] || exit 0"#,pids.display(),live.display());
    std::fs::write(&path,format!(r#"#!/bin/sh
if [ "$1" = image ]; then
  printf '[{{"Config":{{"Volumes":null}}}}]'
  exit 0
fi
if [ "$1" = inspect ]; then
  session=$(ls -t '{}' | head -1)
  printf '[{{"Config":{{"Labels":{{"resolute.session":"%s"}}}}}}]' "$session"
  exit 0
fi
{register}
PATH='{}':$PATH
export PATH
{body}
"#,sessions.display(),dir.display())).unwrap();
    std::fs::write(&sleeper,format!("#!/bin/sh\n{register}\nexec /bin/sleep \"$@\"\n")).unwrap();
    for file in [&path,&sleeper] {std::fs::set_permissions(file,std::fs::Permissions::from_mode(0o755)).unwrap();}
    std::os::unix::fs::symlink(&path,dir.join("podman")).unwrap();
    FakeRuntime {path:dir,home:fixture.home()}
}


fn fake_birth(pid: i32) -> Option<(u64, bool)> {
    let stat=String::from_utf8(common::reads::a_process_file(std::path::Path::new(&format!("/proc/{pid}/stat")))?).ok()?;
    let fields:Vec<_>=stat.rsplit_once(") ")?.1.split_whitespace().collect();
    Some((fields.get(19)?.parse().ok()?,*fields.first()?=="Z"))
}

fn fake_processes(home: &std::path::Path) -> Vec<(i32,u64)> {
    let trace=common::reads::absent_or_read(&home.join("runtime-pids"));
    let mut processes=Vec::new();
    for line in trace.lines() {
        let mut fields=line.split_whitespace();
        let (Some(pid),Some(start))=(fields.next().and_then(|pid|pid.parse::<i32>().ok()),fields.next().and_then(|start|start.parse::<u64>().ok())) else {continue;};
        processes.push((pid,start));
        if fake_birth(pid).is_some_and(|(birth,_)|birth==start) {
            processes.extend(common::processes::descendants_of(pid,std::path::Path::new("/proc")));
        }
    }
    processes.sort_unstable();processes.dedup();processes
}

fn fake_still_runs(process: &(i32,u64)) -> bool {
    fake_birth(process.0).is_some_and(|(start,zombie)|start==process.1&&!zombie)
}

fn stop_fake_processes(processes: &[(i32,u64)]) {
    for process in processes.iter().filter(|process|fake_still_runs(process)) {
        // SAFETY: the identity matches a fake process this fixture started.
        unsafe {libc::kill(process.0,libc::SIGKILL);}
    }
    let deadline=std::time::Instant::now()+std::time::Duration::from_secs(2);
    while processes.iter().any(fake_still_runs)&&std::time::Instant::now()<deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

struct FakeRuntime {
    path: std::path::PathBuf,
    home: std::path::PathBuf,
}

impl std::ops::Deref for FakeRuntime {
    type Target=std::path::Path;
    fn deref(&self) -> &Self::Target {&self.path}
}

impl Drop for FakeRuntime {
    fn drop(&mut self) {
        let _=std::fs::remove_file(self.home.join("runtime-live"));
        stop_fake_processes(&fake_processes(&self.home));
    }
}

fn assert_fake_runtime_stopped(fixture: &Fixture, finish: impl FnOnce()) {
    let processes=fake_processes(&fixture.home());
    assert!(!processes.is_empty(),"the fake runtime did not record its process identities");
    finish();
    let left:Vec<_>=processes.iter().copied().filter(fake_still_runs).collect();
    stop_fake_processes(&processes);
    assert!(left.is_empty(),"fake runtime processes survived the row: {left:?}");
}


fn exercise_fake_guard_end(unwind: bool, orphan: bool) {
    let fixture=Fixture::new(if orphan {"runtime-orphan"} else if unwind {"runtime-unwind"} else {"runtime-drop"});
    let bin=fake_runtime(&fixture,if orphan {"sleep 600 &\nexit 0"} else {"sleep 600"});
    let mut child=common::processes::Owned::adopt(std::process::Command::new("/bin/sh").arg(bin.join("docker")).arg("stop").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap());
    let deadline=std::time::Instant::now()+std::time::Duration::from_secs(5);
    let ready=loop {
        let processes=fake_processes(&fixture.home());
        if processes.iter().any(|process|fake_still_runs(process)&&common::reads::a_process_file(std::path::Path::new(&format!("/proc/{}/comm",process.0))).is_some_and(|name|name.trim_ascii()==b"sleep")){break true;}
        if std::time::Instant::now()>=deadline {stop_fake_processes(&processes);break false;}
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    assert!(ready,"the fake runtime never started its sleeper");
    if orphan {assert!(child.wait().unwrap().success(),"the fake parent did not exit before guard cleanup");}
    assert_fake_runtime_stopped(&fixture,|| {
        if unwind {
            let caught=std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _runtime=bin;
                panic!("runtime unwind control");
            }));
            assert!(caught.is_err());
        } else {drop(bin);}
    });
    drop(child);
}

#[test]
fn a_fake_runtime_stops_when_its_fixture_guard_ends() {exercise_fake_guard_end(false,false);}

#[test]
fn a_fake_runtime_stops_when_its_fixture_guard_unwinds() {exercise_fake_guard_end(true,false);}

#[test]
fn an_orphaned_fake_sleeper_stops_when_its_fixture_guard_ends() {exercise_fake_guard_end(false,true);}

#[test]
fn gate_a_killed_container_command_is_a_failed_tool_result_carrying_timeout() {
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Orchestrate",
            "{\"action\":\"stop\",\"container_id\":\"resolute-gate-container\"}",
        ),
        Reply::text("The container command timed out."),
    ]);
    let fixture = Fixture::new("containertimeout");
    fixture.write_config(&format!(
        "{}\n[[grants]]\ntool = \"Orchestrate\"\nscope = \"neutral:**\"\n\
         [limits]\ncontainer_action_timeout_secs = 10\n",
        model_config(&provider)
    ));
    let bin = fake_runtime(
        &fixture,
        "echo 'stopping resolute-gate-container' >&2\nsleep 600",
    );

    let run = fixture.cli_with_path(&["run", "stop the container"], Some(&bin));
    assert!(run.ok, "the session did not run: {}", run.all());

    let events = fixture.events();
    let results = events_of(&events, "tool_result");
    let call = results
        .iter()
        .find(|e| e["payload"]["tool"] == "Orchestrate")
        .unwrap_or_else(|| panic!("no Orchestrate tool_result at all: {events:#?}"));

    assert_eq!(
        call["payload"]["success"],
        serde_json::Value::Bool(false),
        "a container command the daemon killed was logged as a successful call: {call}"
    );
    assert_eq!(
        call["payload"]["error"], "timeout",
        "the error field does not carry the declared token, so nothing can count \
         this failure as one: {call}"
    );
    assert!(
        !events_of(&events, "model_turn").is_empty(),
        "the session did not continue past the timeout: {events:#?}"
    );

    let stderr = call["payload"]["result"]["stderr"]
        .as_str()
        .unwrap_or_default();
    assert!(
        stderr.contains("wall-time limit"),
        "the agent was told nothing about why the container command stopped: {call}"
    );
    assert!(
        stderr.contains("stopping resolute-gate-container"),
        "what the runtime printed before it was killed was thrown away: {call}"
    );
    assert_fake_runtime_stopped(&fixture,||drop(bin));

}

#[test]
fn control_a_container_command_that_finishes_is_logged_as_a_success() {
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Orchestrate",
            "{\"action\":\"stop\",\"container_id\":\"resolute-gate-container\"}",
        ),
        Reply::text("The container stopped."),
    ]);
    let fixture = Fixture::new("containertimeoutcontrol");
    fixture.write_config(&format!(
        "{}\n[[grants]]\ntool = \"Orchestrate\"\nscope = \"neutral:**\"\n",
        model_config(&provider)
    ));
    let bin = fake_runtime(&fixture, "echo resolute-gate-container\nexit 0");

    let run = fixture.cli_with_path(&["run", "stop the container"], Some(&bin));
    assert!(run.ok, "the session did not run: {}", run.all());

    let events = fixture.events();
    let call = events_of(&events, "tool_result")
        .into_iter()
        .find(|e| e["payload"]["tool"] == "Orchestrate")
        .unwrap_or_else(|| panic!("no Orchestrate tool_result at all"));

    assert_eq!(
        call["payload"]["success"],
        serde_json::Value::Bool(true),
        "a container command that finished was logged as a failure: {call}"
    );
    assert!(
        call["payload"]["error"].is_null(),
        "a call that succeeded carries an error: {call}"
    );
    assert_eq!(
        call["payload"]["result"]["stopped"],
        serde_json::Value::Bool(true),
        "`stop: {{stopped: bool}}` is the declared shape and it did not survive: {call}"
    );
}

#[test]
fn gate_the_operator_can_set_the_container_action_deadline() {
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Orchestrate",
            "{\"action\":\"stop\",\"container_id\":\"resolute-gate-container\"}",
        ),
        Reply::text("The container command timed out."),
    ]);
    let fixture = Fixture::new("containerlimitkey");
    fixture.write_config(&format!(
        "{}\n[limits]\ncontainer_action_timeout_secs = 2\n\
         \n[[grants]]\ntool = \"Orchestrate\"\nscope = \"neutral:**\"\n",
        model_config(&provider)
    ));
    let bin = fake_runtime(&fixture, "sleep 600");

    let started = std::time::Instant::now();
    let run = fixture.cli_with_path(&["run", "stop the container"], Some(&bin));
    let elapsed = started.elapsed();
    assert!(run.ok, "the session did not run: {}", run.all());

    let events = fixture.events();
    let call = events_of(&events, "tool_result")
        .into_iter()
        .find(|e| e["payload"]["tool"] == "Orchestrate")
        .unwrap_or_else(|| panic!("no Orchestrate tool_result at all: {events:#?}"));
    assert_eq!(
        call["payload"]["error"], "timeout",
        "the call did not end at a deadline at all: {call}"
    );
    assert!(
        elapsed < std::time::Duration::from_secs(60),
        "the operator's `container_action_timeout_secs = 2` was ignored - the \
         call took {elapsed:?}, which is the built-in default's timescale"
    );
    assert_fake_runtime_stopped(&fixture,||drop(bin));

}

#[test]
fn gate_a_container_a_session_ran_is_removed_when_the_session_ends() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Orchestrate", "{\"canary\":{\"expected_sec\":60},\"action\":\"run\",\"image\":\"alpine\"}"),
        Reply::text("It is running."),
    ]);
    let fixture = Fixture::new("containerends");
    fixture.write_config(&format!(
        "{}\n[[grants]]\ntool = \"Orchestrate\"\nscope = \"write:**\"\n",
        model_config(&provider)
    ));
    let calls = fixture.home().join("runtime-calls.log");
    let bin = fake_runtime(
        &fixture,
        &format!(
            "echo \"$@\" >> '{}'\ncase \"$1\" in run|ps) echo c0ffee ;; esac",
            calls.display()
        ),
    );

    let run = fixture.cli_stdin_with_path(&["run", "start a container"], "/end\n", &bin);
    assert!(run.ok, "the session did not run: {}", run.all());
    let logged = common::reads::absent_or_read(&calls);
    let session = fixture
        .events()
        .iter()
        .find_map(|e| e["session"].as_str().map(str::to_string))
        .expect("the session logged something");
    let label = format!("resolute.session={session}");
    assert!(
        logged.lines().any(|line| line.starts_with("create ") && line.contains(&label)),
        "the container was not labeled with its session: {logged}"
    );
    assert!(
        logged.lines().any(|line| line.starts_with("ps ") && line.contains(&label)),
        "the session's containers were not looked up when it ended: {logged}"
    );
    assert!(
        logged.lines().any(|line| line == "rm -f c0ffee"),
        "the session's container was left running: {logged}"
    );
}
