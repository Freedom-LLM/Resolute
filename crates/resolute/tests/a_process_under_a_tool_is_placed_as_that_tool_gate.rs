use std::time::{Duration, Instant};

use resolute::sandbox::kill::{Lineage, lineage_of, own_processes_as, registered_tools};

mod common;

use common::reads;

const THE_RULE: &str = "a connection to the control socket is refused if the process that \
     opened it is a tool this daemon is running, or a descendant of one; the daemon decides that \
     from the kernel's own answer about the peer, never from anything the client says, and it \
     says so in the refusal and in the daemon log, naming the session the tool belongs to";

const ROUTE_TAG: &str = "RESOLUTE_GATE_ROUTE";

const TREE: &str = "env RESOLUTE_GATE_ROUTE=child sleep 30 & \
     bash -c 'env RESOLUTE_GATE_ROUTE=grandchild sleep 30' & \
     bash -c 'bash -c \"bash -c \\\"bash -c \\\\\\\"env RESOLUTE_GATE_ROUTE=five-deep sleep 30\\\\\\\"\\\"\"' & \
     setsid env RESOLUTE_GATE_ROUTE=setsid sleep 30 & \
     ( setsid bash -c 'env RESOLUTE_GATE_ROUTE=orphan sleep 30 & disown' ) & \
     sleep 30";

static ROUTES: &[&str] = &["child", "grandchild", "five-deep", "setsid", "orphan"];

fn a_process_string(path: &std::path::Path) -> Option<String> {
    reads::a_process_file(path).map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

fn environ_of(pid: u32) -> Option<String> {
    a_process_string(&std::path::PathBuf::from(format!("/proc/{pid}/environ")))
        .map(|text| text.replace('\0', "\n"))
}

fn tagged_processes() -> Vec<(String, u32)> {
    let mut out = Vec::new();
    for entry in reads::absent_or_list(std::path::Path::new("/proc")) {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let Some(environ) = environ_of(pid) else {
            continue;
        };
        if let Some(route) = environ
            .lines()
            .find_map(|line| line.strip_prefix(&format!("{ROUTE_TAG}=")))
        {
            let comm = a_process_string(&std::path::PathBuf::from(format!("/proc/{pid}/comm")))
                .unwrap_or_default();
            if comm.trim() == "sleep" {
                out.push((route.to_string(), pid));
            }
        }
    }
    out
}

fn kill_pid(pid: u32) {
    let _ = std::process::Command::new("kill")
        .args(["-KILL", &pid.to_string()])
        .status();
}

fn the_registered_tool(session: &str) -> Option<resolute::sandbox::kill::Tool> {
    registered_tools()
        .into_iter()
        .find(|(owner, _)| owner == session)
        .map(|(_, tool)| tool)
}

#[test]
fn a_tool_and_every_descendant_the_daemon_can_place_are_named_as_that_tool() {
    const SESSION: &str = "socket-gate-lineage";
    let worker = std::thread::spawn(|| {
        own_processes_as(SESSION);
        let mut command = std::process::Command::new("/bin/bash");
        command.args(["-c", TREE]);
        let _ = resolute::sandbox::run::bounded(
            command,
            Duration::from_secs(60),
            &resolute::security::egress::Allowlist::default(),
        );
    });

    let deadline = Instant::now() + Duration::from_secs(15);
    let mut found: Vec<(String, u32)> = Vec::new();
    while Instant::now() < deadline {
        found = tagged_processes();
        if ROUTES
            .iter()
            .all(|route| found.iter().any(|(tag, _)| tag == route))
            && the_registered_tool(SESSION).is_some()
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let tool = the_registered_tool(SESSION).expect("the tool tree was never registered");
    let mut report = String::new();

    let direct = lineage_of(tool.pid);
    if !matches!(&direct, Lineage::Tool { session, .. } if session == SESSION) {
        report.push_str(&format!(
            "\n  the tool process itself (pid {}) was placed as {direct:?}",
            tool.pid
        ));
    }

    let mut closed: Vec<&str> = Vec::new();
    let mut left_open: Vec<String> = Vec::new();

    for route in ROUTES {
        let Some((_, pid)) = found.iter().find(|(tag, _)| tag == route) else {
            report.push_str(&format!("\n  route `{route}` never appeared in /proc"));
            continue;
        };
        let placed = lineage_of(*pid);
        let caught = matches!(&placed, Lineage::Tool { session, .. } if session == SESSION);
        if *route == "orphan" && tool.cgroup.is_none() {
            left_open.push(format!(
                "`{route}` (pid {pid}) placed as {placed:?}, because this host delegated no \
                 cgroup to the tool and a descendant that forks twice and calls setsid can be \
                 reached by no other means"
            ));
            continue;
        }
        match caught {
            true => closed.push(route),
            false => report.push_str(&format!(
                "\n  route `{route}` (pid {pid}) was placed as {placed:?}"
            )),
        }
    }

    assert!(
        !closed.is_empty(),
        "every route was excused, so this gate reported success without placing a single \
         process. What it could not close:\n  {}",
        left_open.join("\n  ")
    );
    let excusable: Vec<&String> = left_open
        .iter()
        .filter(|why| !why.starts_with("`orphan`"))
        .collect();
    assert!(
        excusable.is_empty(),
        "a route other than the double fork was excused, and the double fork is the only one \
         whose closing depends on a cgroup this host may not delegate:\n  {excusable:?}"
    );

    let own_stat = reads::must_read(std::path::Path::new("/proc/self/stat"));
    let parent = own_stat
        .rsplit(')')
        .next()
        .and_then(|after| after.split_whitespace().nth(1))
        .and_then(|ppid| ppid.parse::<u32>().ok())
        .expect("this process has a parent");
    let operator = lineage_of(parent);
    if operator != Lineage::Operator {
        report.push_str(&format!(
            "\n  the process that launched this gate (pid {parent}) was placed as {operator:?}, \
             so the operator's own shell would be refused"
        ));
    }

    let gone = lineage_of(u32::MAX - 1);
    if !matches!(gone, Lineage::Unknown { .. }) {
        report.push_str(&format!(
            "\n  a pid that does not exist was placed as {gone:?}"
        ));
    }

    let started = Instant::now();
    let rounds = 200;
    let deepest = found
        .iter()
        .find(|(tag, _)| tag == "five-deep")
        .map(|(_, pid)| *pid)
        .unwrap_or(tool.pid);
    for _ in 0..rounds {
        let _ = lineage_of(deepest);
    }
    let per_check = started.elapsed() / rounds;
    eprintln!(
        "lineage check of a process five levels below a tool: {per_check:?} per check over \
         {rounds} rounds ({} registered tools)",
        registered_tools().len()
    );

    for (_, pid) in &found {
        kill_pid(*pid);
    }
    kill_pid(tool.pid);
    let _ = worker.join();

    assert!(
        report.is_empty(),
        "{THE_RULE}; a process on a route the daemon can place from /proc was not named as a \
         tool:{report}"
    );
    assert!(
        per_check < Duration::from_millis(20),
        "the lineage check took {per_check:?} per accept, which is too slow for an accept path"
    );
}
