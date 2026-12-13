use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use resolute::config::schema::{Field, Ty};

#[path = "common/reads.rs"]
mod reads;

static NEXT: AtomicUsize = AtomicUsize::new(0);
struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let root = resolute::storage::scratch::root().join(format!("resolute-input-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        for child in ["project", "home"] { std::fs::create_dir_all(root.join(child)).unwrap(); }
        Self(root)
    }
    fn config(&self, text: &str) { std::fs::write(self.0.join("home/config.toml"), text).unwrap(); }
    fn run(&self, args: &[&str]) -> (i32, String) {
        let binary = std::env::var("RESOLUTE_INPUT_BIN").unwrap_or_else(|_| env!("CARGO_BIN_EXE_resolute").to_string());
        let output = Command::new("timeout").args(["--kill-after=3", "5", &binary]).args(args)
            .current_dir(self.0.join("project"))
            .env("RESOLUTE_HOME", self.0.join("home"))
            .env("RESOLUTE_CONFIG", self.0.join("home/config.toml"))
            .env_remove("LISTEN_FDS").env_remove("LISTEN_PID")
            .stdin(Stdio::null()).output().unwrap();
        let code = output.status.code().unwrap_or(-1);
        let body = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        println!("$ RESOLUTE_HOME={} RESOLUTE_CONFIG={} {binary} {} < /dev/null\nexit: {code}\n{body}", self.0.join("home").display(), self.0.join("home/config.toml").display(), args.join(" "));
        (code, body)
    }
}
impl Drop for Fixture { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }

#[test]
fn foreign_files_survive_config_check_daemon_start_and_stop() {
    let mut failures = Vec::new();
    for key in ["socket_path", "pid_path", "log_path"] {
        for kind in ["file", "symlink", "hardlink"] {
            let fixture = Fixture::new();
            let original = fixture.0.join("operator-document");
            let named = fixture.0.join("named-path");
            let bytes = b"An operator document, with bytes that must survive.\n".repeat(36_000);
            std::fs::write(&original, &bytes).unwrap();
            match kind {
                "symlink" => std::os::unix::fs::symlink(&original, &named).unwrap(),
                "hardlink" => std::fs::hard_link(&original, &named).unwrap(),
                _ => { std::fs::copy(&original, &named).unwrap(); }
            }
            fixture.config(&format!("[daemon]\n{key} = {:?}\n[daemon_log]\nmax_size_mb = 1\n[dashboard]\nenabled = false\n", named));
            for command in [["config", "check"], ["daemon", "start"], ["daemon", "stop"]] {
                let (code, output) = fixture.run(&command);
                let intact = reads::absent_or_read_bytes(&named) == bytes && reads::must_read_bytes(&original) == bytes;
                println!("read-back {key} {kind}: {} bytes; identical={intact}", bytes.len());
                if code == 0 || code == 124 || !output.contains(&format!("daemon.{key}")) || !output.contains(named.to_str().unwrap()) || !intact {
                    failures.push(format!("{key} {kind} {}: exit={code}, identical={intact}, output={output}", command.join(" ")));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn enum_keys(fields: &'static [Field], prefix: &str, out: &mut Vec<(String, Vec<&'static str>)>) {
    for field in fields {
        let key = if prefix.is_empty() { field.key.to_string() } else { format!("{prefix}.{}", field.key) };
        match &field.ty {
            Ty::Enum(choices) => out.push((key, choices.to_vec())),
            Ty::Table(inner) => enum_keys(inner, &key, out),
            Ty::MapOf(Ty::Enum(choices)) => out.push((format!("{key}.example"), choices.to_vec())),
            _ => {}
        }
    }
}

#[test]
fn an_unknown_code_theme_is_kept_with_a_warning_that_names_the_default_and_the_choices() {
    let fixture = Fixture::new();
    fixture.config("display.code_theme = \"unrecognized-choice\"\n");
    let (code, output) = fixture.run(&["config", "check"]);
    let named_all = resolute::cli::ui::markdown::theme_names().iter().all(|name| output.contains(*name));
    assert!(
        output.contains("so code blocks are drawn with `base16-ocean.dark`")
            && !output.contains("is not accepted")
            && output.contains("unrecognized-choice")
            && named_all,
        "an unknown code theme was refused, or kept without naming the default and the installed themes: exit {code}: {output}"
    );
    assert!(
        code != 0 && output.contains("not in force"),
        "a theme that is not the one drawn was reported as in force: exit {code}: {output}"
    );
}

#[test]
fn every_enum_refuses_the_typed_value_and_lists_its_choices() {
    let mut keys = Vec::new();
    enum_keys(resolute::config::schema::ROOT, "", &mut keys);
    keys.push(("model.backend".into(), resolute::cli::providers::PROVIDERS.iter().map(|p| p.key).collect()));
    for (key, values) in [
        ("mcp.servers.example.trust_level", vec!["full", "trusted", "read-only", "ask-each"]),
        ("mcp.servers.example.scope", vec!["global", "session"]),
        ("mcp.servers.example.transport", vec!["stdio", "unix", "sse", "http", "websocket", "ws"]),
        ("hooks.custom.example.scope", vec!["global", "project", "skill", "agent"]),
        ("hooks.custom.example.event", resolute::hooks::FIRING_POSITIONS.to_vec()),
    ] { keys.push((key.into(), values)); }
    let mut failures = Vec::new();
    for (key, choices) in keys {
        let fixture = Fixture::new();
        fixture.config(&format!("{key} = \"unrecognized-choice\"\n"));
        let (code, output) = fixture.run(&["config", "check"]);
        println!("enum | {key} | {} | exit {code}", choices.join(", "));
        if code == 0 || !output.contains(&key) || !output.contains("unrecognized-choice") || !choices.iter().all(|v| output.contains(v)) {
            failures.push(format!("{key}: exit {code}: {output}"));
        }
    }
    for key in ["mcp_server.transports", "mcp_server.elicitation_trust_levels", "scan.analyzers"] {
        let fixture = Fixture::new();
        fixture.config(&format!("{key} = [\"unrecognized-choice\"]\n"));
        let (code, output) = fixture.run(&["config", "check"]);
        if code == 0 || !output.contains(key) || !output.contains("unrecognized-choice") { failures.push(format!("{key}: exit {code}: {output}")); }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn model_flags_are_refused_before_any_manifest_is_written() {
    let fixture = Fixture::new();
    fixture.config("");
    for args in [
        vec!["models", "add", "--nmae", "typo", "--backend", "anthropic", "--id", "example/model"],
        vec!["models", "edit", "example/model", "--nmae", "typo", "--instruction-tier", "high"],
        vec!["models", "list", "--nmae"],
        vec!["models", "show", "example/model", "--nmae"],
        vec!["models", "remove", "example/model", "--nmae"],
    ] {
        let (code, output) = fixture.run(&args);
        assert_ne!(code, 0, "{output}");
        assert!(output.contains("--nmae"), "{output}");
        if args[1] == "add" { assert!(output.contains("--name"), "{output}"); }
    }
    assert!(!fixture.0.join("home/models/example/model/manifest.toml").exists());
}

#[test]
fn every_provider_writes_its_adapter_and_uses_the_provider_not_the_vendor() {
    for provider in resolute::cli::providers::PROVIDERS {
        let fixture = Fixture::new();
        fixture.config(&format!("[providers.{}]\nbase_url = \"http://127.0.0.1:9/v1\"\n", provider.key));
        let (code, output) = fixture.run(&["models", "add", "--backend", provider.key, "--id", "example/model", "--name", "Example", "--window", "8192"]);
        assert_eq!(code, 0, "{output}");
        let (models, faults) = resolute::gateway::store::scan(&fixture.0.join("home/models"));
        assert!(faults.is_empty(), "{faults:?}");
        assert_eq!(models.len(), 1, "{output}");
        assert_eq!(models[0].manifest.backend, provider.adapter.as_str());
        assert_eq!(models[0].manifest.config_key, provider.key);
        assert_eq!(models[0].manifest.id, "example/model");
    }
}

#[test]
fn a_used_home_restarts_without_rewriting_its_configuration() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new();
    let config = "[daemon]\nlog_path = \"daemon.log\"\n[dashboard]\nenabled = true\nbind = \"127.0.0.1\"\nport = 0\n";
    fixture.config(config);
    let path = fixture.0.join("home/daemon.log");
    let unmarked = "[1000000000.000] [info] starting\n[1000000020.000] [info] stopped\n";
    std::fs::write(&path, unmarked).expect("write a daemon log that carries no runtime marker");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).expect("restrict the unmarked log");
    assert_eq!(fixture.run(&["config", "check"]).0, 0);
    for _ in 0..2 {
        let (status, output) = fixture.run(&["daemon", "start"]);
        assert_eq!(status, 124, "the daemon should run until the bounded SIGTERM: {output}");
        let log = reads::must_read(&path);
        println!("DAEMON LOG {log}");
        assert!(log.starts_with(unmarked) && log.contains("dashboard: serving") && log.contains("stopped"), "{log}");
        assert_eq!(reads::must_read(&fixture.0.join("home/config.toml")), config, "starting the daemon must not rewrite the operator's configuration");
    }
}

#[test]
fn runtime_files_and_unmarked_logs_are_accepted() {
    use resolute::daemon::{log::DaemonLog, pidfile::{PidFile, check_path}};
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new();
    let pid = fixture.0.join("pid");
    let _guard = PidFile::acquire(&pid).expect("create the daemon PID file");
    check_path(&pid, "daemon.pid_path").expect("accept the daemon PID file");
    let socket = fixture.0.join("socket");
    let _listener = std::os::unix::net::UnixListener::bind(&socket).expect("create the daemon socket");
    check_path(&socket, "daemon.socket_path").expect("accept the daemon socket");
    let log = fixture.0.join("log");
    let writer = DaemonLog::open(&log, false).expect("create the daemon log");
    writer.write("starting");
    drop(writer);
    check_path(&log, "daemon.log_path").expect("accept the daemon log");
    let unmarked = fixture.0.join("unmarked.log");
    std::fs::copy(&log, &unmarked).expect("copy the actual log bytes without its marker");
    std::fs::set_permissions(&unmarked, std::fs::Permissions::from_mode(0o600)).expect("restrict the unmarked log");
    check_path(&unmarked, "daemon.log_path").expect("accept a log with no runtime marker");
    let writer = DaemonLog::open(&unmarked, false).expect("reopen the unmarked log");
    writer.write("restarted");
    assert!(reads::must_read(&unmarked).contains("restarted"));
}

#[test]
fn runtime_file_guards_preserve_replacements() {
    let fixture = Fixture::new();
    let pid = fixture.0.join("pid");
    let guard = resolute::daemon::pidfile::PidFile::acquire(&pid).unwrap();
    std::fs::rename(&pid, fixture.0.join("old-pid")).unwrap();
    std::fs::write(&pid, "replacement").unwrap();
    drop(guard);
    assert_eq!(reads::must_read(&pid), "replacement");
    let log = fixture.0.join("log");
    let first = resolute::daemon::log::DaemonLog::open(&log, false).unwrap();
    first.write("first entry");
    drop(first);
    let second = resolute::daemon::log::DaemonLog::open(&log, false).unwrap();
    second.write("second entry");
    assert!(reads::must_read(&log).contains("second entry"));
    let foreign = fixture.0.join("foreign");
    std::fs::write(&foreign, "operator bytes").unwrap();
    assert!(resolute::daemon::pidfile::PidFile::acquire(&foreign).is_err());
    assert!(resolute::daemon::log::DaemonLog::open(&foreign, false).is_err());
    assert_eq!(reads::must_read(&foreign), "operator bytes");
}

#[test]
fn an_owned_log_rotates_and_reopens() {
    let fixture = Fixture::new();
    let layout = resolute::storage::Layout::at(fixture.0.join("home"));
    let log = resolute::daemon::log::DaemonLog::open(&layout.daemon_log(), false).unwrap();
    log.write(&"entry ".repeat(200_000));
    assert!(resolute::storage::logrotate::rotate_if_oversized(
        &layout,
        resolute::storage::logrotate::LogLifecycle { max_size_mb: 1, ..Default::default() },
        resolute::storage::perms::Policy::default(),
    ).unwrap());
    log.reopen().unwrap();
    log.write("after rotation");
    assert!(reads::must_read(&layout.daemon_log()).contains("after rotation"));
    assert!(layout.rotated_log(1).exists());
}
