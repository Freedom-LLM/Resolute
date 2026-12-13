mod common;
#[path = "common/enforcement.rs"]
mod enforcement;

use common::{FakeProvider, Fixture, Reply, reads};
use std::os::unix::fs::PermissionsExt;

#[test]
fn an_unreadable_directory_does_not_get_a_socket_explanation() {
    let fixture = Fixture::new("directory-permission");
    let sealed = fixture.project().join("sealed");
    std::fs::create_dir(&sealed).unwrap();
    std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o000)).unwrap();
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &serde_json::json!({"command": "ls sealed"}).to_string()),
        Reply::text("Finished."),
    ]);
    fixture.write_config(&format!(
        "sandbox = true\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n[bash_allowlist]\ncommands = [\"ls\"]\n",
        provider.base_url()
    ));
    let output = fixture.cli_stdin(&["run", "list the directory"], "y\n");
    let bypasses_file_modes = std::fs::read_dir(&sealed).is_ok();
    std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut results = String::new();
    for session in reads::absent_or_list(&fixture.home().join("sessions")) {
        for line in reads::absent_or_read(&session.path().join("events.jsonl")).lines() {
            if line.contains("\"tool_result\"") {
                results.push_str(line);
            }
        }
    }
    if !results.contains("Permission denied") && bypasses_file_modes {
        enforcement::stood_down(
            "an unreadable directory",
            Some("this account reads a mode-000 directory, so it bypasses file permissions"),
            "a run as an ordinary account",
        );
        return;
    }
    assert!(results.contains("Permission denied"), "the unreadable-directory control did not run: {}\n{results}", output.all());
    assert!(!results.contains("Sandbox policy: local sockets"), "an unrelated directory permission error received a daemon socket explanation: {results}");
}

fn host_socket_filter() -> Result<(), String> {
    let output = std::process::Command::new("python3").args(["-c", r#"
import ctypes, errno, platform, socket, sys
machine = platform.machine()
nr = {"x86_64": 41, "aarch64": 198}.get(machine)
if nr is None:
    print("the independent socket probe does not support this architecture: " + machine)
    sys.exit(77)
try:
    socket.socket(socket.AF_UNIX, socket.SOCK_STREAM).close()
except OSError as error:
    print("the unfiltered Unix socket control is unavailable: " + str(error))
    sys.exit(77)
class Filter(ctypes.Structure):
    _fields_ = [("code", ctypes.c_ushort), ("jt", ctypes.c_ubyte), ("jf", ctypes.c_ubyte), ("k", ctypes.c_uint)]
class Program(ctypes.Structure):
    _fields_ = [("len", ctypes.c_ushort), ("filter", ctypes.POINTER(Filter))]
filters = (Filter * 6)(Filter(0x20, 0, 0, 0), Filter(0x15, 0, 3, nr), Filter(0x20, 0, 0, 16), Filter(0x15, 0, 1, socket.AF_UNIX), Filter(0x06, 0, 0, 0x00050000 | errno.EPERM), Filter(0x06, 0, 0, 0x7fff0000))
program = Program(len(filters), filters)
libc = ctypes.CDLL(None, use_errno=True)
for result in [libc.prctl(38, 1, 0, 0, 0), libc.prctl(22, 2, ctypes.byref(program), 0, 0)]:
    if result != 0:
        print("the independent socket filter cannot be installed: " + str(ctypes.get_errno()))
        sys.exit(77)
try:
    socket.socket(socket.AF_UNIX, socket.SOCK_STREAM).close()
except OSError as error:
    if error.errno == errno.EPERM:
        print("unfiltered Unix socket succeeded; independent filter refused it with EPERM")
        sys.exit(0)
    raise
raise AssertionError("the installed independent socket filter did not refuse AF_UNIX")
"#]).output().map_err(|error| format!("the independent socket probe could not start: {error}"))?;
    let detail = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    if output.status.code() == Some(77) { return Err(detail); }
    assert!(output.status.success(), "the independent socket probe failed: {detail}");
    eprintln!("{detail}");
    Ok(())
}

#[test]
fn a_unix_socket_client_after_an_assignment_gets_the_socket_explanation() {
    let supports_unix_sockets = std::process::Command::new("nc").arg("-h").output()
        .is_ok_and(|output| {
            output.status.success()
                && (String::from_utf8_lossy(&output.stdout).contains("-U")
                    || String::from_utf8_lossy(&output.stderr).contains("-U"))
        });
    if !supports_unix_sockets {
        enforcement::stood_down(
            "the Unix socket explanation",
            Some("nc is unavailable or its help does not advertise -U"),
            "a run with a netcat that takes -U",
        );
        return;
    }
    if let Err(reason) = host_socket_filter() {
        enforcement::stood_down("the Unix socket explanation", Some(&reason), "a host that can install an independent Unix socket filter");
        return;
    }
    let fixture = Fixture::new("assigned-socket-client");
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &serde_json::json!({"command": "X=1 nc -U /tmp/client.sock"}).to_string()),
        Reply::text("Finished."),
    ]);
    fixture.write_config(&format!("sandbox = true\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n[bash_allowlist]\ncommands = [\"nc\"]\n", provider.base_url()));
    let output = fixture.cli_stdin(&["run", "contact the local socket"], "y\n");
    let mut results = String::new();
    for session in reads::absent_or_list(&fixture.home().join("sessions")) {
        for line in reads::absent_or_read(&session.path().join("events.jsonl")).lines() {
            if line.contains("\"tool_result\"" ) { results.push_str(line); }
        }
    }
    assert!(results.contains("Operation not permitted") || results.contains("Permission denied"), "the socket control did not run: {}\n{results}", output.all());
    assert!(results.contains("Sandbox policy: local sockets"), "the assignment hid the Unix socket client: {results}");
}
