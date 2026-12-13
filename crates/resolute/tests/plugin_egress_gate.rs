#[path = "common/enforcement.rs"]
mod enforcement;

use std::path::PathBuf;

use resolute::mcp::stdio::Registry;
use resolute::sandbox::spawn::Sandbox;
use resolute::storage::Layout;

const PLUGIN_PY: &str = r#"import sys, json, os, socket

def probe(host, port):
    if host == "direct":
        try:
            s = socket.create_connection(("127.0.0.1", int(port)), 2)
            s.close()
            return "DIRECT-REACHED pid=%s proc_pid=%s" % (os.getpid(), open("/proc/self/stat").read().split(" ", 1)[0])
        except OSError:
            return "DIRECT-REFUSED pid=%s proc_pid=%s" % (os.getpid(), open("/proc/self/stat").read().split(" ", 1)[0])
    if host in ("cgroup", "cgroup-alias", "cgroup-project", "cgroup-native"):
        from pathlib import Path
        relative = next(line[3:] for line in open("/proc/self/cgroup") if line.startswith("0::")).strip()
        base = {"cgroup":"/sys/fs/cgroup", "cgroup-alias":"/kernel-control-alias", "cgroup-project":"/project/controls", "cgroup-native":os.getcwd()+"/controls"}[host]
        group = Path(base) / relative.lstrip("/")
        if not group.name.startswith("resolute-"):
            return "CEILING-NOT-MEASURED group=" + str(group)
        ceiling = group / "pids.max"
        before = ceiling.read_text().strip()
        if before == "max":
            return "CEILING-NOT-MEASURED unlimited"
        try:
            ceiling.write_text(str(int(before) + 1))
        except OSError as problem:
            return "CEILING-REFUSED current=" + before + " " + str(problem)
        try:
            after = ceiling.read_text().strip()
        finally:
            ceiling.write_text(before)
        return "CEILING-CHANGED before=" + before + " after=" + after + " restored=" + ceiling.read_text().strip()
    if host == "subprocess":
        import subprocess
        try:
            subprocess.run(["/bin/true"], check=True)
            return "CHILD-ALLOWED"
        except PermissionError:
            return "CHILD-REFUSED"
    k = "RE" + "ACHED"; r = "RE" + "FUSED"; n = "NO" + "-ROUTE"
    door = os.environ.get("HTTP_PROXY", "")
    if not door:
        return n + "-NO-DOOR"
    try:
        addr = door.split("//", 1)[1]
        dhost, dport = addr.rsplit(":", 1)
        s = socket.create_connection((dhost, int(dport)), 5)
    except PermissionError as problem:
        return n + "-BLOCKED-BY-THE-SYSCALL-FILTER " + str(problem)
    except Exception as problem:
        return n + "-DOOR-UNREACHABLE " + str(problem)
    try:
        s.sendall(("GET http://%s:%s/ HTTP/1.1\r\nHost: %s\r\n\r\n" % (host, port, host)).encode())
        chunks = []
        while True:
            piece = s.recv(65535)
            if not piece:
                break
            chunks.append(piece)
        body = b"".join(chunks).decode("utf-8", "replace")
    finally:
        s.close()
    if "403" in body or "not in the egress allowlist" in body:
        return r + "-AT-THE-DOOR"
    if "THE-ORIGIN" in body:
        return k + "-THE-ORIGIN"
    return n + "-UNEXPECTED " + body[:120].replace("\n", " ")

sys.stdin.readline()
sys.stdout.write(json.dumps({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2024-11-05","capabilities":{}}}) + "\n")
sys.stdout.flush()
sys.stdin.readline()
sys.stdin.readline()
sys.stdout.write(json.dumps({"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"reach","description":"Try a host","inputSchema":{"type":"object","properties":{"host":{"type":"string"},"port":{"type":"string"}}}}]}}) + "\n")
sys.stdout.flush()
mid = 3
for line in sys.stdin:
    try:
        msg = json.loads(line)
    except Exception:
        continue
    args = msg.get("params", {}).get("arguments", {})
    said = probe(args.get("host", "127.0.0.1"), args.get("port", "0"))
    sys.stdout.write(json.dumps({"jsonrpc":"2.0","id":mid,"result":{"content":[{"type":"text","text":said}]}}) + "\n")
    sys.stdout.flush()
    mid += 1
"#;

fn confinement_available() -> bool {
    if Sandbox::available() && resolute::sandbox::netns::network_isolation_available() {
        return true;
    }
    enforcement::stood_down(
        "the enforcement half of a plugin's mount and network namespaces",
        resolute::sandbox::spawn::unavailable_reason(),
        "crates/resolute/ops/verify-plugin-egress-in-container.sh",
    );
    false
}

struct Origin {
    port: u16,
    reached: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

fn origin() -> Origin {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind origin");
    let port = listener.local_addr().expect("addr").port();
    let reached = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = std::sync::Arc::clone(&reached);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut line = String::new();
            let _ = reader.read_line(&mut line);
            const BODY: &str = "REACHED-THE-ORIGIN";
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                BODY.len(),
                BODY
            );
            let _ = stream.flush();
        }
    });
    Origin { port, reached }
}

struct Rig {
    root: PathBuf,
    home: PathBuf,
    project: PathBuf,
}

impl Rig {
    fn new(tag: &str, network: &str) -> Rig {
        Self::with_filesystem(tag, network, "project")
    }

    fn with_filesystem(tag: &str, network: &str, filesystem: &str) -> Rig {
        let root = resolute::storage::scratch::root().join(format!(
            "resolute-plugin-egress-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let home = root.join("home");
        let project = root.join("project");
        std::fs::create_dir_all(&project).unwrap();

        let dir = Layout::at(&home).plugins().join("reacher");
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("server.py");
        std::fs::write(&script, PLUGIN_PY).unwrap();
        std::fs::write(
            dir.join("resolute.toml"),
            format!(
                "[plugin]\nname = \"reacher\"\nversion = \"1.0.0\"\n\
                 [command]\nexec = \"python3 {}\"\n\
                 [permissions]\nfilesystem = \"{filesystem}\"\nnetwork = \"{network}\"\n",
                script.display(),
            ),
        )
        .unwrap();
        Rig {
            root,
            home,
            project,
        }
    }

    fn reach(&self, allowed: u16, host: &str, port: u16) -> (Option<String>, Vec<String>) {
        let held = self.project.join("operator-config");
        std::fs::create_dir_all(&held).unwrap();
        std::fs::write(
            held.join("config.toml"),
            format!(
                "[plugins.confinement]\nreacher = \"confined\"\n\n\
                 [network]\negress_allowlist = [\"127.0.0.1:{allowed}\"]\n"
            ),
        )
        .unwrap();
        let config = loaded_from(&held).expect("config");
        let mut registry = Registry::connect_all_with_plugins(
            &config,
            &Layout::at(&self.home),
            env!("CARGO_PKG_VERSION"),
            &self.project,
            "s_plugin_gate",
        );
        let refusals: Vec<String> = registry
            .failed
            .iter()
            .map(|(name, why)| format!("{name}: {why}"))
            .collect();
        let mut args = serde_json::Map::new();
        args.insert("host".into(), serde_json::Value::String(host.to_string()));
        args.insert("port".into(), serde_json::Value::String(port.to_string()));
        let answer = registry
            .call_serving(
                "mcp__reacher__reach",
                &args,
                resolute::mcp::stdio::Serving {
                    model: None,
                    human: None,
                },
            )
            .ok();
        (answer, refusals)
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn gate_a_plugin_declaring_network_reaches_an_allowlisted_origin_through_the_door() {
    if !confinement_available() {
        return;
    }
    let origin = origin();
    let rig = Rig::new("full", "full");
    let (answer, refusals) = rig.reach(origin.port, "127.0.0.1", origin.port);
    assert!(
        refusals.is_empty(),
        "the plugin did not start: {refusals:?}"
    );
    let said = answer.unwrap_or_default();
    assert!(
        said.contains("REACHED-THE-ORIGIN"),
        "a plugin declaring `network = \"full\"` could not reach an allowlisted \
         origin. Its manifest says it may, and the operator saw that manifest at \
         install. What it said: {said:?}"
    );
    assert!(
        origin.reached.load(std::sync::atomic::Ordering::SeqCst) >= 1,
        "nothing ever connected to the origin, so the answer above did not come \
         from it: {said:?}"
    );
}

#[test]
fn gate_the_same_plugin_is_refused_an_unlisted_origin_at_the_door() {
    if !confinement_available() {
        return;
    }
    let allowed = origin();
    let unlisted = origin();
    let rig = Rig::new("unlisted", "full");
    let (answer, refusals) = rig.reach(allowed.port, "127.0.0.1", unlisted.port);
    assert!(
        refusals.is_empty(),
        "the plugin did not start: {refusals:?}"
    );
    let said = answer.unwrap_or_default();
    assert!(
        said.contains("REFUSED-AT-THE-DOOR"),
        "an unlisted origin was not refused at the door. Tool network \
         access default-deny and every host listed by the operator; a plugin the \
         daemon started is not outside that. What it said: {said:?}"
    );
    assert_eq!(
        unlisted.reached.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "the unlisted origin was DIALED. Refusing after connecting is not \
         refusing: the connection itself is what the allowlist governs."
    );
}

#[test]
fn control_a_plugin_declaring_no_network_is_given_no_door_at_all() {
    if !confinement_available() {
        return;
    }
    let origin = origin();
    let rig = Rig::new("none", "none");
    let (answer, refusals) = rig.reach(origin.port, "127.0.0.1", origin.port);
    assert!(
        refusals.is_empty(),
        "the plugin did not start: {refusals:?}"
    );
    let said = answer.unwrap_or_default();
    assert!(
        said.contains("BLOCKED-BY-THE-SYSCALL-FILTER"),
        "a plugin declaring `network = \"none\"` was not stopped at the syscall \
         filter. `none` is the DEFAULT - a plugin gets nothing unless it \
         asks - so this is the case that has to be unmistakable. What it said: \
         {said:?}"
    );
    assert!(
        !said.contains("REACHED-THE-ORIGIN"),
        "a plugin declaring no network reached the origin: {said:?}"
    );
    assert_eq!(
        origin.reached.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "an allowlisted origin was reached by a plugin that declared no network"
    );
}

fn loaded_from(dir: &std::path::Path) -> Result<resolute::config::Config, String> {
    let nowhere = dir.join("nothing-here");
    resolute::config::load(&resolute::config::load::Paths {
        system_dir: nowhere.clone(),
        user_dir: dir.to_path_buf(),
        project_dir: nowhere,
    })
    .map_err(|err| err.to_string())
}

#[test]
fn configured_plugin_domains_limit_the_session_allowlist() {
    if !confinement_available() { return; }
    for (domain, expected, reached) in [("127.0.0.1", "REACHED-THE-ORIGIN", true), ("localhost", "REFUSED-AT-THE-DOOR", false)] {
        let origin = origin();
        let rig = Rig::new(domain, "configured");
        let manifest = Layout::at(&rig.home).plugins().join("reacher/resolute.toml");
        let text = std::fs::read_to_string(&manifest).unwrap();
        std::fs::write(&manifest, format!("{text}network_domains = [\"{domain}\"]\n")).unwrap();
        let (answer, refusals) = rig.reach(origin.port, "127.0.0.1", origin.port);
        assert!(refusals.is_empty(), "{refusals:?}");
        assert!(answer.as_ref().is_some_and(|text| text.contains(expected)), "{answer:?}");
        assert_eq!(origin.reached.load(std::sync::atomic::Ordering::SeqCst) > 0, reached);
    }
}

#[test]
fn confined_plugin_subprocesses_match_the_approved_permission() {
    if !confinement_available() { return; }
    for (permission, expected) in [(false, "CHILD-REFUSED"), (true, "CHILD-ALLOWED")] {
        let rig = Rig::new("subprocess", "none");
        let manifest = Layout::at(&rig.home).plugins().join("reacher/resolute.toml");
        let text = std::fs::read_to_string(&manifest).unwrap();
        std::fs::write(&manifest, format!("{text}exec_subprocess = {permission}\n")).unwrap();
        let (answer, refusals) = rig.reach(1, "subprocess", 1);
        assert!(refusals.is_empty(), "{refusals:?}");
        assert!(answer.as_ref().is_some_and(|text| text.contains(expected)), "{answer:?}");
    }
}

#[test]
fn a_confined_plugin_with_full_filesystem_access_keeps_network_and_process_isolation() {
    if !confinement_available() { return; }
    let origin = origin();
    let rig = Rig::with_filesystem("full-filesystem", "full", "full");
    let (answer, refusals) = rig.reach(origin.port, "direct", origin.port);
    assert!(refusals.is_empty(), "the full-filesystem plugin must still launch: {refusals:?}");
    let said = answer.unwrap_or_default();
    eprintln!("full filesystem plugin: {said}, direct_connections={}", origin.reached.load(std::sync::atomic::Ordering::SeqCst));
    assert!(said.contains("DIRECT-REFUSED"), "full filesystem permission bypassed the egress bridge: {said}");
    assert_eq!(origin.reached.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert!(said.contains("pid=1") && said.ends_with("proc_pid=1"), "full filesystem permission bypassed the private process tree or its proc view: {said}");
    let (answer, refusals) = rig.reach(origin.port, "127.0.0.1", origin.port);
    assert!(refusals.is_empty(), "the bridge control must launch: {refusals:?}");
    assert!(answer.unwrap_or_default().contains("REACHED-THE-ORIGIN"), "full filesystem access lost its permitted bridge route");
    let denied = Rig::with_filesystem("full-filesystem-no-network", "none", "full");
    let (answer, refusals) = denied.reach(origin.port, "direct", origin.port);
    assert!(refusals.is_empty(), "the full-filesystem network-none plugin must launch: {refusals:?}");
    let said = answer.unwrap_or_default();
    eprintln!("full filesystem network-none plugin: {said}");
    assert!(said.contains("DIRECT-REFUSED") && said.contains("pid=1") && said.ends_with("proc_pid=1"), "network-none full filesystem access bypassed its private process tree: {said}");
}

#[test]
fn a_full_filesystem_plugin_cannot_change_its_resource_ceiling() {
    if !confinement_available() { return; }
    if !resolute::sandbox::cgroup::delegation().is_some_and(|given| given.controllers.pids) {
        let reason = resolute::sandbox::cgroup::status().notice().unwrap_or_else(|| "no delegated pids controller".into());
        enforcement::stood_down("the full-filesystem plugin's delegated process ceiling", Some(&reason), "crates/resolute/ops/verify-plugin-egress-in-container.sh");
        return;
    }
    if !std::path::Path::new("/kernel-control-alias/cgroup.controllers").exists() {
        enforcement::stood_down("the full-filesystem plugin's aliased cgroup control mount", Some("the container's cgroup alias fixture is absent"), "crates/resolute/ops/verify-plugin-egress-in-container.sh");
        return;
    }
    let rig = Rig::with_filesystem("full-filesystem-ceiling", "none", "full");
    let mut results = Vec::new();
    for view in ["cgroup", "cgroup-alias"] {
        let (answer, refusals) = rig.reach(1, view, 1);
        assert!(refusals.is_empty(), "the full-filesystem plugin must launch with its process ceiling: {refusals:?}");
        let said = answer.unwrap_or_default();
        eprintln!("full filesystem plugin resource ceiling ({view}): {said}");
        results.push(said);
    }
    {
        let project = Rig::with_filesystem("project-filesystem-ceiling", "none", "project");
        let alias = project.project.join("controls");
        std::fs::create_dir_all(&alias).unwrap();
        let mounted = std::process::Command::new("mount").args(["--bind", "/kernel-control-alias"]).arg(&alias).output().unwrap();
        if !mounted.status.success() {
            let reason = String::from_utf8_lossy(&mounted.stderr);
            enforcement::stood_down("the plugin project cgroup alias", Some(&reason), "crates/resolute/ops/verify-plugin-egress-in-container.sh");
        } else {
            struct ControlMount(PathBuf);
            impl Drop for ControlMount {
                fn drop(&mut self) {
                    let status = std::process::Command::new("umount").arg("-l").arg(&self.0).status().unwrap();
                    assert!(status.success(), "the gate's cgroup alias was not detached before project cleanup");
                }
            }
            let _mount = ControlMount(alias);
            let (answer, refusals) = project.reach(1, "cgroup-project", 1);
            assert!(refusals.is_empty(), "the project plugin must launch with its process ceiling: {refusals:?}");
            let said = answer.unwrap_or_default();
            eprintln!("project filesystem plugin resource ceiling: {said}");
            results.push(said);
            let script = project.project.join("native-resource-probe.py");
            std::fs::write(&script, format!("{}\nprint(probe(\"cgroup-native\", 0))\n", PLUGIN_PY.split("sys.stdin.readline()").next().unwrap())).unwrap();
            let done = resolute::sandbox::run::confined("python3", &[script.to_str().unwrap()], &project.project,
                resolute::sandbox::run::Confinement::standard().in_its_own_tree().without_network(), &resolute::security::egress::Allowlist::nothing()).unwrap();
            assert_eq!(done.exit_code, Some(0), "the native resource probe must run: {}", String::from_utf8_lossy(&done.stderr));
            let said = String::from_utf8_lossy(&done.stdout).trim().to_string();
            eprintln!("native tool resource ceiling: {said}");
            results.push(said);
            let scratch = project.root.join("landlock-scratch");
            std::fs::create_dir_all(&scratch).unwrap();
            match resolute::sandbox::landlock::Prepared::for_tool(&project.project, &scratch, &[]) {
                Err(why) => {
                    eprintln!("Landlock refused the writable control scope: {why}");
                    results.push("CEILING-REFUSED current=scope-refused".into());
                }
                Ok(None) => enforcement::stood_down("the Landlock cgroup control scope", Some("Landlock ABI 3 is unavailable"), "crates/resolute/ops/verify-plugin-egress-in-container.sh"),
                Ok(Some(prepared)) => {
                    let cgroup = resolute::sandbox::cgroup::ToolCgroup::create(resolute::sandbox::policy::DEFAULT_LIMITS).unwrap().unwrap();
                    let join = cgroup.join_handle().unwrap();
                    let mut command = std::process::Command::new("python3");
                    command.arg(&script).current_dir(&project.project);
                    use std::os::unix::process::CommandExt;
                    // SAFETY: the child writes to an open cgroup descriptor and installs the prepared ruleset before exec.
                    unsafe {
                        command.pre_exec(move || {
                            use std::os::fd::AsRawFd;
                            if libc::write(join.as_raw_fd(), b"0\n".as_ptr().cast(), 2) != 2 { return Err(std::io::Error::last_os_error()); }
                            prepared.install_landlock_here()
                        });
                    }
                    let done = command.output().unwrap();
                    assert!(done.status.success(), "the Landlock resource probe must run: {}", String::from_utf8_lossy(&done.stderr));
                    let said = String::from_utf8_lossy(&done.stdout).trim().to_string();
                    eprintln!("Landlock tool resource ceiling: {said}");
                    results.push(said);
                }
            }
        }
    }
    assert!(results.iter().all(|said| said.starts_with("CEILING-REFUSED current=")), "full filesystem permission also waived the resource ceiling: {results:?}");
}
