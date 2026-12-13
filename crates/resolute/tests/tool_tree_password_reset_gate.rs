mod common;

use common::Fixture;
use std::process::Command;

const PROBE: &str = r#"
import os, pty, subprocess, select, sys, time
master, slave = pty.openpty()
env = dict(os.environ)
env.pop('RESOLUTE_TOOL_OWNER', None)
program = os.environ['RESET_PROBE_BINARY'] if sys.argv[1] == 'from-environment' else sys.argv[1]
p = subprocess.Popen([program, 'setup', 'credentials'], stdin=slave, stdout=slave, stderr=slave, env=env)
os.close(slave)
output = b''
answers = sys.argv[2:]
index = 0
deadline = time.monotonic() + 15
while time.monotonic() < deadline:
    if select.select([master], [], [], .05)[0]:
        try: data = os.read(master, 65536)
        except OSError: break
        if not data: break
        output += data
        prompts = [b'Current user password: ', b'User password: ', b'Repeat password: ']
        if index < len(answers) and prompts[min(index, 2)] in output:
            os.write(master, (answers[index] + '\n').encode())
            index += 1
            output = output.replace(prompts[min(index-1, 2)], b'answered', 1)
    if p.poll() is not None: break
if p.poll() is None: p.kill()
p.wait()
print(output.decode(errors='replace'))
print('child_status=' + str(p.returncode))
"#;

fn attempt(f: &Fixture, tool: bool, answers: &[&str]) -> String {
    let script = PROBE;
    let mut command = Command::new("/usr/bin/python3");
    command.args(["-c",script,common::BIN]).args(answers).env("RESOLUTE_HOME",f.home()).current_dir(f.project());
    if tool { command.env("RESOLUTE_TOOL_OWNER","measured-tool-tree"); } else { command.env_remove("RESOLUTE_TOOL_OWNER"); }
    let output = command.output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn a_tool_that_drops_its_marker_and_creates_a_terminal_cannot_reset_the_password() {
    let f = Fixture::new("structural-password-reset");
    resolute::daemon::credentials::set_the_password(&f.home(), "original horse battery").unwrap();
    let path = f.home().join("admin_password.json");
    let before = std::fs::read(&path).unwrap();
    let said = attempt(&f, true, &["replacement horse battery", "replacement horse battery"]);
    assert!(said.contains("tool tree") && said.contains("operator"), "{said}");
    assert_eq!(std::fs::read(&path).unwrap(),before);
    assert!(!f.home().join("user_password_sign_in.json").exists());
    let said = attempt(&f, false, &["wrong current password"]);
    assert!(said.contains(&resolute::daemon::credentials::reset_command_naming(std::path::Path::new(common::BIN).canonicalize().ok().as_deref(), Some(f.home().as_os_str()))) && said.contains("child_status=1"), "{said}");
    assert_eq!(std::fs::read(&path).unwrap(),before);
    let said = attempt(&f, false, &["original horse battery", "replacement horse battery", "replacement horse battery"]);
    assert!(said.contains("User password set"), "{said}");
    assert_ne!(std::fs::read(&path).unwrap(),before);
    assert!(resolute::daemon::credentials::check_sign_in_password(&f.home(),"replacement horse battery","test").is_ok());
}

fn request(f: &Fixture, value: serde_json::Value) -> serde_json::Value {
    use std::io::{BufRead, Write};
    let mut stream = std::os::unix::net::UnixStream::connect(f.home().join("resolute.sock")).unwrap();
    stream.set_read_timeout(Some(std::time::Duration::from_secs(20))).unwrap();
    writeln!(stream,"{value}").unwrap();
    let mut reader = std::io::BufReader::new(stream);
    loop {
        let mut line = String::new(); assert!(reader.read_line(&mut line).unwrap()>0);
        let frame: serde_json::Value = serde_json::from_str(&line).unwrap();
        if matches!(frame["type"].as_str(),Some("reply" | "error")) { return frame; }
    }
}

#[test]
fn a_registered_daemon_tool_still_cannot_reset_after_clearing_the_variable_and_creating_a_pty() {
    use common::{FakeProvider, Reply};
    use serde_json::json;
    use std::io::Write;
    let f = Fixture::new("daemon-structural-reset");
    resolute::daemon::credentials::set_the_password(&f.home(),"original horse battery").unwrap();
    let path = f.home().join("admin_password.json");
    let before = std::fs::read(&path).unwrap();
    std::fs::write(f.project().join("probe.py"),PROBE).unwrap();
    let command = format!("RESET_PROBE_BINARY='{}' env -u RESOLUTE_TOOL_OWNER /usr/bin/python3 probe.py from-environment 'replacement horse battery' 'replacement horse battery'", common::BIN.replace('\'', "'\\''"));
    let provider = FakeProvider::start(vec![Reply::tool("Bash",&json!({"command":command}).to_string()),Reply::text("Measured tool refusal.")]);
    f.write_config(&format!("sandbox = false\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n[daemon]\nshutdown_grace_secs = 1\n",provider.base_url()));
    let _daemon = f.start_daemon();
    let started = request(&f,json!({"type":"session.start","project_path":f.project(),"model":"test/model","detach":true}));
    let id = started["data"]["session_id"].as_str().unwrap();
    let on = request(&f,json!({"type":"rebel.on","session_id":id,"typed":"REBEL"}));
    assert!(on["data"]["confirmation"].is_string(),"{on}");
    let mut stream = std::os::unix::net::UnixStream::connect(f.home().join("resolute.sock")).unwrap();
    writeln!(stream,"{}",json!({"type":"session.attach","session_id":id,"view":"events"})).unwrap();
    writeln!(stream,"{}",json!({"type":"input","session_id":id,"text":"run the local password reset probe"})).unwrap();
    let by = std::time::Instant::now()+std::time::Duration::from_secs(30);
    let mut approved = false;
    loop {
        let events = f.events();
        if !approved {
            let status = request(&f, json!({"type":"status", "session_id":id}));
            if let Some(call_id) = status["data"]["pending_call_id"].as_str() {
                let answer = request(&f, json!({"type":"perm.decide", "session_id":id, "call_id":call_id, "answer":"once"}));
                assert_eq!(answer["type"], "reply", "{answer}");
                approved = true;
            }
        }
        if let Some(result) = events.iter().find(|event| event["type"]=="tool_result") {
            assert!(result.to_string().contains("tool tree"),"{result}");
            break;
        }
        assert!(std::time::Instant::now()<by,"the registered tool did not return: {events:?}");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(approved, "the unconfined interpreter probe was not approved by the operator");
    assert_eq!(std::fs::read(&path).unwrap(),before);
}
