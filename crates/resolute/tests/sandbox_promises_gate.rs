mod common;

#[path = "common/enforcement.rs"]
mod enforcement;

use resolute::sandbox::policy::{self, ResourceLimits};
use resolute::sandbox::run::{Confinement, confined};
use resolute::security::egress::Allowlist;

fn scratch() -> std::path::PathBuf {
    match std::env::var_os("RESOLUTE_GATE_SCRATCH") {
        Some(chosen) => std::path::PathBuf::from(chosen),
        None => resolute::storage::scratch::root(),
    }
}

fn work_dir(tag: &str) -> std::path::PathBuf {
    let dir = scratch().join(format!("promises-{tag}-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn drive(
    program: &str,
    script: &str,
    confinement: Confinement,
    tag: &str,
) -> resolute::sandbox::run::Completed {
    let dir = work_dir(tag);
    let eval_flag = if program == "node" { "-e" } else { "-c" };
    confined(
        program,
        &[eval_flag, script],
        &dir,
        confinement,
        &Allowlist::default(),
    )
    .expect("the confined program ran")
}

const PTRACE_TRACEME: &str = "\
import ctypes, ctypes.util\n\
libc = ctypes.CDLL(ctypes.util.find_library('c'), use_errno=True)\n\
rc = libc.ptrace(0, 0, 0, 0)\n\
print('ptrace_rc', rc, 'errno', ctypes.get_errno())\n\
print('PYTHON-STILL-ALIVE')\n";

#[test]
fn a_soft_blocked_syscall_comes_back_as_an_error_and_python_carries_on() {
    let done = drive(
        "python3",
        PTRACE_TRACEME,
        Confinement::standard(),
        "py-soft",
    );
    let out = String::from_utf8_lossy(&done.stdout);
    assert!(
        done.signal.is_none(),
        "the manual says a soft-blocked call comes back as an ordinary error and the tool \
         carries on, but python was stopped by signal {:?}\nstdout: {out}\nstderr: {}",
        done.signal,
        String::from_utf8_lossy(&done.stderr)
    );
    assert!(
        out.contains("PYTHON-STILL-ALIVE"),
        "python did not run to completion after a soft-blocked syscall\nstdout: {out}\nstderr: {}",
        String::from_utf8_lossy(&done.stderr)
    );
    assert!(
        out.contains(&format!("ptrace_rc -1 errno {}", libc::EPERM)),
        "the soft-blocked ptrace should have returned -1 (an ordinary error), not succeeded\nstdout: {out}"
    );
}

#[test]
fn node_runs_normally_under_the_syscall_filter() {
    let done = drive(
        "node",
        "console.log('NODE-RAN', 2 + 2)",
        Confinement::standard(),
        "node-ok",
    );
    let out = String::from_utf8_lossy(&done.stdout);
    assert!(
        done.signal.is_none() && out.contains("NODE-RAN 4"),
        "the manual says the filter keeps Node working normally, but it did not run to \
         completion: signal {:?}\nstdout: {out}\nstderr: {}",
        done.signal,
        String::from_utf8_lossy(&done.stderr)
    );
}

const ESCAPE_CALLS: &[(&str, &str)] = &[
    (
        "unshare",
        "import ctypes,ctypes.util;\
         libc=ctypes.CDLL(ctypes.util.find_library('c'),use_errno=True);\
         libc.unshare(0x00020000);\
         print('NOT-KILLED')",
    ),
    (
        "setns",
        "import ctypes,ctypes.util;\
         libc=ctypes.CDLL(ctypes.util.find_library('c'),use_errno=True);\
         libc.setns(0,0);\
         print('NOT-KILLED')",
    ),
    (
        "mount",
        "import ctypes,ctypes.util;\
         libc=ctypes.CDLL(ctypes.util.find_library('c'),use_errno=True);\
         libc.mount(b'none',b'/mnt',b'tmpfs',0,0);\
         print('NOT-KILLED')",
    ),
];

#[test]
fn there_are_exactly_eleven_escape_class_calls_that_stop_the_tool() {
    assert_eq!(
        policy::KILLED_SYSCALLS.len(),
        11,
        "the manual tells the operator eleven syscalls stop the tool outright; the source \
         must carry exactly that many"
    );
}

#[test]
fn each_driven_escape_class_call_stops_the_tool_outright() {
    for (name, script) in ESCAPE_CALLS {
        assert!(
            policy::KILLED_SYSCALLS.contains(name),
            "`{name}` is driven here as an escape-class call but is not in KILLED_SYSCALLS"
        );
        let done = drive(
            "python3",
            script,
            Confinement::standard(),
            &format!("kill-{name}"),
        );
        let out = String::from_utf8_lossy(&done.stdout);
        assert!(
            done.signal == Some(libc::SIGSYS),
            "the manual says an escape-class call like `{name}` stops the tool outright, but it \
             was not killed by the syscall filter: signal {:?}, stdout {out}",
            done.signal
        );
        assert!(
            !out.contains("NOT-KILLED"),
            "`{name}` ran past the filter and printed after the call it should have been stopped on"
        );
    }
}

const MEMORY_HOG: &str = "print('MEMORY-STARTED', flush=True); big = bytearray(600 * 1024 * 1024); print('ALLOCATED-ALL', len(big))";

#[test]
fn the_memory_cap_stops_a_tool_that_allocates_past_it() {
    let mut confinement = Confinement::standard();
    confinement.limits = ResourceLimits {
        memory_mb: 128,
        ..policy::DEFAULT_LIMITS
    };
    let done = drive("python3", MEMORY_HOG, confinement, "mem");
    memory_stops_or_reports(&done, true);
}

#[test]
fn a_cpu_spinner_is_stopped_by_the_wall_clock_not_the_cpu_cap() {
    let confinement = Confinement::standard().with_wall_time(2);
    let done = drive("python3", "\nwhile True:\n    pass\n", confinement, "spin");
    assert!(
        done.timed_out,
        "an endless CPU spinner should be stopped by the wall-time limit; the CPU cap only \
         throttles and never ends it. timed_out was false, signal {:?}",
        done.signal
    );
}

#[test]
fn a_visible_write_target_is_refused_outside_the_project_and_named_inside() {
    let project = work_dir("visible-write");
    let targets = resolute::sandbox::classifier::literal_write_targets("echo hi > inside.txt");
    assert_eq!(
        targets,
        vec!["inside.txt".to_string()],
        "the manual says a write target visible in the command text is handled by name; if the \
         scan cannot read it, the prompt could not name it"
    );
    assert!(
        resolute::tools::paths::normalize("inside.txt", &project, None).is_ok(),
        "a visible target inside the project resolves, so the manual is right that it is named \
         in the prompt, not refused outright"
    );
    assert!(
        matches!(
            resolute::tools::paths::normalize("/etc/cron.d/x", &project, None),
            Err(resolute::tools::paths::PathError::Escape { .. })
        ),
        "a visible target outside the project escapes, so the manual is right that it is refused"
    );
}

#[test]
fn with_the_sandbox_off_the_tool_is_unfiltered() {
    let done = drive(
        "python3",
        "import ctypes,ctypes.util;\
         libc=ctypes.CDLL(ctypes.util.find_library('c'),use_errno=True);\
         libc.unshare(0x00020000);\
         print('UNSHARE-NOT-KILLED')",
        Confinement::standard().without_isolation(),
        "off-unfiltered",
    );
    let out = String::from_utf8_lossy(&done.stdout);
    assert!(
        !done.ended_by_sigsys() && out.contains("UNSHARE-NOT-KILLED"),
        "with the sandbox off the manual says the tool is unfiltered, so an escape-class call \
         must not be stopped by a syscall filter that is no longer installed: signal {:?}, \
         stdout {out}",
        done.signal
    );
}

#[test]
fn with_the_sandbox_off_the_memory_cap_still_bites() {
    let mut confinement = Confinement::standard().without_isolation();
    confinement.limits = ResourceLimits {
        memory_mb: 128,
        ..policy::DEFAULT_LIMITS
    };
    let done = drive("python3", MEMORY_HOG, confinement, "off-mem");
    memory_stops_or_reports(&done, false);
}

#[test]
fn with_the_sandbox_off_the_wall_clock_still_bites() {
    let confinement = Confinement::standard()
        .without_isolation()
        .with_wall_time(2);
    let done = drive(
        "python3",
        "\nwhile True:\n    pass\n",
        confinement,
        "off-spin",
    );
    assert!(
        done.timed_out,
        "the manual says the wall-time limit is not part of the sandbox switch and keeps \
         applying either way; with the sandbox off an endless spinner must still time out. \
         signal {:?}",
        done.signal
    );
}

fn memory_stops_or_reports(done: &resolute::sandbox::run::Completed, sandbox_on: bool) {
    let out = String::from_utf8_lossy(&done.stdout);
    assert!(out.contains("MEMORY-STARTED"), "the allocation fixture did not run: {}",
        String::from_utf8_lossy(&done.stderr));
    let stopped = !out.contains("ALLOCATED-ALL") && matches!(
        done.breach.as_ref().map(|b| b.limit),
        Some(resolute::sandbox::cgroup::Limit::Memory)
    );
    let fixture = common::Fixture::new(if sandbox_on { "memory-cap-on" } else { "memory-cap-off" });
    fixture.write_config(if sandbox_on { "" } else { "sandbox = false\n" });
    let report = fixture.cli(&["doctor"]);
    let row = common::doctor_row(&report.all(), "Tool memory cap");
    let unavailable = match resolute::sandbox::cgroup::status() {
        resolute::sandbox::cgroup::Status::Full => false,
        resolute::sandbox::cgroup::Status::Partial(missing) => missing.contains(&"memory"),
        resolute::sandbox::cgroup::Status::Unavailable(_) => true,
    };
    let explained = unavailable && row.contains("YELLOW")
        && row.contains("memory cap NOT enforced for this shell")
        && row.contains("tools can exceed their memory limit");
    assert!(stopped || explained,
        "memory allocation must be stopped or its missing protection explained: stdout={out}, signal={:?}, breach={:?}, doctor={row}",
        done.signal, done.breach);
    if unavailable {
        assert!(out.contains("ALLOCATED-ALL") || String::from_utf8_lossy(&done.stderr).contains("MemoryError"),
            "the allocation failed for another reason: {}", String::from_utf8_lossy(&done.stderr));
        enforcement::stood_down("the memory-controller half of the sandbox",
            Some("a delegated memory controller is missing"),
            "crates/resolute/ops/verify-sandbox-in-container.sh");
    } else {
        assert!(row.contains("GREEN") && row.contains("memory controller delegated"), "{row}");
    }
}
