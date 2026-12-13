#[path = "common/enforcement.rs"]
mod enforcement;

mod common;

use std::io::{BufRead, BufReader, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::{FakeProvider, Fixture, Reply};

const DOOR_PORT: u16 = resolute::sandbox::netns::DOOR_PORT;

fn namespaces_available() -> bool {
    if resolute::sandbox::netns::network_isolation_available() && resolute::sandbox::spawn::Sandbox::available() {
        return true;
    }
    enforcement::stood_down(
        "the enforcing half of the egress bridge",
        resolute::sandbox::spawn::unavailable_reason(),
        "crates/resolute/ops/verify-egress-bridge-in-container.sh",
    );
    false
}

struct Origin {
    port: u16,
    reached: Arc<AtomicUsize>,
}

fn origin(body: &'static str) -> Origin {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind origin");
    let port = listener.local_addr().expect("origin addr").port();
    let reached = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&reached);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            counter.fetch_add(1, Ordering::SeqCst);
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut line = String::new();
            let _ = reader.read_line(&mut line);
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.flush();
        }
    });
    Origin { port, reached }
}

fn model_config(provider: &FakeProvider, allowlist: &[String]) -> String {
    let entries = allowlist
        .iter()
        .map(|entry| format!("\"{entry}\""))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n[network]\negress_allowlist = [{entries}]\n",
        provider.base_url()
    )
}

fn direct_then_door(port: u16) -> String {
    let script = format!(
        r#"
import socket
d = "DIRECT"; r = "RE" + "FUSED"; k = "RE" + "ACHED"
try:
    s = socket.create_connection(("127.0.0.1", {port}), 3)
    print(d + "-" + k + "-ORIGIN")
    s.close()
except Exception:
    print(d + "-" + r)
try:
    s = socket.create_connection(("127.0.0.1", {door}), 3)
    s.sendall(b"GET http://127.0.0.1:{port}/ HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
    chunks = []
    while True:
        piece = s.recv(65535)
        if not piece:
            break
        chunks.append(piece)
    print(b"".join(chunks).decode("utf-8", "replace"))
    s.close()
except Exception as problem:
    print("DOOR-UN" + "REACHABLE", problem)
"#,
        port = port,
        door = DOOR_PORT
    );
    format!("python3 -c '{script}'")
}

fn tool_output(fixture: &Fixture) -> String {
    let mut all = String::new();
    let sessions = fixture.home().join("sessions");
    for entry in common::reads::absent_or_list(&sessions) {
        let body = common::reads::absent_or_read(&entry.path().join("events.jsonl"));
        for line in body.lines() {
            let Ok(event) = serde_json::from_str::<serde_json::Value>(line) else {
                continue;
            };
            if event.get("type").and_then(|t| t.as_str()) == Some("tool_result") {
                all.push_str(&event["payload"].to_string());
                all.push('\n');
            }
        }
    }
    all
}

fn assert_the_tool_ran(output: &str) {
    assert!(
        output.contains("\"success\":true"),
        "no tool call succeeded, so nothing below this line would be evidence \
         of anything. What the product said:\n{output}"
    );
    assert!(
        !output.contains("\"success\":false"),
        "a tool call was refused or failed. Every assertion below would then \
         hold for a reason that has nothing to do with the network. What the \
         product said:\n{output}"
    );
}

fn bash_turn(command: &str) -> Vec<Reply> {
    vec![
        Reply::tool(
            "Bash",
            &serde_json::json!({ "command": command }).to_string(),
        ),
        Reply::text("Done."),
    ]
}

#[test]
fn gate_a_tool_has_no_direct_route_and_the_door_is_the_only_way_out() {
    if !namespaces_available() {
        return;
    }
    let origin = origin("REACHED-THE-ORIGIN");
    let provider = FakeProvider::start(bash_turn(&direct_then_door(origin.port)));
    let fixture = Fixture::new("egress-namespace-allowed");
    fixture.write_config(&model_config(
        &provider,
        &[format!("127.0.0.1:{}", origin.port)],
    ));

    fixture.cli_stdin(&["run", "fetch the page"], "y\n");
    let log = tool_output(&fixture);
    assert_the_tool_ran(&log);

    assert!(
        log.contains("DIRECT-REFUSED"),
        "a tool reached a TCP address directly, so the door is advice rather \
         than enforcement. The network layer is what must prevent this.\n{log}"
    );
    assert!(
        !log.contains("DIRECT-REACHED-ORIGIN"),
        "the direct route succeeded.\n{log}"
    );
    assert!(
        log.contains("REACHED-THE-ORIGIN"),
        "the allowlisted origin was not reachable through the door either, so \
         this run proves isolation and not the bridge - a tool with no network \
         at all would pass the first assertion.\n{log}"
    );
    assert!(
        origin.reached.load(Ordering::SeqCst) >= 1,
        "nothing ever connected to the origin, so the body above did not come \
         from it.\n{log}"
    );
}

#[test]
fn gate_an_unlisted_host_is_refused_at_the_door_and_never_dialed() {
    if !namespaces_available() {
        return;
    }
    let decoy = origin("SHOULD-NEVER-BE-SERVED");
    let provider = FakeProvider::start(bash_turn(&direct_then_door(decoy.port)));
    let fixture = Fixture::new("egress-namespace-refused");
    fixture.write_config(&model_config(
        &provider,
        &["example.invalid:443".to_string()],
    ));

    fixture.cli_stdin(&["run", "fetch the page"], "y\n");
    let log = tool_output(&fixture);
    assert_the_tool_ran(&log);

    assert!(
        log.contains("DIRECT-REFUSED"),
        "the direct route was open.\n{log}"
    );
    assert!(
        !log.contains("SHOULD-NEVER-BE-SERVED"),
        "an unlisted origin's body came back through the door.\n{log}"
    );
    assert_eq!(
        decoy.reached.load(Ordering::SeqCst),
        0,
        "the door dialed a host the allowlist does not name.\n{log}"
    );
    assert!(
        log.contains(&format!("127.0.0.1:{}", decoy.port)),
        "the refusal did not name the entry an operator would have to add, \
         which is the one thing that makes it actionable.\n{log}"
    );
}

#[test]
fn gate_a_background_bash_job_is_behind_the_door_too() {
    if !namespaces_available() {
        return;
    }
    let origin = origin("REACHED-THE-ORIGIN");
    let probe = format!(
        "sleep 2; python3 -c 'import time; print(\"DIALED-AT\", time.time())'; {}",
        direct_then_door(origin.port)
    );
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Bash",
            &serde_json::json!({
                "command": format!("({probe}) > egress-result.txt 2>&1",),
                "background": true,
                "canary": {"expected_sec": 60},
            })
            .to_string(),
        ),
        Reply::text("Started it."),
    ]);
    let fixture = Fixture::new("egress-namespace-background");
    fixture.write_config(&model_config(
        &provider,
        &[format!("127.0.0.1:{}", origin.port)],
    ));

    fixture.cli_stdin(&["run", "check egress in the background"], "y\n");
    let cli_gone = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_secs_f64();
    let log = tool_output(&fixture);
    assert_the_tool_ran(&log);
    assert!(
        log.contains("background_session_id"),
        "the call did not start a background job at all, so this test is not \
         exercising the background path.\n{log}"
    );

    let result = fixture.project().join("egress-result.txt");
    let mut body = String::new();
    for _ in 0..100 {
        if let Ok(read) = std::fs::read_to_string(&result)
            && read.contains("DIRECT-")
        {
            body = read;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(
        !body.is_empty(),
        "the background job never wrote a result, so this run proves nothing \
         either way. The session said:\n{log}"
    );

    assert!(
        body.contains("DIRECT-REFUSED"),
        "a BACKGROUND job reached a TCP address directly. The foreground half \
         of the same tool cannot, so `background = true` is a way round the \
         door rather than a way to run something for longer.\n{body}"
    );
    assert!(
        !body.contains("DIRECT-REACHED-ORIGIN"),
        "the background job's direct route was open.\n{body}"
    );
    assert!(
        body.contains("REACHED-THE-ORIGIN"),
        "the background job could not reach the allowlisted origin through the \
         door either, so it has no network at all rather than a governed one - \
         which would pass the assertion above for the wrong reason.\n{body}"
    );
    assert!(
        origin.reached.load(Ordering::SeqCst) >= 1,
        "nothing ever connected to the origin.\n{body}"
    );

    let dialed_at: f64 = body
        .lines()
        .find_map(|line| line.strip_prefix("DIALED-AT "))
        .and_then(|stamp| stamp.trim().parse().ok())
        .unwrap_or_else(|| panic!("the job never stamped the clock:\n{body}"));
    let mut still_there = true;
    for _ in 0..50 {
        if !a_door_process_is_running() {
            still_there = false;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(
        !still_there,
        "an egress door process was still running 5s after the job that owned \
         it had finished, so its keepalive is not tied to the job's tree.\n{body}"
    );

    assert!(
        dialed_at > cli_gone,
        "the background job reached the network {:.3}s BEFORE the CLI exited, so \
         this run does not show that its door outlived the CLI - it shows the \
         job beating it. The gate proves nothing about the door server this way.\n{body}",
        cli_gone - dialed_at
    );
}

#[test]
fn control_with_the_sandbox_off_the_same_command_reaches_the_origin_directly() {
    if !namespaces_available() {
        return;
    }
    let origin = origin("REACHED-THE-ORIGIN");
    let provider = FakeProvider::start(bash_turn(&direct_then_door(origin.port)));
    let fixture = Fixture::new("egress-namespace-sandbox-off");
    fixture.write_config(&format!(
        "sandbox = false\n{}",
        model_config(&provider, &[format!("127.0.0.1:{}", origin.port)])
    ));

    fixture.cli_stdin(&["run", "fetch the page"], "y\n");
    let log = tool_output(&fixture);
    assert_the_tool_ran(&log);

    assert!(
        log.contains("DIRECT-REACHED-ORIGIN"),
        "with the sandbox off the tool still could not reach the origin \
         directly, so the enforcing gate's `DIRECT-REFUSED` is not evidence of \
         a network namespace - something else is stopping the connection and \
         both results would be the same either way.\n{log}"
    );
    assert!(
        origin.reached.load(Ordering::SeqCst) >= 1,
        "nothing connected to the origin at all.\n{log}"
    );
}

#[test]
fn gate_a_bounded_tool_still_runs_with_the_namespace_applied() {
    if !namespaces_available() {
        return;
    }
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Git",
            &serde_json::json!({ "command": "status" }).to_string(),
        ),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new("egress-namespace-bounded");
    fixture.write_config(&model_config(&provider, &[]));

    let made = std::process::Command::new("git")
        .args(["init", "-q", "-b", "bounded-tool-ran"])
        .current_dir(fixture.project())
        .stdin(std::process::Stdio::null())
        .status()
        .expect("git is needed to give the Git tool a repository");
    assert!(made.success(), "the control failed: git could not make a repository in the project");

    let run = fixture.cli_stdin(&["run", "what is the repo state"], "y\n");
    let log = format!("{}\n{}", run.all(), tool_output(&fixture));

    assert!(
        log.contains("bounded-tool-ran"),
        "a bounded tool did not start with the namespace applied - the \
         confinement stopped the spawn rather than confining it.\n{log}"
    );
    for step in [
        "could not unshare",
        "could not write the uid map",
        "could not bring loopback up",
        "could not bind the door",
        "egress bridge could not be opened",
    ] {
        assert!(
            !log.contains(step),
            "the namespace step `{step}` failed for a bounded tool.\n{log}"
        );
    }
}

#[test]
fn gate_a_confined_tool_does_not_keep_its_namespace_capabilities() {
    if !namespaces_available() {
        return;
    }
    let provider = FakeProvider::start(bash_turn(
        "python3 -c \"print(open('/proc/self/status').read())\" | grep CapBnd",
    ));
    let fixture = Fixture::new("egress-namespace-caps");
    fixture.write_config(&model_config(&provider, &[]));

    fixture.cli_stdin(&["run", "show me the bounding set"], "y\n");
    let log = tool_output(&fixture);
    assert_the_tool_ran(&log);

    let line = log
        .lines()
        .find(|line| line.contains("CapBnd"))
        .unwrap_or_else(|| panic!("the tool printed no bounding set:\n{log}"))
        .to_string();
    let after = line
        .split("CapBnd:")
        .nth(1)
        .unwrap_or_else(|| panic!("could not read the bounding set from: {line}"));
    let hex: String = after
        .chars()
        .skip_while(|c| !c.is_ascii_hexdigit())
        .take_while(|c| c.is_ascii_hexdigit())
        .collect();
    let bounding = u64::from_str_radix(&hex, 16)
        .unwrap_or_else(|err| panic!("bounding set `{hex}` is not hex: {err}"));

    const CAP_NET_ADMIN: u64 = 12;
    assert_eq!(
        bounding & (1 << CAP_NET_ADMIN),
        0,
        "the tool kept CAP_NET_ADMIN over its own namespace: CapBnd={hex}\n{log}"
    );
    const CAP_SYS_ADMIN: u64 = 21;
    assert_eq!(
        bounding & (1 << CAP_SYS_ADMIN),
        0,
        "the tool kept CAP_SYS_ADMIN: CapBnd={hex}\n{log}"
    );
    let expected: u64 = resolute::sandbox::policy::retained_capability_mask();
    assert_eq!(
        bounding, expected,
        "the bounding set is not what `policy::retained_capability_mask` \
         says it should be: got {bounding:#x}, expected {expected:#x}\n{log}"
    );
}

#[test]
fn gate_a_confined_tool_is_still_filtered_after_entering_the_namespace() {
    if !namespaces_available() {
        return;
    }
    let provider = FakeProvider::start(bash_turn(
        "python3 -c \"print(open('/proc/self/status').read())\" | grep -E 'Seccomp|NoNewPrivs'",
    ));
    let fixture = Fixture::new("egress-namespace-filter");
    fixture.write_config(&model_config(&provider, &[]));

    fixture.cli_stdin(&["run", "show me the filter state"], "y\n");
    let log = tool_output(&fixture);
    assert_the_tool_ran(&log);

    let field = |name: &str| -> u32 {
        let after = log
            .split(&format!("{name}:"))
            .nth(1)
            .unwrap_or_else(|| panic!("the tool printed no {name}:\n{log}"));
        after
            .chars()
            .skip_while(|c| !c.is_ascii_digit())
            .take_while(|c| c.is_ascii_digit())
            .collect::<String>()
            .parse()
            .unwrap_or_else(|err| panic!("{name} is not a number: {err}\n{log}"))
    };

    assert_eq!(
        field("NoNewPrivs"),
        1,
        "PR_SET_NO_NEW_PRIVS did not survive the namespace step, and without it \
         an unprivileged seccomp filter silently fails to install.\n{log}"
    );
    assert_eq!(
        field("Seccomp"),
        2,
        "the tool is not running under a seccomp filter (2 is filter mode). The \
         `unshare` the bridge inserted must come BEFORE the filter, because the \
         syscall blacklist blocks `unshare` - if it moved after, the filter would refuse \
         the call that builds the isolation, and if the filter simply stopped \
         installing, nothing else on this path would notice.\n{log}"
    );
}

#[test]
fn gate_the_resource_ceilings_survived_the_namespace_step() {
    if !namespaces_available() {
        return;
    }
    let provider = FakeProvider::start(bash_turn(
        "python3 -c \"print(open('/proc/self/limits').read())\" | grep 'Max open files'",
    ));
    let fixture = Fixture::new("egress-namespace-rlimits");
    fixture.write_config(&model_config(&provider, &[]));

    fixture.cli_stdin(&["run", "show me the ceilings"], "y\n");
    let log = tool_output(&fixture);
    assert_the_tool_ran(&log);

    let line = log
        .lines()
        .find(|line| line.contains("Max open files"))
        .unwrap_or_else(|| panic!("the tool printed no open-file ceiling:\n{log}"))
        .to_string();
    let soft: u64 = line
        .split("Max open files")
        .nth(1)
        .unwrap_or_default()
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>()
        .parse()
        .unwrap_or_else(|err| panic!("no soft limit in `{line}`: {err}"));

    assert_eq!(
        soft,
        resolute::sandbox::policy::DEFAULT_LIMITS.open_files,
        "the tool's open-file ceiling is not the declared one. `apply_rlimits` runs AFTER \
         the namespace step the bridge inserted, so a ceiling that reverted to the \
         host's would mean the rlimits stopped being applied on this path and \
         nothing else would have noticed.\n{line}"
    );
}

#[test]
fn the_egress_posture_is_either_enforced_or_honestly_reported() {
    use resolute::security::bridge::{Posture, posture_for};

    let fixture = Fixture::new("egress-posture");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\n");
    let doctor = fixture.cli(&["doctor"]).all();

    if resolute::sandbox::netns::network_isolation_available() && resolute::sandbox::spawn::Sandbox::available() {
        assert_eq!(posture_for(true), Posture::Enforced);
        assert!(
            doctor.contains("no direct route"),
            "the namespace is available and enforced, and doctor does not say \
             so.\n{doctor}"
        );
    } else {
        assert_eq!(posture_for(true), Posture::UnavailableOnThisHost);
        assert!(
            doctor.contains("NOT enforced"),
            "this host cannot remove a tool's direct route and doctor does not \
             admit it - a green light over a control that does not exist.\n{doctor}"
        );
    }

    assert_eq!(posture_for(false), Posture::OperatorDisabled);
}

#[test]
fn gate_two_tool_calls_in_one_session_share_the_network_namespace() {
    if !namespaces_available() {
        return;
    }
    let report = "ls -l /proc/self/ns/net";
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Bash",
            &serde_json::json!({ "command": report }).to_string(),
        ),
        Reply::text("That is the first."),
        Reply::tool(
            "Bash",
            &serde_json::json!({ "command": report }).to_string(),
        ),
        Reply::text("That is the second."),
    ]);
    let fixture = Fixture::new("egress-namespace-session");
    fixture.write_config(&model_config(&provider, &[]));

    fixture.cli_stdin(&["run", "report the namespace"], "report it again\n");
    let events = fixture.events();
    let users: Vec<_> = events.iter().filter(|e| e["type"] == "user_msg")
        .filter_map(|e| e["payload"]["content"].as_str()).collect();
    assert_eq!(users, vec!["report the namespace", "report it again"], "a question took the intended next turn");
    assert_eq!(events.iter().filter(|e| e["type"] == "perm_request").count(), 0, "reading the tool's own namespace, which the sandbox already mounts, was put to the operator");
    let log = tool_output(&fixture);

    let seen: Vec<&str> = log
        .match_indices("net:[")
        .map(|(at, _)| {
            let rest = &log[at + "net:[".len()..];
            &rest[..rest.find(']').unwrap_or(0)]
        })
        .collect();

    assert_eq!(
        seen.len(),
        2,
        "expected both tool calls to report a namespace and got {}. If a call \
         was refused rather than run, that is the cause and not the \
         namespace.\n{log}",
        seen.len()
    );
    assert_eq!(
        seen[0], seen[1],
        "the two calls ran in DIFFERENT network namespaces ({} then {}), so the \
         namespace is still per CALL and it has to be per SESSION — a service \
         started by one tool is unreachable from the next.\n{log}",
        seen[0], seen[1]
    );

    let ours = std::fs::read_link("/proc/self/ns/net")
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    assert!(
        !ours.contains(seen[0]),
        "both calls ran in the TEST's own network namespace, so nothing was \
         isolated and the match above means nothing.\n{log}"
    );
}

fn a_door_process_is_running() -> bool {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        panic!("this gate needs /proc to see whether a door process is left");
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Some(cmdline) = common::reads::a_process_file(&entry.path().join("cmdline")) else {
            continue;
        };
        if cmdline
            .split(|b| *b == 0)
            .any(|arg| arg == b"__egress-door")
        {
            return true;
        }
    }
    false
}
