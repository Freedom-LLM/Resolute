mod common;
#[path = "common/enforcement.rs"]
mod enforcement;

use common::{BIN, FakeProvider, Fixture, Reply};
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn foreground_at_marker(text: &str, marker: &str) -> bool {
    let Some(at) = text.rfind(marker) else { return false; };
    let start = text[..at].rfind('\n').map_or(0, |line| line + 1);
    let sgr = regex::Regex::new(r"\x1b\[([0-9;]*)m").unwrap();
    let mut foreground = false;
    for sequence in sgr.captures_iter(&text[start..at]) {
        let mut parameters = sequence[1].split(';').map(|value| value.parse::<u16>().unwrap_or(0));
        while let Some(code) = parameters.next() {
            match code {
                0 | 39 => foreground = false,
                30..=37 | 90..=97 => foreground = true,
                38 | 48 | 58 => {
                    let valid = match parameters.next() {
                        Some(2) => (0..3).all(|_| parameters.next().is_some_and(|value| value <= 255)),
                        Some(5) => parameters.next().is_some_and(|value| value <= 255),
                        _ => false,
                    };
                    if code == 38 { foreground = valid; }
                }
                _ => {}
            }
        }
    }
    foreground
}

fn record(mut reader: impl Read + Send + 'static, bytes: Arc<Mutex<Vec<u8>>>) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut chunk = [0u8; 4096];
        loop {
            match reader.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    let mut held = bytes.lock().unwrap();
                    assert!(held.len() + n < 2 * 1024 * 1024, "the terminal exceeded the bounded capture");
                    held.extend_from_slice(&chunk[..n]);
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    })
}

fn remote_run(input_terminal: bool, output_terminal: bool) -> String {
    let fixture = Fixture::new(&format!("remote-tty-{input_terminal}-{output_terminal}"));
    let provider = FakeProvider::start_concurrent(vec![Reply::text(&format!("{}terminal-control-complete", "ordinary released words ".repeat(80)))], Duration::from_secs(6));
    fixture.write_config(&format!("[model]\nbackend=\"custom\"\nid=\"test/model\"\nbase_url=\"{}\"\napi_key=\"test-key\"\n", provider.base_url()));
    let _daemon = fixture.start_daemon();
    let (input_leader, input_follower) = common::terminal::a_terminal();
    let (output_leader, output_follower) = common::terminal::a_terminal();
    let mut command = Command::new(BIN);
    command.args(["run", "--no-setup", "wait for the result"])
        .current_dir(fixture.project()).env("RESOLUTE_HOME", fixture.home()).env("NO_COLOR", "1").env("TERM", "xterm")
        .stdin(if input_terminal { Stdio::from(input_follower) } else { Stdio::null() })
        .stdout(if output_terminal { Stdio::from(output_follower) } else { Stdio::piped() })
        .stderr(Stdio::piped());
    let mut child = common::processes::Owned::adopt(command.spawn().unwrap());
    drop(command);
    let output: Box<dyn Read + Send> = if output_terminal { Box::new(output_leader) } else { Box::new(child.take_stdout().unwrap()) };
    let errors = child.take_stderr().unwrap();
    let client = child;
    let bytes = Arc::new(Mutex::new(Vec::new()));
    let stderr = Arc::new(Mutex::new(Vec::new()));
    let output_reader = record(output, bytes.clone());
    let error_reader = record(errors, stderr.clone());
    let event_bytes = Arc::new(Mutex::new(Vec::new()));
    let event_watcher = if !input_terminal && !output_terminal {
        let deadline = Instant::now() + Duration::from_secs(25);
        while provider.requests().is_empty() {
            assert!(Instant::now() < deadline, "the model request never began");
            std::thread::sleep(Duration::from_millis(10));
        }
        let session = std::fs::read_dir(fixture.home().join("sessions")).unwrap()
            .filter_map(Result::ok).find(|entry| entry.file_name().to_string_lossy().starts_with("s_")).unwrap().file_name().to_string_lossy().into_owned();
        let mut wire = std::os::unix::net::UnixStream::connect(fixture.home().join("resolute.sock")).unwrap();
        writeln!(wire, "{}", serde_json::json!({"type":"session.attach","session_id":session,"view":"events","cols":80,"rows":24})).unwrap();
        let reader = record(wire.try_clone().unwrap(), event_bytes.clone());
        Some((wire, reader))
    } else { None };
    let deadline = Instant::now() + Duration::from_secs(35);
    let completed = loop {
        if String::from_utf8_lossy(&bytes.lock().unwrap()).contains("terminal-control-complete") { break true; }
        if Instant::now() >= deadline { break false; }
        std::thread::sleep(Duration::from_millis(20));
    };
    if let Some((wire, reader)) = event_watcher {
        let deadline = Instant::now() + Duration::from_secs(3);
        while !String::from_utf8_lossy(&event_bytes.lock().unwrap()).contains("text.delta") && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        wire.shutdown(std::net::Shutdown::Both).unwrap();
        reader.join().unwrap();
        assert!(String::from_utf8_lossy(&event_bytes.lock().unwrap()).contains("text.delta"), "the mixed Events client lost released model deltas: {}", String::from_utf8_lossy(&event_bytes.lock().unwrap()));
    }
    client.kill_hard();
    drop(input_leader);
    output_reader.join().unwrap();
    error_reader.join().unwrap();
    let shown = String::from_utf8_lossy(&bytes.lock().unwrap()).into_owned();
    let errors = String::from_utf8_lossy(&stderr.lock().unwrap()).into_owned();
    assert!(!provider.requests().is_empty(), "the stand-in model saw no request: {shown}\n{errors}");
    assert!(completed, "the real run never printed the stand-in completion: {shown}\n{errors}");
    shown
}

#[test]
fn a_remote_run_renders_terminal_frames_only_when_output_is_a_terminal() {
    if let Some(reason) = enforcement::scratch_short_of(8 * 1024 * 1024) {
        enforcement::stood_down("remote terminal rendering", Some(&reason), "cargo test --test remote_tty_gate -- --nocapture");
        return;
    }
    let began = Instant::now();
    let up = regex::Regex::new(r"\x1b\[[0-9]*A").unwrap();
    let mut wrong = Vec::new();
    for (input, output) in [(false, false), (true, false), (false, true), (true, true)] {
        let shown = remote_run(input, output);
        let frames = up.find_iter(&shown).count();
        let escapes = shown.matches("\x1b[").count();
        eprintln!("stdin_terminal={input} stdout_terminal={output} bytes={} cursor_up={frames} csi={escapes}", shown.len());
        if output {
            assert!(frames > 0, "the interactive control measured no animation: {shown}");
        } else if frames != 0 || escapes != 0 || shown.len() >= 8192 {
            wrong.push((input, output, shown.len(), frames, escapes));
        }
    }
    eprintln!("measured four real daemon/client stream combinations in {:?}", began.elapsed());
    assert!(wrong.is_empty(), "a nonterminal client received terminal animation/control sequences: {wrong:?}");
}

fn a_pipe_forwarded_to_the_input_terminal() -> String {
    let fixture = Fixture::new("remote-pipeline-terminal");
    let provider = FakeProvider::start_concurrent(vec![Reply::text("first row\n\nsecond row\n\nterminal-control-complete")], Duration::from_secs(6));
    fixture.write_config(&format!("[model]\nbackend=\"custom\"\nid=\"test/model\"\nbase_url=\"{}\"\napi_key=\"test-key\"\n", provider.base_url()));
    let _daemon = fixture.start_daemon();
    let (leader, follower) = common::terminal::a_terminal();
    let probe = follower.try_clone().unwrap();
    let mut command = Command::new(BIN);
    command.args(["run", "--no-setup", "wait for the result"])
        .current_dir(fixture.project()).env("RESOLUTE_HOME", fixture.home()).env("NO_COLOR", "1").env("TERM", "xterm")
        .stdin(Stdio::from(follower.try_clone().unwrap())).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = common::processes::Owned::adopt(command.spawn().unwrap());
    drop(command);
    let output = child.take_stdout().unwrap();
    let errors = child.take_stderr().unwrap();
    let client = child;
    let mut forwarding = Command::new("cat");
    forwarding.stdin(Stdio::from(output)).stdout(Stdio::from(follower)).stderr(Stdio::null());
    let forwarder = common::processes::Owned::adopt(forwarding.spawn().unwrap());
    drop(forwarding);
    let bytes = Arc::new(Mutex::new(Vec::new()));
    let stderr = Arc::new(Mutex::new(Vec::new()));
    let output_reader = record(leader, bytes.clone());
    let error_reader = record(errors, stderr.clone());
    let deadline = Instant::now() + Duration::from_secs(25);
    while provider.requests().is_empty() {
        assert!(Instant::now() < deadline, "the pipeline model request never began");
        std::thread::sleep(Duration::from_millis(10));
    }
    let mode = Command::new("stty").arg("-a").stdin(Stdio::from(probe)).output().unwrap();
    assert!(mode.status.success(), "the terminal mode was not measured: {:?}", mode.stderr);
    eprintln!("same-terminal pipeline output_processing_disabled={}", String::from_utf8_lossy(&mode.stdout).split_whitespace().any(|word| word == "-opost"));
    let deadline = Instant::now() + Duration::from_secs(35);
    let complete = loop {
        if String::from_utf8_lossy(&bytes.lock().unwrap()).contains("terminal-control-complete") { break true; }
        if Instant::now() >= deadline { break false; }
        std::thread::sleep(Duration::from_millis(20));
    };
    client.kill_hard();
    forwarder.kill_hard();
    output_reader.join().unwrap();
    error_reader.join().unwrap();
    let shown = String::from_utf8_lossy(&bytes.lock().unwrap()).into_owned();
    let errors = String::from_utf8_lossy(&stderr.lock().unwrap()).into_owned();
    assert!(complete, "the piped run did not complete: {shown}\n{errors}");
    shown
}

#[test]
fn a_pipe_returning_to_its_input_terminal_keeps_each_line_at_the_margin() {
    if let Some(reason) = enforcement::scratch_short_of(8 * 1024 * 1024) {
        enforcement::stood_down("piped output to its input terminal", Some(&reason), "cargo test --test remote_tty_gate -- --nocapture");
        return;
    }
    let began = Instant::now();
    let shown = a_pipe_forwarded_to_the_input_terminal();
    let bytes = shown.as_bytes();
    let lines = bytes.iter().filter(|byte| **byte == b'\n').count();
    let bare: Vec<_> = bytes.iter().enumerate().filter_map(|(at, byte)| (*byte == b'\n' && (at == 0 || bytes[at - 1] != b'\r')).then_some(at)).collect();
    eprintln!("same-terminal pipeline bytes={} lines={lines} bare_lf={} measured_in={:?}", bytes.len(), bare.len(), began.elapsed());
    assert!(lines >= 3, "the pipeline measured no multiline output: {shown}");
    assert!(bytes.len() < 8192 && !shown.contains("\x1b["), "terminal frames returned through the pipe: {shown}");
    assert!(bare.is_empty(), "piped output reached the raw input terminal without carriage returns at {bare:?}: {shown}");
}

#[test]
fn a_terminal_keeps_color_and_input_beside_a_live_plain_watcher() {
    if let Some(reason) = enforcement::scratch_short_of(8 * 1024 * 1024) {
        enforcement::stood_down("mixed terminal and pipe", Some(&reason), "cargo test --test remote_tty_gate -- --nocapture");
        return;
    }
    let fixture = Fixture::new("mixed-terminal");
    let provider = FakeProvider::start_routed(
        vec![Reply::text("# initial-color-control\n\ninitial-response-complete")],
        "followup-question",
        vec![Reply::text("**followup-response-complete**\n\n# followup-color-control\n\nsecond response line")],
    );
    fixture.write_config(&format!("[model]\nbackend=\"custom\"\nid=\"test/model\"\nbase_url=\"{}\"\napi_key=\"test-key\"\n", provider.base_url()));
    let _daemon = fixture.start_daemon();
    let (leader, follower) = common::terminal::a_terminal();
    let probe = follower.try_clone().unwrap();
    let mut keys = leader.try_clone().unwrap();
    let mut command = Command::new(BIN);
    command.args(["run", "--no-setup", "initial-question"])
        .current_dir(fixture.project()).env("RESOLUTE_HOME", fixture.home()).env_remove("NO_COLOR").env("TERM", "xterm")
        .stdin(Stdio::from(follower.try_clone().unwrap())).stdout(Stdio::from(follower.try_clone().unwrap())).stderr(Stdio::from(follower));
    let terminal_client = common::processes::Owned::adopt(command.spawn().unwrap());
    drop(command);
    let mut terminal = common::terminal::Screen::on(leader);
    assert!(terminal.wait_for("initial-response-complete", Duration::from_secs(25)), "the terminal control did not complete: {}", terminal.said);
    assert!(foreground_at_marker(&terminal.said, "initial-color-control"), "the initial heading color control was absent: {}", terminal.said);
    let session = std::fs::read_dir(fixture.home().join("sessions")).unwrap()
        .filter_map(Result::ok).find(|entry| entry.file_name().to_string_lossy().starts_with("s_")).unwrap().file_name().to_string_lossy().into_owned();
    let mut watcher = common::processes::Owned::adopt(Command::new(BIN).args(["attach", &session]).current_dir(fixture.project())
        .env("RESOLUTE_HOME", fixture.home()).env_remove("NO_COLOR").env("TERM", "xterm")
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap());
    let watcher_input = watcher.take_stdin().unwrap();
    let pipe_bytes = Arc::new(Mutex::new(Vec::new()));
    let pipe_errors = Arc::new(Mutex::new(Vec::new()));
    let pipe_reader = record(watcher.take_stdout().unwrap(), pipe_bytes.clone());
    let error_reader = record(watcher.take_stderr().unwrap(), pipe_errors.clone());

    let deadline = Instant::now() + Duration::from_secs(10);
    while !String::from_utf8_lossy(&pipe_bytes.lock().unwrap()).contains("initial-response-complete") {
        assert!(Instant::now() < deadline, "the live pipe never attached");
        std::thread::sleep(Duration::from_millis(20));
    }
    let terminal_from = terminal.said.len();
    let pipe_from = pipe_bytes.lock().unwrap().len();
    let mode = Command::new("stty").arg("-a").stdin(Stdio::from(probe)).output().unwrap();
    assert!(mode.status.success(), "the terminal input mode was not measured");
    assert!(String::from_utf8_lossy(&mode.stdout).split_whitespace().any(|word| word == "-echo"), "local echo was enabled and could fake the client echo");
    keys.write_all(b"followup-question").unwrap();
    let echoed = terminal.wait_for("followup-question", Duration::from_secs(5));
    keys.write_all(b"\n").unwrap();
    let complete = terminal.wait_for("second response line", Duration::from_secs(25));
    let field = terminal.wait_for("> ", Duration::from_secs(5));
    let deadline = Instant::now() + Duration::from_secs(10);
    while !String::from_utf8_lossy(&pipe_bytes.lock().unwrap()).contains("second response line") && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    terminal_client.kill_hard();
    watcher.kill_hard();
    drop(watcher_input);
    pipe_reader.join().unwrap();
    error_reader.join().unwrap();
    assert!(complete, "the terminal lost its followup answer: {}", terminal.said);
    let terminal_shown = &terminal.said[terminal_from..];
    let pipe = pipe_bytes.lock().unwrap();
    let pipe_shown = String::from_utf8_lossy(&pipe[pipe_from..]);
    let color = regex::Regex::new(r"\x1b\[38;2;[0-9;]+m").unwrap();
    assert!(field && echoed && terminal_shown.contains("followup-question"), "the terminal lost its field or typed echo: {terminal_shown}");
    assert!(foreground_at_marker("\x1b[38;2;1;2;3mcolored-marker", "colored-marker"));
    assert!(!foreground_at_marker("\x1b[38;2;1;2;3mearlier echo\nplain-marker", "plain-marker"));
    assert!(!foreground_at_marker("\x1b[38;2;1;2;3m\x1b[0mplain-marker", "plain-marker"));
    assert!(!foreground_at_marker("\x1b[38;2;1;2;3m\x1b[39mplain-marker", "plain-marker"));
    assert!(!foreground_at_marker(terminal_shown, "followup-response-complete"), "the plain paragraph control unexpectedly acquired color: {terminal_shown}");
    assert!(foreground_at_marker(terminal_shown, "followup-color-control"), "the final response heading lost foreground color beside the live watcher: {terminal_shown}");
    assert!(pipe_shown.contains("followup-response-complete") && pipe_shown.contains("second response line"), "the watcher lost the followup answer: {pipe_shown}");
    assert!(!pipe_shown.contains("Mode none") && pipe_shown.matches("followup-response-complete").count() == 1 && pipe_shown.matches("followup-question").count() == 1, "the watcher received redraws or repeated response: {pipe_shown}");
    assert!(!pipe_shown.contains('\x1b'), "the watcher received terminal controls: {pipe_shown}");
    let bare = regex::Regex::new(r"(?m)[^\r]\n").unwrap();
    assert!(!bare.is_match(terminal_shown), "the terminal received bare newlines: {terminal_shown:?}");
    assert!(provider.requests().iter().any(|request| request.to_string().contains("followup-question")), "the terminal input never reached the provider");
    eprintln!("mixed terminal-first cell: terminal_followup_bytes={} color_sequences={} pipe_followup_bytes={} pipe_escapes=0 response_foreground=true live_echo=true", terminal_shown.len(), color.find_iter(terminal_shown).count(), pipe_shown.len());
}

#[test]
fn piped_task_input_keeps_terminal_output_colored_and_animated() {
    if let Some(reason) = enforcement::scratch_short_of(8 * 1024 * 1024) {
        enforcement::stood_down("piped input terminal output", Some(&reason), "cargo test --test remote_tty_gate -- --nocapture");
        return;
    }
    let fixture = Fixture::new("piped-task-terminal");
    let provider = FakeProvider::start_concurrent(vec![Reply::text("piped-task-response-complete")], Duration::from_secs(3));
    fixture.write_config(&format!("[model]\nbackend=\"custom\"\nid=\"test/model\"\nbase_url=\"{}\"\napi_key=\"test-key\"\n", provider.base_url()));
    let _daemon = fixture.start_daemon();
    let (leader, follower) = common::terminal::a_terminal();
    let mut command = Command::new(BIN);
    command.args(["run", "--no-setup"]).current_dir(fixture.project()).env("RESOLUTE_HOME", fixture.home())
        .env_remove("NO_COLOR").env("TERM", "xterm").stdin(Stdio::piped())
        .stdout(Stdio::from(follower.try_clone().unwrap())).stderr(Stdio::from(follower));
    let mut child = common::processes::Owned::adopt(command.spawn().unwrap());
    drop(command);
    let mut input = child.take_stdin().unwrap();
    writeln!(input, "piped-task-question").unwrap();
    drop(input);

    let mut terminal = common::terminal::Screen::on(leader);
    let complete = terminal.wait_for("piped-task-response-complete", Duration::from_secs(25));
    child.kill_hard();
    assert!(complete, "piped task input did not complete on terminal output: {}", terminal.said);
    assert!(terminal.said.contains("\x1b[38;2;"), "piped input disabled terminal color: {}", terminal.said);
    let up = regex::Regex::new(r"\x1b\[[0-9]*A").unwrap();
    assert!(up.is_match(&terminal.said), "piped input disabled terminal animation: {}", terminal.said);
    assert!(provider.requests().iter().any(|request| request.to_string().contains("piped-task-question")), "the input task did not reach the provider");
    eprintln!("piped input terminal output: bytes={} colors={} cursor_up={}", terminal.said.len(), terminal.said.matches("\x1b[38;2;").count(), up.find_iter(&terminal.said).count());
}

fn joined_terminal_has_its_field(kind: &str) -> (bool, bool, bool) {
    let fixture = Fixture::new(&format!("terminal-join-{kind}"));
    let provider = FakeProvider::start(vec![Reply::text("join-initial-complete")]);
    fixture.write_config(&format!("[model]\nbackend=\"custom\"\nid=\"test/model\"\nbase_url=\"{}\"\napi_key=\"test-key\"\n", provider.base_url()));
    let _daemon = fixture.start_daemon();
    let mut original = None;
    let mut held_input = None;
    let mut original_screen = None;
    let mut pipe_capture = None;
    if kind == "detached" {
        let run = fixture.cli(&["run", "--detach", "--no-setup", "initial question"]);
        assert!(run.stdout.contains("s_"), "detached start prerequisite: {}{}", run.stdout, run.stderr);
    } else if kind == "pipe-first" {
        let mut child = common::processes::Owned::adopt(Command::new(BIN).args(["run", "--no-setup", "initial question"]).current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home()).env_remove("NO_COLOR").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap());
        held_input = child.take_stdin();
        let bytes = Arc::new(Mutex::new(Vec::new()));
        let reader = record(child.take_stdout().unwrap(), bytes.clone());
        pipe_capture = Some((bytes, reader));
        original = Some(child);
    } else {
        let (leader, follower) = common::terminal::a_terminal();
        let mut command = Command::new(BIN);
        command.args(["run", "--no-setup", "initial question"]).current_dir(fixture.project()).env("RESOLUTE_HOME", fixture.home()).env_remove("NO_COLOR").env("TERM", "xterm")
            .stdin(Stdio::from(follower.try_clone().unwrap())).stdout(Stdio::from(follower.try_clone().unwrap())).stderr(Stdio::from(follower));
        original = Some(common::processes::Owned::adopt(command.spawn().unwrap()));
        drop(command);
        let mut screen = common::terminal::Screen::on(leader);
        assert!(screen.wait_for("join-initial-complete", Duration::from_secs(25)), "initial terminal answer missing: {}", screen.said);
        assert!(screen.wait_for("> ", Duration::from_secs(5)), "initial terminal field missing: {}", screen.said);
        assert!(screen.said.contains("\x1b[?2004h"), "initial paste positive control missing");
        original_screen = Some(screen);
    }
    let deadline = Instant::now() + Duration::from_secs(25);
    let session = loop {
        let entry = std::fs::read_dir(fixture.home().join("sessions")).unwrap().filter_map(Result::ok)
            .find(|entry| entry.file_name().to_string_lossy().starts_with("s_"));
        if let Some(entry) = entry {
            let log = common::reads::absent_or_read(&entry.path().join("events.jsonl"));
            if log.contains("join-initial-complete") && log.contains("\"to_state\":\"waiting_user_input\"") {
                break entry.file_name().to_string_lossy().into_owned();
            }
        }
        assert!(Instant::now() < deadline, "session never reached idle after initial answer");
        std::thread::sleep(Duration::from_millis(20));
    };
    if kind == "reattach" {
        let out = fixture.cli(&["detach", &session]);
        assert!(!out.stderr.contains("Error"), "detach prerequisite: {}{}", out.stdout, out.stderr);
        assert!(original_screen.as_mut().unwrap().wait_for("\x1b[?2004l", Duration::from_secs(5)), "leaving terminal did not disable paste");
        original.take().unwrap().kill_hard();
    }
    let (leader, follower) = common::terminal::a_terminal();
    let mut command = Command::new(BIN);
    command.args(["attach", &session]).current_dir(fixture.project()).env("RESOLUTE_HOME", fixture.home()).env_remove("NO_COLOR").env("TERM", "xterm")
        .stdin(Stdio::from(follower.try_clone().unwrap())).stdout(Stdio::from(follower.try_clone().unwrap())).stderr(Stdio::from(follower));
    let joined = common::processes::Owned::adopt(command.spawn().unwrap());
    drop(command);
    let mut shown = common::terminal::Screen::on(leader);
    assert!(shown.wait_for("join-initial-complete", Duration::from_secs(10)), "join replay missing: {}", shown.said);
    let field = shown.wait_for("> ", Duration::from_secs(3));
    let paste = shown.said.contains("\x1b[?2004h");
    let controls = regex::Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]").unwrap();
    let status = controls.replace_all(&shown.said, "").contains("Mode none");
    joined.kill_hard();
    if let Some(client) = original { client.kill_hard(); }
    drop(held_input);
    if let Some((bytes, reader)) = pipe_capture {
        reader.join().unwrap();
        assert!(!bytes.lock().unwrap().contains(&0x1b), "terminal join leaked controls to the original pipe");
    }
    eprintln!("terminal join {kind}: paste={paste} field={field} status={status}");
    (paste, field, status)
}

#[test]
fn terminal_join_and_reattach_restore_paste_field_and_status() {
    if let Some(reason) = enforcement::scratch_short_of(8 * 1024 * 1024) {
        enforcement::stood_down("terminal attach repair", Some(&reason), "cargo test --test remote_tty_gate -- --nocapture");
        return;
    }
    let mut failed = Vec::new();
    for kind in ["pipe-first", "second-terminal", "reattach", "detached"] {
        let measured = joined_terminal_has_its_field(kind);
        if measured != (true, true, true) { failed.push((kind, measured)); }
    }
    assert!(failed.is_empty(), "joining terminal lost paste, field or status: {failed:?}");
}

#[test]
fn permission_questions_are_plain_in_pipes_and_colored_on_a_terminal() {
    if let Some(reason) = enforcement::scratch_short_of(8 * 1024 * 1024) {
        enforcement::stood_down("permission pipe repair", Some(&reason), "cargo test --test remote_tty_gate -- --nocapture");
        return;
    }
    for terminal_output in [true, false] {
        let fixture = Fixture::new(&format!("question-plain-{terminal_output}"));
        let provider = FakeProvider::start(vec![Reply::tool("Write", &serde_json::json!({"path":"granted.txt","content":"written"}).to_string()), Reply::text("permission-response-complete")]);
        fixture.write_config(&format!("[model]\nbackend=\"custom\"\nid=\"test/model\"\nbase_url=\"{}\"\napi_key=\"test-key\"\n", provider.base_url()));
        let _daemon = fixture.start_daemon();
        let (leader, follower) = common::terminal::a_terminal();
        let mut command = Command::new(BIN);
        command.args(["run", "--no-setup", common::ANSWERS_ON_STDIN, "write the file"]).current_dir(fixture.project()).env("RESOLUTE_HOME", fixture.home()).env_remove("NO_COLOR").env("TERM", "xterm");
        if terminal_output {
            command.stdin(Stdio::from(follower.try_clone().unwrap())).stdout(Stdio::from(follower.try_clone().unwrap())).stderr(Stdio::from(follower));
            let client = common::processes::Owned::adopt(command.spawn().unwrap());
            drop(command);
            let mut screen = common::terminal::Screen::on(leader);
            let asked = screen.wait_for("PERMISSION REQUIRED", Duration::from_secs(25));
            client.kill_hard();
            assert!(asked, "terminal permission prerequisite missing: {}", screen.said);
            assert!(foreground_at_marker(&screen.said, "PERMISSION REQUIRED"), "terminal permission heading color control missing: {}", screen.said);
        } else {
            let client = common::processes::Owned::adopt(command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap());
            let out = client.typed_output("y\n").unwrap();
            let shown = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            assert!(shown.contains("PERMISSION REQUIRED") && fixture.project().join("granted.txt").exists(), "piped permission/answer prerequisite missing: {shown}");
            assert!(!shown.contains('\x1b'), "piped permission question contained terminal escapes: {shown}");
        }
    }
}

#[test]
fn a_terminal_run_draws_its_initial_field_once_after_its_attach() {
    use std::io::{BufRead, BufReader};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::sync::Condvar;
    if let Some(reason) = enforcement::scratch_short_of(8 * 1024 * 1024) {
        enforcement::stood_down("terminal startup attach", Some(&reason), "cargo test --test remote_tty_gate -- --nocapture");
        return;
    }
    let began = Instant::now();
    let fixture = Fixture::new("terminal-start-attach-once");
    let provider = FakeProvider::start(vec![]);
    fixture.write_config(&format!("[model]\nbackend=\"custom\"\nid=\"test/model\"\nbase_url=\"{}\"\napi_key=\"test-key\"\n", provider.base_url()));
    let _daemon = fixture.start_daemon();
    let socket = fixture.home().join("resolute.sock");
    let upstream = fixture.home().join("measured.sock");
    std::fs::rename(&socket, &upstream).unwrap();
    let listener = UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    let ready = Arc::new((Mutex::new(false), Condvar::new()));
    let relay_ready = ready.clone();
    let relay = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(25);
        let (client, mut from_client, first_line) = loop {
            match listener.accept() {
                Ok((client, _)) => {
                    client.set_read_timeout(Some(deadline.checked_duration_since(Instant::now()).expect("the overall relay accept deadline expired"))).unwrap();
                    let mut reader = BufReader::new(client.try_clone().unwrap());
                    let mut first = String::new();
                    let read = (&mut reader).take(16 * 1024).read_line(&mut first).unwrap();
                    if read > 0 {
                        assert!(first.ends_with('\n') && first.len() < 16 * 1024, "the first relay frame exceeded its bounded input");
                        break (client, reader, first);
                    }
                    assert!(Instant::now() < deadline, "only empty liveness probes reached the relay");
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < deadline, "the CLI never connected to the bounded relay");
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("the startup relay refused its client: {error}"),
            }
        };
        let daemon = UnixStream::connect(upstream).unwrap();
        client.set_read_timeout(Some(Duration::from_secs(25))).unwrap();
        daemon.set_read_timeout(Some(Duration::from_secs(25))).unwrap();
        let mut to_daemon = daemon.try_clone().unwrap();
        let forwarding = std::thread::spawn(move || {
            let mut starts = 0;
            let mut attaches = 0;
            let mut first = Some(first_line);
            loop {
                let line = if let Some(line) = first.take() { line } else {
                    let mut line = String::new();
                    if !matches!(from_client.read_line(&mut line), Ok(n) if n > 0) { break; }
                    line
                };
                let frame: serde_json::Value = serde_json::from_str(&line).unwrap();
                if frame["type"] == "session.start" { starts += 1; }
                if frame["type"] == "session.attach" {
                    attaches += 1;
                    let (lock, wake) = &*relay_ready;
                    let (header, timeout) = wake.wait_timeout_while(lock.lock().unwrap(), Duration::from_secs(20), |ready| !*ready).unwrap();
                    assert!(*header && !timeout.timed_out(), "the live initial header never became complete");
                    to_daemon.write_all(line.as_bytes()).unwrap();
                    to_daemon.write_all(b"{\"type\":\"version\"}\n").unwrap();
                } else {
                    to_daemon.write_all(line.as_bytes()).unwrap();
                }
            }
            (starts, attaches)
        });
        let mut from_daemon = BufReader::new(daemon);
        let mut to_client = client;
        let mut output = String::new();
        let mut attached = false;
        let mut attached_session = String::new();
        let mut completed = false;
        let escape = regex::Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]").unwrap();
        loop {
            let mut line = String::new();
            if !matches!(from_daemon.read_line(&mut line), Ok(n) if n > 0) { break; }
            let frame: serde_json::Value = serde_json::from_str(&line).unwrap();
            if frame["type"] == "output" {
                let hex = frame["bytes"].as_str().unwrap();
                let bytes: Vec<u8> = hex.as_bytes().as_chunks::<2>().0.iter().map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap()).collect();
                assert!(output.len() + bytes.len() < 2 * 1024 * 1024, "startup relay exceeded bounded capture");
                output.push_str(&String::from_utf8_lossy(&bytes));
                let plain = escape.replace_all(&output, "").into_owned();
                if output.contains("\x1b[?2004h") && plain.contains("Mode none") && plain.contains("> ") {
                    let (lock, wake) = &*ready;
                    *lock.lock().unwrap() = true;
                    wake.notify_all();
                }
            }
            if frame["type"] == "attached" {
                attached = true;
                attached_session = frame["session_id"].as_str().unwrap().to_string();
            }
            if attached && frame["type"] == "reply" && frame["data"]["version"].is_string() {
                let marker = "startup-attach-complete".as_bytes().iter().map(|byte| format!("{byte:02x}")).collect::<String>();
                writeln!(to_client, "{}", serde_json::json!({"type":"output","session_id": attached_session, "bytes": marker})).unwrap();
                completed = true;
                break;
            }
            to_client.write_all(line.as_bytes()).unwrap();
        }
        to_client.shutdown(std::net::Shutdown::Both).unwrap();
        let counts = forwarding.join().unwrap();
        (counts, attached, completed)
    });
    let (leader, follower) = common::terminal::a_terminal();
    let mut command = Command::new(BIN);
    command.args(["run", "--no-setup"]).current_dir(fixture.project()).env("RESOLUTE_HOME", fixture.home()).env_remove("NO_COLOR").env("TERM", "xterm")
        .stdin(Stdio::from(follower.try_clone().unwrap())).stdout(Stdio::from(follower.try_clone().unwrap())).stderr(Stdio::from(follower));
    let client = common::processes::Owned::adopt(command.spawn().unwrap());
    drop(command);
    let mut shown = common::terminal::Screen::on(leader);
    let barrier = shown.wait_for("startup-attach-complete", Duration::from_secs(25));
    client.kill_hard();
    let (counts, attached, completed) = relay.join().unwrap();
    assert!(barrier && attached && completed, "post-attach terminal barrier was not reached: {}", shown.said);
    assert_eq!(counts, (1, 1), "the same connection must start then attach exactly once");
    assert!(provider.requests().is_empty(), "startup must not invoke a model");
    let paste = shown.said.matches("\x1b[?2004h").count();
    let plain = regex::Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]").unwrap().replace_all(&shown.said, "").into_owned();
    let bars = plain.matches("Mode none").count();
    eprintln!("startup attach barrier measured: starts={} attaches={} paste={paste} status={bars} bytes={} elapsed={:?}", counts.0, counts.1, shown.said.len(), began.elapsed());
    assert_eq!((paste, bars), (1, 1), "the same terminal received a duplicated startup preamble: {}", shown.said);
}
