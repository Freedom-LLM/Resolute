mod common;

#[path = "common/source.rs"]
mod source;

#[path = "common/enforcement.rs"]
mod enforcement;

use std::collections::{BTreeMap, VecDeque};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use common::Reply;
use resolute::config::schema::{DefaultVal, Field, ROOT, Ty};

const BIN: &str = env!("CARGO_BIN_EXE_resolute");
const RUN_LIMIT: Duration = Duration::from_secs(120);
const DAEMON_FIRE_LIMIT: Duration = Duration::from_secs(25);
const DAEMON_STOP_LIMIT: Duration = Duration::from_secs(40);
const DAEMON_QUIET: Duration = Duration::from_millis(2500);
const DEFAULT_JOBS: usize = 6;
const EVIDENCE_LINES: usize = 3;
const CONTROL_RUNS: usize = 3;
const SITES_SHOWN: usize = 12;
const FAN_OUT_LIMIT: usize = 12;

fn mcp_server() -> String {
    format!(
        "RPC = {:?}\nPROTO = {:?}\n{MCP_SERVER_BODY}",
        resolute::mcp::rpc::VERSION,
        resolute::mcp::rpc::PROTOCOL_VERSION
    )
}

const MCP_SERVER_BODY: &str = r#"import sys, json
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    mid = msg.get("id")
    if mid is None:
        continue
    method = msg.get("method")
    if method == "initialize":
        r = {"protocolVersion": PROTO, "capabilities": {}}
    elif method == "tools/list":
        r = {"tools": [{"name": "echo", "description": "Echo text back",
                        "inputSchema": {"type": "object",
                                        "properties": {"text": {"type": "string"}}}}]}
    elif method == "tools/call":
        args = msg.get("params", {}).get("arguments", {})
        r = {"content": [{"type": "text", "text": "echo: " + str(args.get("text"))}]}
    else:
        r = {}
    sys.stdout.write(json.dumps({"jsonrpc": RPC, "id": mid, "result": r}) + "\n")
    sys.stdout.flush()
"#;

#[derive(Clone, Debug)]
struct Leaf {
    path: String,
    ty: &'static Ty,
    default: Option<DefaultVal>,
    named_entry: bool,
    walk_as: Option<String>,
}

static TOOL_BUDGET_TY: Ty = Ty::Int {
    min: Some(0),
    max: Some(u32::MAX as i64),
    unlimited_zero: false,
    held_count: true,
};

fn per_tool_budget_leaves(out: &mut Vec<Leaf>) {
    for tool in resolute::tools::NATIVE {
        out.push(Leaf {
            path: format!("tool_budgets.{}", tool.name),
            ty: &TOOL_BUDGET_TY,
            default: None,
            named_entry: false,
            walk_as: Some("tool_budgets".to_string()),
        });
    }
}

fn leaves(fields: &'static [Field], prefix: &str, out: &mut Vec<Leaf>) {
    for field in fields {
        let dotted = match prefix.is_empty() {
            true => field.key.to_string(),
            false => format!("{prefix}.{}", field.key),
        };
        match &field.ty {
            Ty::Table(inner) => leaves(inner, &dotted, out),
            Ty::MapOf(inner) => {
                let is_tool_budgets = dotted == "tool_budgets";
                out.push(Leaf {
                    path: dotted,
                    ty: inner,
                    default: field.default,
                    named_entry: true,
                    walk_as: None,
                });
                if is_tool_budgets {
                    per_tool_budget_leaves(out);
                }
            }
            ty => out.push(Leaf {
                path: dotted,
                ty,
                default: field.default,
                named_entry: false,
                walk_as: None,
            }),
        }
    }
}

fn declared(default: Option<DefaultVal>) -> String {
    match default {
        Some(value) => value.written_as(),
        None => "(no default)".to_string(),
    }
}

fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

fn leaf_name(path: &str) -> &str {
    path.rsplit('.').next().unwrap_or(path)
}

fn clamp_to(value: i64, min: Option<i64>, max: Option<i64>) -> i64 {
    let mut held = value;
    if let Some(high) = max {
        held = held.min(high);
    }
    if let Some(low) = min {
        held = held.max(low);
    }
    held
}

fn alternative_ints(min: Option<i64>, max: Option<i64>, default: Option<i64>, unlimited_zero: bool) -> Vec<i64> {
    let base = default.or(min).unwrap_or(0);
    let above = clamp_to(base.saturating_mul(3).saturating_add(7), min, max);
    let below = match default {
        Some(held) if unlimited_zero => clamp_to(min.unwrap_or(1).max(1), min, max).min(held.saturating_sub(1)).max(min.unwrap_or(0)),
        Some(held) => clamp_to(held / 2, min, max),
        None => clamp_to(min.unwrap_or(1), min, max),
    };
    let mut out = Vec::new();
    for candidate in [below, above] {
        if Some(candidate) != default && !out.contains(&candidate) {
            out.push(candidate);
        }
    }
    if out.is_empty() {
        if let Some(low) = min
            && Some(low) != default
        {
            out.push(low);
        } else if let Some(high) = max
            && Some(high) != default
        {
            out.push(high);
        }
    }
    out
}

fn alternative_str(path: &str, default: Option<&str>, root: &Path) -> String {
    let leaf = leaf_name(path);
    let here = root.display();
    if path == "data_root" {
        return quoted(&format!("{here}/alt-data"));
    }
    if path == "secrets_file" {
        return quoted(&format!("{here}/alt-secrets.toml"));
    }
    if path.starts_with("stores.") {
        return quoted(&format!("{here}/home/alt-{leaf}"));
    }
    if path == "file_permissions" {
        return quoted("0640");
    }
    if path == "default_mode" {
        return quoted("deep-reasoning");
    }
    if path == "display.code_theme" {
        return quoted("base16-mocha.dark");
    }
    if path == "display.chat_font" {
        return quoted("monospace");
    }
    if path == "display.chat_size" {
        return quoted("14px");
    }
    if path == "model.backend" {
        return quoted("openai");
    }
    if path == "model.id" {
        return quoted("probe/other-model");
    }
    if path == "model.license_class" {
        return quoted("open");
    }
    if path == "web.user_agent" {
        return quoted("walk-agent/1.0");
    }
    if path == "dashboard.served_as" {
        return quoted("walk.local");
    }
    if path == "schedule.reminder_destination" {
        return quoted("walk-room");
    }
    if path == "operator.name" {
        return quoted("Walker Example");
    }
    if path == "operator.agent_name" {
        return quoted("Walker");
    }
    if path == "operator.time_zone" {
        return quoted("Pacific/Chatham");
    }
    if leaf == "email" || leaf == "address" {
        return quoted("walker@example.invalid");
    }
    if leaf.ends_with("_url") || leaf == "base_url" {
        return quoted("http://127.0.0.1:9/alt");
    }
    if leaf == "bind" || leaf == "webhook_bind" {
        return quoted("127.0.0.2");
    }
    if leaf.ends_with("_server") {
        return quoted("127.0.0.1");
    }
    if leaf == "unix_socket" {
        return quoted(&format!("{here}/home/alt-mcp.sock"));
    }
    if leaf.ends_with("_path") {
        return quoted(&format!("alt-{}", default.unwrap_or("file")));
    }
    if leaf.contains("key")
        || leaf.contains("token")
        || leaf.contains("password")
        || leaf.contains("secret")
        || leaf.contains("username")
    {
        return quoted("alt-credential-0001");
    }
    match default {
        Some(text) => quoted(&format!("{text}-alt")),
        None => quoted("alt-value"),
    }
}

fn alternative_str_array(path: &str, root: &Path) -> String {
    let here = root.display();
    let items: Vec<String> = match leaf_name(path) {
        "allowed_tools" => vec!["Read".into()],
        "disallowed_tools" => vec!["Bash".into()],
        "commands" => vec!["echo".into()],
        "transports" => vec!["stdio".into()],
        "allowed_origins" => vec!["http://127.0.0.1:1".into()],
        "elicitation_trust_levels" => vec!["limited".into()],
        "exposed_roots" => vec![format!("{here}/project")],
        "egress_allowlist" => vec!["127.0.0.1".into()],
        "sources" => vec![format!("{here}/alt-sources")],
        "analyzers" => vec!["semgrep".into()],
        "allowed_chat_ids" => vec!["12345".into()],
        "webhook_allowed_ips" => vec!["127.0.0.1".into()],
        "allow" => vec!["WALK_TOKEN".into()],
        "environment" => vec!["RESOLUTE_HOME".into()],
        _ => vec!["alt-one".into(), "alt-two".into()],
    };
    format!(
        "[{}]",
        items.iter().map(|s| quoted(s)).collect::<Vec<_>>().join(", ")
    )
}

fn named_entry(path: &str, root: &Path) -> Result<(String, String), String> {
    let here = root.display();
    Ok(match path {
        "secrets" => ("walk_secret".into(), quoted("alt-secret-0001")),
        "tool_budgets" => ("Bash".into(), "3".into()),
        "hooks.builtin" => ("failure_recovery".into(), "false".into()),
        "plugins.confinement" => ("echoplug".into(), quoted("confined")),
        "plugins.enabled" => ("echoplug".into(), "false".into()),
        "rebel.overrides" => ("fork_bomb".into(), quoted("allow")),
        "mcp.servers" => (
            "walkledger".into(),
            format!(
                "{{ command = \"python3\", args = [{}] }}",
                quoted(&format!("{here}/ledger_server.py"))
            ),
        ),
        "providers" => (
            "walkprov".into(),
            "{ base_url = \"http://127.0.0.1:9/v1\", api_key = \"alt-credential-0001\" }".into(),
        ),
        _ => {
            return Err(format!(
                "no legal named entry is known for the map `{path}`, so no alternative \
                 was constructed"
            ));
        }
    })
}

fn alternatives(leaf: &Leaf, root: &Path) -> Result<Vec<(String, String)>, String> {
    if leaf.named_entry {
        let (name, value) = named_entry(&leaf.path, root)?;
        return Ok(vec![(format!("{}.{name}", leaf.path), value)]);
    }
    let value = match leaf.ty {
        Ty::Bool => match leaf.default {
            Some(DefaultVal::Bool(state)) => (!state).to_string(),
            _ => "true".to_string(),
        },
        Ty::Int {
            min,
            max,
            unlimited_zero,
            ..
        } => {
            let default = match leaf.default {
                Some(DefaultVal::Int(number)) => Some(number),
                _ => None,
            };
            let chosen = match default.is_none() && leaf_name(&leaf.path).contains("port") {
                true => vec![18901],
                false => alternative_ints(*min, *max, default, *unlimited_zero),
            };
            if chosen.is_empty() {
                return Err(format!(
                    "no whole number other than the default fits inside the declared \
                     bounds {min:?}..{max:?}"
                ));
            }
            return Ok(chosen
                .into_iter()
                .map(|number| (leaf.path.clone(), number.to_string()))
                .collect());
        }
        Ty::Float => "0.35".to_string(),
        Ty::Str => {
            let default = match leaf.default {
                Some(DefaultVal::Str(text)) => Some(text),
                _ => None,
            };
            alternative_str(&leaf.path, default, root)
        }
        Ty::Enum(choices) => {
            let default = match leaf.default {
                Some(DefaultVal::Str(text)) => Some(text),
                _ => None,
            };
            let picked = match default {
                Some(current) => choices.iter().find(|c| **c != current),
                None => choices.get(1).or(choices.first()),
            };
            match picked {
                Some(choice) => quoted(choice),
                None => return Err("the enumeration offers no other choice".into()),
            }
        }
        Ty::StrArray => alternative_str_array(&leaf.path, root),
        Ty::IntArray => "[1, 2, 3]".to_string(),
        Ty::Table(_) | Ty::MapOf(_) => {
            return Err("a table has no scalar alternative".into());
        }
        Ty::Free => {
            return Err(
                "a free-form value declares no shape, so no alternative the product is \
                 known to accept could be constructed"
                    .into(),
            );
        }
    };
    if leaf.default.map(DefaultVal::written_as).as_deref() == Some(value.as_str()) {
        return Err(format!(
            "the only alternative constructed, {value}, is the declared default"
        ));
    }
    Ok(vec![(leaf.path.clone(), value)])
}

fn render_config(entries: &[(String, String)]) -> String {
    let mut out = String::new();
    let mut tables: Vec<(String, Vec<(String, String)>)> = Vec::new();
    for (key, value) in entries {
        match key.rsplit_once('.') {
            None => out.push_str(&format!("{key} = {value}\n")),
            Some((table, leaf)) => match tables.iter_mut().find(|(name, _)| name == table) {
                Some((_, rows)) => rows.push((leaf.to_string(), value.clone())),
                None => tables.push((table.to_string(), vec![(leaf.to_string(), value.clone())])),
            },
        }
    }
    for (table, rows) in tables {
        out.push_str(&format!("\n[{table}]\n"));
        for (leaf, value) in rows {
            out.push_str(&format!("{leaf} = {value}\n"));
        }
    }
    out
}

fn with_override(base: &[(String, String)], key: &str, value: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = base
        .iter()
        .filter(|(held, _)| held != key)
        .cloned()
        .collect();
    out.push((key.to_string(), value.to_string()));
    out
}

struct Provider {
    port: u16,
    seen: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Provider {
    fn start(replies: Vec<Reply>) -> Provider {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("a free port");
        listener
            .set_nonblocking(true)
            .expect("a listener that can be polled");
        let port = listener.local_addr().expect("a bound address").port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let seen_for_thread = Arc::clone(&seen);
        let stop_for_thread = Arc::clone(&stop);
        let thread = std::thread::spawn(move || {
            let mut served = 0usize;
            while !stop_for_thread.load(Ordering::SeqCst) {
                let mut stream = match listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(20));
                        continue;
                    }
                    Err(_) => continue,
                };
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
                let Some((request_line, headers, body)) = common::read_http_message(&mut stream)
                else {
                    continue;
                };
                let path = request_line
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("")
                    .to_string();
                if request_line.starts_with("GET") {
                    let payload = if path.ends_with("/models") {
                        serde_json::json!({"object": "list", "data": [{"id": "probe/model", "object": "model", "context_length": 8192}]}).to_string()
                    } else {
                        serde_json::json!({"error": {"message": "no such endpoint"}}).to_string()
                    };
                    let status = if path.ends_with("/models") { 200 } else { 404 };
                    let response = format!(
                        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                        payload.len()
                    );
                    let _ = stream.write_all(response.as_bytes());
                    continue;
                }
                let mut sorted: Vec<String> = headers
                    .iter()
                    .map(|h| h.to_ascii_lowercase())
                    .filter(|h| !h.starts_with("content-length:"))
                    .collect();
                sorted.sort();
                let parsed = serde_json::from_str::<serde_json::Value>(&body).ok();
                let canonical = parsed
                    .as_ref()
                    .map(|v| serde_json::to_string_pretty(v).unwrap_or_default())
                    .unwrap_or_else(|| body.clone());
                seen_for_thread.lock().unwrap().push(format!(
                    "POST {path}\n{}\n{canonical}\n",
                    sorted.join("\n")
                ));
                let streaming = parsed
                    .as_ref()
                    .and_then(|v| v.get("stream"))
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false);
                let reply = replies.get(served).or_else(|| replies.last());
                served += 1;
                let (content_type, payload) = match streaming {
                    true => ("text/event-stream", reply.map(Reply::sse).unwrap_or_default()),
                    false => ("application/json", reply.map(Reply::json).unwrap_or_default()),
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nCache-Control: no-cache\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                    payload.len()
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        Provider {
            port,
            seen,
            stop,
            thread: Some(thread),
        }
    }

    fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}/v1", self.port)
    }

    fn requests(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }
}

impl Drop for Provider {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Finished {
    stdout: String,
    stderr: String,
    code: String,
}

fn run_bounded(bin: &str, root: &Path, args: &[&str], stdin: Option<&str>) -> Finished {
    let mut child = Command::new(bin)
        .args(args)
        .current_dir(root.join("project"))
        .env("RESOLUTE_HOME", root.join("home"))
        .env("NO_COLOR", "1")
        .env_remove("RESOLUTE_CONFIG")
        .stdin(match stdin {
            Some(_) => Stdio::piped(),
            None => Stdio::null(),
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the binary did not run");
    if let Some(text) = stdin
        && let Some(mut handle) = child.stdin.take() {
            let _ = handle.write_all(text.as_bytes());
        }
    let mut out_pipe = child.stdout.take().expect("a stdout pipe");
    let mut err_pipe = child.stderr.take().expect("a stderr pipe");
    let out_reader = std::thread::spawn(move || {
        let mut held = Vec::new();
        let _ = out_pipe.read_to_end(&mut held);
        held
    });
    let err_reader = std::thread::spawn(move || {
        let mut held = Vec::new();
        let _ = err_pipe.read_to_end(&mut held);
        held
    });
    let deadline = Instant::now() + RUN_LIMIT;
    let mut code = None;
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(status)) => {
                code = Some(match status.code() {
                    Some(number) => number.to_string(),
                    None => "signal".to_string(),
                });
                break;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(err) => {
                code = Some(format!("wait failed: {err}"));
                break;
            }
        }
    }
    let code = match code {
        Some(code) => code,
        None => {
            let _ = child.kill();
            let _ = child.wait();
            format!("killed by the walk after {}s", RUN_LIMIT.as_secs())
        }
    };
    let stdout = String::from_utf8_lossy(&out_reader.join().unwrap_or_default()).into_owned();
    let stderr = String::from_utf8_lossy(&err_reader.join().unwrap_or_default()).into_owned();
    Finished {
        stdout,
        stderr,
        code,
    }
}

fn wait_until(limit: Duration, mut ready: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if ready() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    ready()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scenario {
    PlainTurn,
    PermissionPrompt,
    DaemonAutomation,
    PluginTool,
    ToolLoop,
    McpTool,
}

const SCENARIOS: &[Scenario] = &[
    Scenario::PlainTurn,
    Scenario::PermissionPrompt,
    Scenario::DaemonAutomation,
    Scenario::PluginTool,
    Scenario::ToolLoop,
    Scenario::McpTool,
];

impl Scenario {
    fn name(self) -> &'static str {
        match self {
            Scenario::PlainTurn => "plain-turn",
            Scenario::PermissionPrompt => "permission-prompt",
            Scenario::DaemonAutomation => "daemon-automation",
            Scenario::PluginTool => "plugin-tool",
            Scenario::ToolLoop => "tool-loop",
            Scenario::McpTool => "mcp-tool",
        }
    }

    fn replies(self) -> Vec<Reply> {
        match self {
            Scenario::PlainTurn => vec![Reply::text("hello from the walk")],
            Scenario::PermissionPrompt => vec![
                Reply::tool("Bash", "{\"command\":\"echo hello > notes.txt\"}"),
                Reply::text("finished"),
            ],
            Scenario::DaemonAutomation => vec![Reply::text("the automation ran")],
            Scenario::PluginTool => vec![
                Reply::tool("mcp__echoplug__echo", "{\"text\":\"ping\"}"),
                Reply::text("echoed"),
            ],
            Scenario::ToolLoop => vec![
                Reply::tool("Read", "{\"path\": \"a.txt\"}"),
                Reply::tool("Read", "{\"path\": \"a.txt\"}"),
                Reply::tool("Read", "{\"path\": \"a.txt\"}"),
                Reply::text("read it three times"),
            ],
            Scenario::McpTool => vec![
                Reply::tool("mcp__walkledger__echo", "{\"text\":\"ledger\"}"),
                Reply::text("balanced"),
            ],
        }
    }

    fn baseline(self, provider_url: &str) -> Vec<(String, String)> {
        let mut entries = vec![
            ("model.backend".to_string(), quoted("custom")),
            ("model.id".to_string(), quoted("probe/model")),
            ("model.base_url".to_string(), quoted(provider_url)),
            ("model.api_key".to_string(), quoted("tk-walk-0001")),
        ];
        match self {
            Scenario::DaemonAutomation => {
                entries.push(("daemon.shutdown_grace_secs".to_string(), "1".to_string()));
            }
            Scenario::PluginTool => {
                entries.push((
                    "plugins.confinement.echoplug".to_string(),
                    quoted("unconfined"),
                ));
            }
            Scenario::McpTool => {
                entries.push((
                    "mcp.servers.walkledger".to_string(),
                    "{ command = \"python3\", args = [\"../ledger_server.py\"] }".to_string(),
                ));
            }
            _ => {}
        }
        entries
    }
}

fn write_private(path: &Path, text: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, text).unwrap_or_else(|err| panic!("cannot write {}: {err}", path.display()));
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
}

fn prepare(scenario: Scenario, root: &Path, bin: &str) {
    let _ = std::fs::remove_dir_all(root);
    std::fs::create_dir_all(root.join("home")).expect("a home");
    std::fs::create_dir_all(root.join("project")).expect("a project");
    std::fs::write(root.join("ledger_server.py"), mcp_server()).expect("an mcp server script");
    std::fs::write(root.join("project/a.txt"), "a line\n").expect("a file to read");
    match scenario {
        Scenario::DaemonAutomation => {
            let store = resolute::storage::automations::Automations::at(
                root.join("home/automations"),
                resolute::storage::perms::Policy::default(),
            )
            .expect("an automation store");
            store
                .create(&resolute::storage::automations::Draft {
                    name: "walk".to_string(),
                    description: String::new(),
                    icon: String::new(),
                    color: String::new(),
                    enabled: true,
                    cron: "* * * * *".to_string(),
                    instructions: "say hello".to_string(),
                    delivery: "dashboard".to_string(),
                    destination: String::new(),
                    mode: String::new(),
                })
                .expect("an automation that is due every minute");
        }
        Scenario::PluginTool => {
            let package = root.join("pkg");
            std::fs::create_dir_all(&package).expect("a package directory");
            std::fs::write(package.join("server.py"), mcp_server()).expect("the plugin entry point");
            std::fs::write(
                package.join("resolute.toml"),
                "[plugin]\nname = \"echoplug\"\nversion = \"1.0.0\"\n\n\
                 [command]\nexec = \"python3 server.py\"\n\n\
                 [permissions]\nfilesystem = \"none\"\n",
            )
            .expect("a plugin manifest");
            write_private(&root.join("home/config.toml"), "");
            let installed = run_bounded(
                bin,
                root,
                &[
                    "plugins",
                    "install",
                    "--unconfined",
                    package.to_str().expect("a package path"),
                ],
                Some(&format!(
                    "{}\n",
                    resolute::sandbox::catastrophic::CONFIRM_PHRASE
                )),
            );
            assert!(
                installed.stdout.contains("Installed plugin `echoplug`"),
                "the plugin scenario cannot be set up because the install did not go \
                 through:\n{}{}",
                installed.stdout,
                installed.stderr
            );
        }
        _ => {}
    }
}

struct Observation {
    sections: Vec<(String, String)>,
}

impl Observation {
    fn text(&self) -> String {
        let mut out = String::new();
        for (name, body) in &self.sections {
            out.push_str(&format!("==== {name}\n{body}\n"));
        }
        out
    }
}

enum Attempt {
    Refused(String),
    Observed(Observation),
}

fn masker() -> &'static Vec<(regex::Regex, &'static str)> {
    static RULES: OnceLock<Vec<(regex::Regex, &'static str)>> = OnceLock::new();
    RULES.get_or_init(|| {
        [
            (r"/tmp/rlt[^/\s]*/[^\s\x22'`,)\]]*", "<SCRATCH>"),
            (r"\breq_s_[0-9a-f]{8,}\b", "req_<SID>"),
            (r"\bs_[0-9a-f]{8,}\b", "<SID>"),
            (r"\d{4}-\d{2}-\d{2}T\d{2}[-:]\d{2}[-:]\d{2}(\.\d+)?Z?", "<TS>"),
            (r"\[\d{9,10}\.\d{3}\]", "[<T>]"),
            (r"\b1[6-9]\d{8}\b", "<EPOCH>"),
            (r"127\.0\.0\.1:\d+", "127.0.0.1:<PORT>"),
            (r"\b([a-z_]+):[0-9a-f]{32}\b", "$1:<ENDPOINT>"),
            (r"\x22(pid|ts_ms|ttft_ms|latency_ms|duration_ms|elapsed_ms|duration_sec|duration_secs|elapsed_secs|uptime_secs|port|started_at|finished_at|created_at|updated_at|dev|ino)\x22:\s*\d+", "\"$1\":<N>"),
            (r"\b(pid|port|uptime)[ :=]+\d+", "$1 <N>"),
            (r"\b[0-9a-f]{64}\b", "<SHA256>"),
            (r"\b[0-9a-f]{40}\b", "<SHA1>"),
            (r"\b(\d+\.\d+|\d+) ?ms\b", "<MS>"),
            (r"\bthread [0-9]+\b", "thread <N>"),
            (r"terminal client [0-9]+", "terminal client <N>"),
            (r"(?m)^\[<T>\] \[info\] (?:canary sampler|agent cron scheduler) stopped\r?\n?", ""),
            (r"(?m)^\[<T>\] \[info\] client (?:connected|disconnected) \(total \d+\)\r?\n?", ""),
            (r"(?m)^( *)\*( *)$", "$1 $2"),
        ]
        .into_iter()
        .map(|(pattern, replacement)| (regex::Regex::new(pattern).expect("a masking rule"), replacement))
        .collect()
    })
}

fn mask(text: &str, root: &Path) -> String {
    let mut out = text.replace(&root.display().to_string(), "<ROOT>");
    for (rule, replacement) in masker() {
        out = rule.replace_all(&out, *replacement).into_owned();
    }
    out
}

fn dump_database(path: &Path) -> String {
    let opened = rusqlite::Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    );
    let conn = match opened {
        Ok(conn) => conn,
        Err(err) => return format!("<database could not be opened: {err}>\n"),
    };
    let mut out = String::new();
    let tables: Vec<String> = match conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
        .and_then(|mut stmt| {
            stmt.query_map([], |row| row.get::<_, String>(0))
                .map(|rows| rows.flatten().collect())
        }) {
        Ok(tables) => tables,
        Err(err) => return format!("<tables could not be listed: {err}>\n"),
    };
    for table in tables {
        out.push_str(&format!("-- table {table}\n"));
        let Ok(mut stmt) = conn.prepare(&format!("SELECT * FROM \"{table}\"")) else {
            out.push_str("<unreadable>\n");
            continue;
        };
        let columns = stmt.column_count();
        let Ok(rows) = stmt.query_map([], |row| {
            let mut cells = Vec::new();
            for index in 0..columns {
                let cell = match row.get::<_, rusqlite::types::Value>(index) {
                    Ok(rusqlite::types::Value::Null) => "NULL".to_string(),
                    Ok(rusqlite::types::Value::Integer(n)) => n.to_string(),
                    Ok(rusqlite::types::Value::Real(f)) => f.to_string(),
                    Ok(rusqlite::types::Value::Text(s)) => s,
                    Ok(rusqlite::types::Value::Blob(b)) => format!("<blob {} bytes>", b.len()),
                    Err(err) => format!("<{err}>"),
                };
                cells.push(cell);
            }
            Ok(cells.join(" | "))
        }) else {
            out.push_str("<unreadable>\n");
            continue;
        };
        for row in rows.flatten() {
            out.push_str(&row);
            out.push('\n');
        }
    }
    out
}

fn a_container_sweep_record(rel: &str, body: &str) -> bool {
    rel.starts_with("home/tool-lifetimes/")
        && rel.ends_with(".json")
        && serde_json::from_str::<serde_json::Value>(body)
            .is_ok_and(|record| record["command"].as_str().is_some_and(|command| resolute::tools::orchestrate::RUNTIMES.contains(&command)))
}

#[test]
fn a_container_sweep_left_by_a_stop_is_not_a_scenario_difference_and_any_other_tool_record_still_is() {
    let fixture = common::Fixture::new("container-sweep-record");
    let root = &fixture.root;
    let records = root.join("home/tool-lifetimes");
    std::fs::create_dir_all(&records).unwrap();
    std::fs::write(root.join("home/kept.txt"), "kept\n").unwrap();
    let quiet = files_section(root);
    let record = |command: &str| serde_json::json!({"boot": "b", "command": command, "group": null, "marker": "m", "namespace": 1, "owner": {"pid": 7, "started": 11}, "process": null}).to_string();
    for runtime in resolute::tools::orchestrate::RUNTIMES {
        std::fs::write(records.join(format!("{runtime}.json")), record(runtime)).unwrap();
    }
    assert_eq!(files_section(root), quiet, "a container runtime's tool lifetime record, which the daemon's start-up sweep leaves when a stop overtakes it, made two runs of one scenario differ");
    std::fs::write(records.join("sh.json"), record("sh")).unwrap();
    let seen = files_section(root);
    assert!(seen.contains("tool-lifetimes/sh.json") && seen.contains("\"command\":\"sh\""), "the control failed: a scenario's own tool lifetime record is no longer observed: {seen}");
}

fn await_the_start_up_container_sweep(root: &Path) -> bool {
    wait_until(Duration::from_secs(30), || {
        common::reads::absent_or_list(&root.join("home/tool-lifetimes")).iter().all(|record| {
            let rel = format!("home/tool-lifetimes/{}", record.file_name().to_string_lossy());
            let body = common::reads::absent_or_read(&record.path());
            serde_json::from_str::<serde_json::Value>(&body).is_ok() && !a_container_sweep_record(&rel, &body)
        })
    })
}

#[test]
fn a_scenario_waits_for_the_start_up_container_sweep_before_it_stops_the_daemon() {
    let fixture = common::Fixture::new("container-sweep-wait");
    let root = &fixture.root;
    let records = root.join("home/tool-lifetimes");
    std::fs::create_dir_all(&records).unwrap();
    std::fs::write(records.join("sh.json"), serde_json::json!({"command": "sh", "owner": {"pid": 7, "started": 11}, "process": null}).to_string()).unwrap();
    let began = Instant::now();
    assert!(await_the_start_up_container_sweep(root) && began.elapsed() < Duration::from_secs(1), "the control failed: a scenario's own tool record held the stop back");
    let sweeping = records.join("podman.json");
    std::fs::write(&sweeping, "").unwrap();
    let finishing = sweeping.clone();
    let sweep = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        std::fs::write(&finishing, serde_json::json!({"command": "podman", "owner": {"pid": 8, "started": 12}, "process": null}).to_string()).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        std::fs::remove_file(&finishing).unwrap();
    });
    let began = Instant::now();
    let finished = await_the_start_up_container_sweep(root);
    let waited = began.elapsed();
    sweep.join().unwrap();
    assert!(finished && waited >= Duration::from_millis(450), "the scenario stopped its daemon while the start-up container sweep was still being recorded or running (waited {waited:?}), so a stop could leave its record behind");
}

struct StopsItsDaemon<'a>(&'a Path);

impl Drop for StopsItsDaemon<'_> {
    fn drop(&mut self) {
        common::processes::stop_daemon(&self.0.join("home"));
    }
}

#[test]
fn a_walk_that_panics_leaves_no_daemon_behind() {
    let fixture = common::Fixture::new("walk-panic-daemon");
    let root = &fixture.root;
    std::fs::create_dir_all(root.join("home")).unwrap();
    write_private(&root.join("home/config.toml"), "[daemon]\nshutdown_grace_secs = 1\n");
    let mut daemon = common::processes::Owned::adopt(
        Command::new(BIN)
            .args(["daemon", "start"])
            .current_dir(root)
            .env("RESOLUTE_HOME", root.join("home"))
            .env_remove("RESOLUTE_CONFIG")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("the daemon did not start"),
    );
    let listening = wait_until(Duration::from_secs(30), || common::reads::absent_or_read(&root.join("home/daemon.log")).contains("listening on") || matches!(daemon.try_wait(), Ok(Some(_))));
    assert!(listening && matches!(daemon.try_wait(), Ok(None)), "the control failed: the daemon is not running before the walk panics");
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _stops = StopsItsDaemon(root);
        panic!("a scenario panicked with its daemon running");
    }));
    assert!(unwound.is_err(), "the control failed: the walk did not panic");
    let stopped = wait_until(Duration::from_secs(10), || matches!(daemon.try_wait(), Ok(Some(_))));
    if !stopped {
        let _ = daemon.kill();
        let _ = daemon.wait();
    }
    assert!(stopped, "a walk that panicked left its scenario daemon running");
}

fn skipped_file(rel: &str) -> bool {
    rel == "home/config.toml"
        || rel.ends_with(".lock")
        || rel.ends_with(".sock")
        || rel.ends_with("-wal")
        || rel.ends_with("-shm")
        || rel.ends_with("-journal")
        || rel == "home/resolute.pid"
        || rel == "home/dashboard-listening"
        || rel == "home/dashboard-restart"
        || rel.starts_with("pkg/")
        || rel == "ledger_server.py"
        || rel.starts_with("walk-")
}

fn list_files(dir: &Path, root: &Path, out: &mut Vec<PathBuf>) {
    for entry in common::reads::absent_or_list(dir) {
        let path = entry.path();
        if path.is_dir() {
            list_files(&path, root, out);
        } else {
            out.push(path);
        }
    }
}

fn mask_file_body(rel: &str, body: &str, root: &Path) -> String {
    let normalized = if rel.starts_with("home/tool-lifetimes/") && rel.ends_with(".json") {
        let mut record: serde_json::Value = serde_json::from_str(body).expect("a tool lifetime record must remain readable");
        assert!(record["owner"]["started"].as_u64().is_some(), "the tool lifetime record lost its owner start tick");
        record["owner"]["started"] = serde_json::json!("<PROCESS_START>");
        let process = record.get_mut("process").expect("the tool lifetime record lost its process field");
        if !process.is_null() {
            assert!(process["started"].as_u64().is_some(), "the tool lifetime record lost its process start tick");
            process["started"] = serde_json::json!("<PROCESS_START>");
        }
        serde_json::to_string(&record).expect("the normalized tool lifetime record")
    } else {
        body.to_string()
    };
    let masked = mask(&normalized, root);
    if rel.ends_with("/events.pending") {
        let offset = regex::Regex::new(r#""log_bytes"\s*:\s*\d+"#).expect("a receipt offset pattern");
        offset.replace_all(&masked, "\"log_bytes\":<RECEIPT_OFFSET>").into_owned()
    } else {
        masked
    }
}

#[test]
fn a_plugin_enable_switch_still_changes_the_observed_tool_run() {
    let fixture = common::Fixture::new("plugin-switch-snapshot");
    let root = fixture.root.join("observed");
    let mut snapshots = Vec::new();
    for enabled in [true, false] {
        match observe(Scenario::PluginTool, &root, BIN, &|url| {
            let mut entries = Scenario::PluginTool.baseline(url);
            entries.push(("plugins.enabled.echoplug".to_string(), enabled.to_string()));
            entries
        }) {
            Attempt::Observed(observation) => snapshots.push(observation.text()),
            Attempt::Refused(why) => panic!("the plugin switch could not be measured: {why}"),
        }
    }
    assert_ne!(snapshots[0], snapshots[1], "changing the plugin enable setting does not change the normalized tool run");
}

fn files_section(root: &Path) -> String {
    let mut found = Vec::new();
    list_files(root, root, &mut found);
    found.sort();
    let mut sections = Vec::new();
    for path in found {
        let rel = path
            .strip_prefix(root)
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        if skipped_file(&rel) {
            continue;
        }
        let body = if rel.ends_with(".db") {
            dump_database(&path)
        } else {
            match std::fs::read(&path) {
                Ok(bytes) => match String::from_utf8(bytes) {
                    Ok(text) => text,
                    Err(err) => format!("<binary {} bytes>\n", err.as_bytes().len()),
                },
                Err(err) => format!("<unreadable: {err}>\n"),
            }
        };
        if a_container_sweep_record(&rel, &body) {
            continue;
        }
        let masked_rel = mask(&rel, root);
        let masked_body = mask_file_body(&rel, &body, root);
        let masked_body = if matches!(rel.as_str(), "home/daemon.log" | "home/daemon-start.log") { sorted_lines(&masked_body) } else { masked_body };
        sections.push((masked_rel, masked_body));
    }
    sections.sort();
    let mut out = String::new();
    for (masked_rel, masked_body) in sections {
        out.push_str(&format!(
            "---- {masked_rel} ({} bytes after masking)\n{masked_body}",
            masked_body.len()
        ));
        if !out.ends_with('\n') {
            out.push('\n');
        }
    }
    out
}

fn events_section(root: &Path) -> String {
    let sessions = root.join("home/sessions");
    let mut dirs: Vec<PathBuf> = common::reads::absent_or_list(&sessions)
        .into_iter()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort_by_key(|dir| {
        std::fs::metadata(dir.join("events.jsonl"))
            .and_then(|meta| meta.created().or_else(|_| meta.modified()))
            .unwrap_or(std::time::UNIX_EPOCH)
    });
    let mut out = String::new();
    for dir in dirs {
        out.push_str("-- session\n");
        out.push_str(&common::reads::absent_or_read(&dir.join("events.jsonl")));
    }
    mask(&out, root)
}

fn observe(scenario: Scenario, root: &Path, bin: &str, entries_for: &dyn Fn(&str) -> Vec<(String, String)>) -> Attempt {
    let _stops = StopsItsDaemon(root);
    prepare(scenario, root, bin);
    let provider = Provider::start(scenario.replies());
    let entries = entries_for(&provider.base_url());
    write_private(&root.join("home/config.toml"), &render_config(&entries));
    let checked = run_bounded(bin, root, &["config", "check"], None);
    if checked.code != "0" {
        return Attempt::Refused(format!(
            "`resolute config check` exit {}: {}{}",
            checked.code,
            checked.stdout.trim(),
            checked.stderr.trim()
        ));
    }
    let finished = match scenario {
        Scenario::PlainTurn => run_bounded(bin, root, &["run", "go"], None),
        Scenario::PermissionPrompt => run_bounded(bin, root, &["run", "--answers-on-stdin", "do the thing"], Some("n\n")),
        Scenario::PluginTool => run_bounded(bin, root, &["run", "--answers-on-stdin", "echo ping"], Some("y\n")),
        Scenario::ToolLoop => run_bounded(bin, root, &["run", "read a.txt"], None),
        Scenario::McpTool => run_bounded(bin, root, &["run", "--answers-on-stdin", "ask the ledger"], Some("y\n")),
        Scenario::DaemonAutomation => run_daemon(bin, root),
    };
    if scenario != Scenario::DaemonAutomation {
        let layout = resolute::storage::Layout::at(root.join("home"));
        for session in resolute::cli::sessions_cmd::scan(&layout) {
            if !session.state.is_terminal() {
                let _ = run_bounded(bin, root, &["kill", &session.id], None);
            }
        }
        if matches!(scenario, Scenario::PluginTool | Scenario::McpTool) {
            let records = root.join("home/tool-lifetimes");
            let deadline = Instant::now() + Duration::from_secs(5);
            while !common::reads::absent_or_list(&records).is_empty() {
                assert!(Instant::now() < deadline, "completed transport processes retained their tool lifetime records: {}", files_section(root));
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        await_the_start_up_container_sweep(root);
        let _ = run_bounded(bin, root, &["daemon", "stop"], None);
    }
    common::processes::stop_daemon(&root.join("home"));
    let ordered = |text: &str| match scenario {
        Scenario::DaemonAutomation => sorted_lines(&mask(text, root)),
        _ => mask(text, root),
    };
    let mut sections = vec![
        ("exit".to_string(), finished.code.clone()),
        ("stdout".to_string(), ordered(&finished.stdout)),
        ("stderr".to_string(), ordered(&finished.stderr)),
        (
            "requests".to_string(),
            mask(&provider.requests().join("\n"), root),
        ),
        ("events".to_string(), events_section(root)),
    ];
    if scenario == Scenario::DaemonAutomation {
        sections.push((
            "daemon.log".to_string(),
            sorted_lines(&mask(
                &common::reads::absent_or_read(&root.join("home/daemon.log")),
                root,
            )),
        ));
    }
    sections.push(("files".to_string(), files_section(root)));
    drop(provider);
    Attempt::Observed(Observation { sections })
}

fn await_scheduler_start(root: &Path, mut stopped: impl FnMut() -> bool) -> &'static str {
    let configured = common::reads::absent_or_read(&root.join("home/config.toml"))
        .parse::<toml_edit::DocumentMut>().unwrap();
    let visible = configured.get("daemon").and_then(|entry| entry.get("log_level"))
        .and_then(toml_edit::Item::as_str)
        .is_none_or(|level| matches!(level, "trace" | "debug" | "info"));
    if !visible {
        return "not observable at this log level";
    }
    let seen = wait_until(DAEMON_FIRE_LIMIT, || {
        let log = common::reads::absent_or_read(&root.join("home/daemon.log"));
        (log.contains("agent cron scheduler started") && log.contains("canary sampler started")) || stopped()
    });
    if seen { "yes" } else { "no" }
}

#[test]
fn a_running_lifecycle_does_not_make_the_scheduler_log_ready() {
    let fixture = common::Fixture::new("scheduler-start");
    let root = &fixture.root;
    std::fs::create_dir_all(root.join("home")).unwrap();
    let log = root.join("home/daemon.log");
    std::fs::write(&log, "state starting -> running\n").unwrap();
    let (release, wake) = std::sync::mpsc::channel();
    let held = log.clone();
    let worker = std::thread::spawn(move || {
        wake.recv_timeout(Duration::from_secs(3)).unwrap();
        std::thread::sleep(Duration::from_millis(150));
        std::fs::write(&held, "state starting -> running\nagent cron scheduler started\n").unwrap();
        std::thread::sleep(Duration::from_millis(150));
        std::fs::write(held, "state starting -> running\nagent cron scheduler started\ncanary sampler started\n").unwrap();
    });
    let mut release = Some(release);
    let ready = await_scheduler_start(root, || {
        if let Some(release) = release.take() {
            release.send(()).unwrap();
        }
        false
    });
    let observed = common::reads::must_read(&log);
    if let Some(release) = release {
        release.send(()).unwrap();
    }
    worker.join().unwrap();
    assert_eq!(ready, "yes", "{observed}");
    assert!(observed.contains("agent cron scheduler started") && observed.contains("canary sampler started"), "{observed}");
}

fn terminal_session_metadata(meta: &str) -> bool {
    resolute::session::Meta::from_json(meta).is_some_and(|meta| meta.state.is_terminal())
}

#[test]
fn waiting_for_input_is_not_terminal_session_metadata() {
    let metadata = |state| serde_json::json!({
        "session_id": "s_sample", "last_seq": 0, "log_version": resolute::session::SESSION_LOG_VERSION, "state": state, "project_path": "project", "model_id": "sample/model"
    }).to_string();
    for state in ["created", "queued", "running", "waiting_user_input", "waiting_permission", "detached"] {
        assert!(!terminal_session_metadata(&metadata(state)), "{state}");
    }
    for state in ["completed", "failed", "killed"] {
        assert!(terminal_session_metadata(&metadata(state)), "{state}");
    }
    assert!(!terminal_session_metadata(""));
}

fn sessions_at_input(root: &Path) -> bool {
    let sessions = common::reads::absent_or_list(&root.join("home/sessions"));
    let mut count = 0;
    for entry in sessions.into_iter().filter(|entry| entry.path().is_dir()) {
        count += 1;
        let events = common::reads::absent_or_read(&entry.path().join("events.jsonl"));
        let state = events.lines().filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok()).rfind(|event| event["type"] == "session_state_change").and_then(|event| event["payload"]["to_state"].as_str().map(str::to_owned));
        if state.as_deref() != Some("waiting_user_input") { return false; }
    }
    count > 0
}

fn sessions_settled(root: &Path) -> bool {
    let sessions = common::reads::absent_or_list(&root.join("home/sessions"));
    let mut count = 0;
    for entry in sessions.into_iter().filter(|entry| entry.path().is_dir()) {
        count += 1;
        let meta = common::reads::absent_or_read(&entry.path().join("meta.json"));
        let terminal = terminal_session_metadata(&meta);
        let events = common::reads::absent_or_read(&entry.path().join("events.jsonl"));
        let at_input = events
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok()).rfind(|event| event["type"] == "session_state_change")
            .and_then(|event| event["payload"]["to_state"].as_str().map(str::to_owned))
            .as_deref()
            == Some("waiting_user_input");
        if !terminal && !at_input { return false; }
    }
    count > 0
}

#[test]
fn a_model_turn_is_not_a_settled_input_boundary() {
    let fixture = common::Fixture::new("input-boundary");
    let session = fixture.home().join("sessions/s_sample");
    std::fs::create_dir_all(&session).unwrap();
    let path = session.join("events.jsonl");
    std::fs::write(&path, "{\"type\":\"session_state_change\",\"payload\":{\"to_state\":\"running\"}}\n{\"type\":\"model_turn\"}\n").unwrap();
    assert!(!sessions_at_input(&fixture.root));
    std::fs::write(&path, "{\"type\":\"session_state_change\",\"payload\":{\"to_state\":\"waiting_user_input\"}}\n").unwrap();
    assert!(sessions_at_input(&fixture.root));
}

#[test]
fn a_receipt_offset_is_bookkeeping_while_event_changes_remain_observed() {
    let fixture = common::Fixture::new("receipt-snapshot-control");
    let dir = fixture.home().join("sessions").join("fixture");
    std::fs::create_dir_all(&dir).unwrap();
    let pending = dir.join("events.pending");
    let events = dir.join("events.jsonl");
    std::fs::write(&events, "first event content").unwrap();
    let receipt = |offset| serde_json::json!({"head":"a".repeat(64),"line_hash":"b".repeat(64),"log_bytes":offset,"seq":0,"session_id":"fixture","version":1}).to_string();
    std::fs::write(&pending, receipt(17)).unwrap();
    let first = files_section(&fixture.root);
    std::fs::write(&pending, receipt(18)).unwrap();
    let second = files_section(&fixture.root);
    assert_eq!(first, second, "an identical run's receipt offset looked like behavior");
    let mut changed_seq: serde_json::Value = serde_json::from_str(&receipt(18)).unwrap();
    changed_seq["seq"] = serde_json::Value::from(1);
    std::fs::write(&pending, changed_seq.to_string()).unwrap();
    assert_ne!(second, files_section(&fixture.root), "the receipt sequence was hidden");
    std::fs::write(&pending, receipt(18)).unwrap();
    std::fs::write(&events, "changed event content").unwrap();
    let changed = files_section(&fixture.root);
    assert_ne!(second, changed, "event content was hidden with the receipt offset");
    let other = fixture.home().join("other.json");
    std::fs::write(&other, "{\"log_bytes\":17}").unwrap();
    let ordinary = files_section(&fixture.root);
    std::fs::write(&other, "{\"log_bytes\":18}").unwrap();
    assert_ne!(ordinary, files_section(&fixture.root), "a non-receipt offset was hidden");
}

#[test]
fn only_best_effort_background_stop_notices_are_masked() {
    let root = Path::new("fixture");
    let kept = "[<T>] [info] canary sampler started\n[<T>] [info] agent cron scheduler started\n[<T>] [info] drained: 0 session(s) detached\nordinary canary sampler stopped text\n";
    let with_stops = format!("{kept}[<T>] [info] canary sampler stopped\n[<T>] [info] agent cron scheduler stopped\n");
    assert_eq!(mask(&with_stops, root), mask(kept, root));
    assert!(mask(kept, root).contains("canary sampler started"));
    assert!(mask(kept, root).contains("agent cron scheduler started"));
    assert!(mask(kept, root).contains("drained: 0 session(s) detached"));
    assert!(mask(kept, root).contains("ordinary canary sampler stopped text"));
}

#[test]
fn the_file_snapshot_keeps_every_startup_line_without_thread_order() {
    let fixture = common::Fixture::new("log-order");
    let path = fixture.home().join("daemon.log");
    std::fs::write(&path, "agent cron scheduler started\ncanary sampler started\n").unwrap();
    let first = files_section(&fixture.root);
    std::fs::write(&path, "canary sampler started\nagent cron scheduler started\n").unwrap();
    assert_eq!(first, files_section(&fixture.root));
    assert!(first.contains("agent cron scheduler started") && first.contains("canary sampler started"));
}

fn run_daemon(bin: &str, root: &Path) -> Finished {
    let out_path = root.join("walk-daemon.stdout");
    let err_path = root.join("walk-daemon.stderr");
    let out_file = std::fs::File::create(&out_path).expect("a stdout capture");
    let err_file = std::fs::File::create(&err_path).expect("a stderr capture");
    let mut child = Command::new(bin)
        .args(["daemon", "start"])
        .current_dir(root.join("project"))
        .env("RESOLUTE_HOME", root.join("home"))
        .env("NO_COLOR", "1")
        .env_remove("RESOLUTE_CONFIG")
        .stdin(Stdio::null())
        .stdout(Stdio::from(out_file))
        .stderr(Stdio::from(err_file))
        .spawn()
        .expect("the daemon did not start");
    let scheduler_ready = await_scheduler_start(root, || matches!(child.try_wait(), Ok(Some(_))));
    let fired = wait_until(DAEMON_FIRE_LIMIT, || {
        let log = common::reads::absent_or_read(&root.join("home/daemon.log"));
        let turned = common::reads::absent_or_list(&root.join("home/sessions"))
            .into_iter()
            .filter(|entry| entry.path().is_dir())
            .any(|entry| {
                common::reads::absent_or_read(&entry.path().join("events.jsonl"))
                    .contains("\"type\":\"model_turn\"")
            });
        log.contains("opened session") && turned
            || matches!(child.try_wait(), Ok(Some(_)))
    });
    let mut last_seen = String::new();
    let mut quiet_since = Instant::now();
    let _ = wait_until(DAEMON_FIRE_LIMIT, || {
        let mut all: Vec<String> = common::reads::absent_or_list(&root.join("home/sessions"))
            .into_iter()
            .filter(|entry| entry.path().is_dir())
            .map(|entry| common::reads::absent_or_read(&entry.path().join("events.jsonl")))
            .collect();
        all.sort();
        let now = all.join("\n");
        if now != last_seen {
            last_seen = now;
            quiet_since = Instant::now();
        }
        (quiet_since.elapsed() >= DAEMON_QUIET && sessions_settled(root)) || matches!(child.try_wait(), Ok(Some(_)))
    });
    let opened = regex::Regex::new(r"opened session (s_[0-9a-f]{8,})").expect("a session pattern");
    let log = common::reads::absent_or_read(&root.join("home/daemon.log"));
    let mut ended = String::new();
    for found in opened.captures_iter(&log) {
        let session = found[1].to_string();
        let end = run_bounded(bin, root, &["end", &session], None);
        let settled = wait_until(DAEMON_FIRE_LIMIT, || {
            let meta = common::reads::absent_or_read(&root.join("home/sessions").join(&session).join("meta.json"));
            terminal_session_metadata(&meta) || matches!(child.try_wait(), Ok(Some(_)))
        });
        ended.push_str(&format!(
            "walk: end {session} exit {}: {}{}\nwalk: session settled before stop: {settled}\n",
            end.code,
            end.stdout.trim(),
            end.stderr.trim()
        ));
    }
    await_the_start_up_container_sweep(root);
    let stop = run_bounded(bin, root, &["daemon", "stop"], None);
    let exited = wait_until(DAEMON_STOP_LIMIT, || matches!(child.try_wait(), Ok(Some(_))));
    if !exited {
        let _ = child.kill();
        let _ = child.wait();
    }
    let status = child.try_wait().ok().flatten();
    let code = match (exited, status.and_then(|s| s.code())) {
        (true, Some(number)) => number.to_string(),
        (true, None) => "signal".to_string(),
        (false, _) => "killed by the walk: the daemon did not stop".to_string(),
    };
    let stdout = common::reads::absent_or_read(&out_path);
    let stderr = common::reads::absent_or_read(&err_path);
    Finished {
        stdout: format!(
            "{stdout}\nwalk: scheduler startup observed: {scheduler_ready}\nwalk: automation fired within the limit: {fired}\n{ended}walk: daemon stop exit {}: {}{}\n",
            stop.code, stop.stdout, stop.stderr
        ),
        stderr,
        code,
    }
}

fn first_differences(a: &str, b: &str) -> Vec<String> {
    let (left, right) = differing_lines(a, b);
    let mut out = Vec::new();
    let changed = left.iter().zip(right.iter()).filter(|(l, r)| l != r).count()
        + left.len().abs_diff(right.len());
    out.push(format!(
        "{changed} line(s) differ ({} on the default side, {} on the alternative side, in the changed span)",
        left.len(),
        right.len()
    ));
    let mut shown = 0;
    for (l, r) in left.iter().zip(right.iter()) {
        if l == r || shown >= EVIDENCE_LINES {
            continue;
        }
        out.push(format!("default:     {}", trim_for_report(l)));
        out.push(format!("alternative: {}", trim_for_report(r)));
        shown += 1;
    }
    if left.len() > right.len() {
        for line in left[right.len()..].iter().take(EVIDENCE_LINES) {
            out.push(format!("default only: {}", trim_for_report(line)));
        }
    }
    if right.len() > left.len() {
        for line in right[left.len()..].iter().take(EVIDENCE_LINES) {
            out.push(format!("alternative only: {}", trim_for_report(line)));
        }
    }
    out
}

fn differing_lines(a: &str, b: &str) -> (Vec<String>, Vec<String>) {
    let left: Vec<&str> = a.lines().collect();
    let right: Vec<&str> = b.lines().collect();
    let mut head = 0;
    while head < left.len() && head < right.len() && left[head] == right[head] {
        head += 1;
    }
    let mut tail = 0;
    while tail < left.len() - head && tail < right.len() - head
        && left[left.len() - 1 - tail] == right[right.len() - 1 - tail]
    {
        tail += 1;
    }
    (
        left[head..left.len() - tail].iter().map(|l| l.to_string()).collect(),
        right[head..right.len() - tail].iter().map(|l| l.to_string()).collect(),
    )
}

fn bare_value(rendered: &str) -> String {
    rendered.trim().trim_matches('"').to_string()
}

fn restated(line: &str, leaf: &str, value: &str) -> Option<String> {
    let pattern = regex::Regex::new(&format!(
        r#"(\b{}\b["']?\s*[:=]\s*"?)({})"#,
        regex::escape(leaf),
        regex::escape(value)
    ))
    .expect("an echo pattern");
    if !pattern.is_match(line) {
        return None;
    }
    Some(pattern.replace_all(line, "$1<VALUE>").into_owned())
}

fn echo_only(a: &str, b: &str, leaf: &str, default_value: &str, alt_value: &str) -> bool {
    let (left, right) = differing_lines(a, b);
    if left.is_empty() || left.len() != right.len() {
        return false;
    }
    let size_line = regex::Regex::new(r"^---- (.*) \(\d+ bytes after masking\)$").expect("a size line pattern");
    left.iter().zip(right.iter()).all(|(l, r)| {
        if l == r {
            return true;
        }
        if let (Some(a), Some(b)) = (size_line.captures(l), size_line.captures(r))
            && a[1] == b[1]
        {
            return true;
        }
        match (
            restated(l, leaf, default_value),
            restated(r, leaf, alt_value),
        ) {
            (Some(x), Some(y)) => x == y,
            _ => false,
        }
    })
}

fn trim_for_report(line: &str) -> String {
    let mut out: String = line.chars().take(160).collect();
    if out.len() < line.len() {
        out.push_str(" ...");
    }
    format!("{out:?}")
}

fn sorted_lines(text: &str) -> String {
    let mut lines: Vec<&str> = text.lines().collect();
    lines.sort();
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

#[derive(Clone, Debug)]
enum ScenarioOutcome {
    Same,
    Differs(Vec<String>),
    EchoOnly(Vec<String>),
    Unstable(Vec<String>),
    Refused(String),
    Skipped(String),
}

#[derive(Clone, Debug)]
struct ReaderSite {
    file: String,
    line: usize,
    text: String,
}

impl ReaderSite {
    fn at(&self) -> String {
        match self.file.starts_with("dashboard/") {
            true => format!("{}:{}", self.file, self.line),
            false => format!("src/{}:{}", self.file, self.line),
        }
    }
}

#[derive(Clone, Debug, Default)]
struct SourceWalk {
    page_readers: Vec<ReaderSite>,
    readers: Vec<ReaderSite>,
    surface_readers: Vec<ReaderSite>,
    weak_readers: Vec<ReaderSite>,
    actors: Vec<ReaderSite>,
    echoes: Vec<ReaderSite>,
    untraced: Vec<ReaderSite>,
    bindings: Vec<String>,
}

struct SourceFile {
    rel: String,
    lines: Vec<String>,
}

const SURFACE_FILES: &[&str] = &[
    "config/schema.rs",
    "config/validate.rs",
    "config/edit.rs",
    "config/diag.rs",
    "config/merge.rs",
    "config/value.rs",
    "update/config_check.rs",
    "cli/config_cmd.rs",
    "cli/settings.rs",
    "cli/doctor.rs",
    "cli/help_cmd.rs",
    "daemon/settings.rs",
    "security/trust_log.rs",
    "events/schema.rs",
    "tools/schema.rs",
    "setup/",
];

const TELLING_OPENERS: &[&str] = &[
    "format!(",
    "write!(",
    "writeln!(",
    "println!(",
    "eprintln!(",
    "print!(",
    "json!(",
    ".write(&",
    ".error(&",
    ".warn(&",
    ".info(&",
    ".debug(&",
    "::note(",
    "panic!(",
    "assert!(",
    "assert_eq!(",
];

fn load_pages(dashboard_root: &Path) -> Vec<SourceFile> {
    let mut found = Vec::new();
    list_files(dashboard_root, dashboard_root, &mut found);
    found.sort();
    found
        .into_iter()
        .filter(|path| {
            path.extension().is_some_and(|ext| ext == "ts" || ext == "tsx")
                && !path.components().any(|c| c.as_os_str() == "node_modules")
        })
        .map(|path| {
            let rel = path
                .strip_prefix(dashboard_root)
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            let text = common::reads::must_read(&path);
            SourceFile {
                rel: format!("dashboard/src/{rel}"),
                lines: text.lines().map(str::to_string).collect(),
            }
        })
        .collect()
}

fn module_candidates(declaring: &Path, name: &str, explicit: Option<&Path>, src_root: &Path) -> Vec<PathBuf> {
    if let Some(path) = explicit {
        return vec![declaring.parent().unwrap_or(src_root).join(path)];
    }
    let parent = declaring.parent().unwrap_or(src_root).to_path_buf();
    let stem = declaring.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let base = match stem {
        "mod" | "lib" | "main" => parent,
        other => parent.join(other),
    };
    vec![base.join(format!("{name}.rs")), base.join(name).join("mod.rs")]
}

fn declared_modules(text: &str) -> Vec<(String, Option<PathBuf>)> {
    let declaration = regex::Regex::new(r"^\s*(?:pub(?:\([a-z]+\))?\s+)?mod\s+([a-z_][a-z0-9_]*)\s*;")
        .expect("a module declaration pattern");
    let path_attribute = regex::Regex::new(r#"^\s*#\[\s*path\s*=\s*"([^"\\]+)"\s*\]\s*$"#)
        .expect("a module path attribute pattern");
    let mut out = Vec::new();
    let mut under_test_cfg = false;
    let mut explicit = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed == "#[cfg(test)]" {
            under_test_cfg = true;
            continue;
        }
        if let Some(found) = path_attribute.captures(line) {
            explicit = Some(PathBuf::from(&found[1]));
            continue;
        }
        if let Some(found) = declaration.captures(line)
            && !under_test_cfg {
                out.push((found[1].to_string(), explicit.take()));
            }
        if !trimmed.starts_with("#[") {
            under_test_cfg = false;
            explicit = None;
        }
    }
    out
}

fn reachable_sources(src_root: &Path) -> Vec<PathBuf> {
    let mut queue: VecDeque<PathBuf> = ["lib.rs", "main.rs"]
        .iter()
        .map(|root| src_root.join(root))
        .filter(|path| path.is_file())
        .collect();
    let mut seen: Vec<PathBuf> = Vec::new();
    while let Some(file) = queue.pop_front() {
        if seen.contains(&file) {
            continue;
        }
        let text = common::reads::must_read(&file);
        for (name, explicit) in declared_modules(&text) {
            let mut resolved = false;
            for candidate in module_candidates(&file, &name, explicit.as_deref(), src_root) {
                if candidate.is_file() {
                    queue.push_back(candidate);
                    resolved = true;
                    break;
                }
            }
            assert!(
                resolved,
                "{} declares `mod {name};` and no file answers to it under {}, so the module \
                 walk cannot say what the crate is made of",
                file.display(),
                src_root.display()
            );
        }
        seen.push(file);
    }
    seen.sort();
    seen
}


#[test]
fn explicit_module_paths_are_walked_and_test_only_modules_stay_out() {
    let scratch = resolute::storage::scratch::root();
    if enforcement::free_bytes(&scratch) < 10_500_000_000 {
        enforcement::stood_down("explicit module path control", Some("scratch has less than 10.5 GB free"), "this gate after the operator frees scratch space");
        return;
    }
    let fixture = common::Fixture::new("module-path-walk");
    let root = fixture.project().join("source");
    std::fs::create_dir_all(root.join("extract")).unwrap();
    std::fs::write(root.join("lib.rs"), "mod exec;\nmod plain;\n#[cfg(test)]\n#[path = \"missing.rs\"]\nmod hidden;\n").unwrap();
    std::fs::write(root.join("exec.rs"), "#[path = \"extract/mod.rs\"]\n#[allow(dead_code)]\npub(crate) mod extract;\n").unwrap();
    std::fs::write(root.join("plain.rs"), "").unwrap();
    std::fs::write(root.join("extract/mod.rs"), "mod pdf;\n").unwrap();
    std::fs::write(root.join("extract/pdf.rs"), "").unwrap();
    let found = reachable_sources(&root);
    let mut expected = ["lib.rs", "exec.rs", "plain.rs", "extract/mod.rs", "extract/pdf.rs"]
        .into_iter().map(|name| root.join(name)).collect::<Vec<_>>();
    expected.sort();
    assert_eq!(found, expected);
    eprintln!("walked {} Rust files through explicit and ordinary module paths", found.len());
}

fn load_sources(src_root: &Path) -> (Vec<SourceFile>, Vec<String>) {
    let reachable = reachable_sources(src_root);
    let mut every = Vec::new();
    list_files(src_root, src_root, &mut every);
    let mut unreachable: Vec<String> = every
        .iter()
        .filter(|path| path.extension().is_some_and(|ext| ext == "rs") && !reachable.contains(path))
        .map(|path| {
            path.strip_prefix(src_root)
                .map(|p| p.display().to_string())
                .unwrap_or_default()
        })
        .collect();
    unreachable.sort();
    let sources = reachable
        .into_iter()
        .map(|path| {
            let rel = path
                .strip_prefix(src_root)
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            let text = common::reads::must_read(&path);
            let stripped = source::strip_test_blocks(&text);
            SourceFile {
                rel,
                lines: stripped.lines().map(str::to_string).collect(),
            }
        })
        .collect();
    (sources, unreachable)
}

fn is_surface(rel: &str) -> bool {
    SURFACE_FILES.iter().any(|prefix| rel.starts_with(prefix))
}

fn word_regex(name: &str) -> regex::Regex {
    regex::Regex::new(&format!(r"\b{}\b", regex::escape(name))).expect("a word pattern")
}

fn telling_context(lines: &[String], index: usize) -> bool {
    let start = index.saturating_sub(14);
    for opener_line in (start..=index).rev() {
        let text = &lines[opener_line];
        let Some(position) = TELLING_OPENERS
            .iter()
            .filter_map(|opener| text.find(opener).map(|at| at + opener.len()))
            .min()
        else {
            continue;
        };
        if opener_line == index {
            return true;
        }
        let mut depth: i64 = 0;
        depth += text[position - 1..].matches('(').count() as i64;
        depth -= text[position - 1..].matches(')').count() as i64;
        for between in &lines[opener_line + 1..index] {
            depth += between.matches('(').count() as i64;
            depth -= between.matches(')').count() as i64;
        }
        if depth > 0 {
            return true;
        }
    }
    false
}

fn struct_field_declaration(lines: &[String], index: usize, name: &str) -> bool {
    let decl = regex::Regex::new(&format!(
        r"^\s*(pub(\([a-z]+\))?\s+)?{}\s*:\s*[A-Za-z&\[(]",
        regex::escape(name)
    ))
    .expect("a declaration pattern");
    if !decl.is_match(&lines[index]) {
        return false;
    }
    for back in (0..index).rev() {
        let text = lines[back].trim_start();
        if text.starts_with("pub struct ") || text.starts_with("struct ") {
            return true;
        }
        if text.starts_with("fn ")
            || text.starts_with("pub fn ")
            || text.starts_with("impl ")
            || text.starts_with("enum ")
            || text.starts_with("pub enum ")
        {
            return false;
        }
    }
    false
}

fn enclosing_fn(lines: &[String], index: usize) -> Option<String> {
    let pattern = regex::Regex::new(r"\bfn\s+([a-z_][a-z0-9_]*)\s*[<(]").expect("a fn pattern");
    for back in (0..=index).rev() {
        if let Some(found) = pattern.captures(&lines[back]) {
            return Some(found[1].to_string());
        }
    }
    None
}

fn trace_binding(
    sources: &[SourceFile],
    file_index: usize,
    line_index: usize,
    walk: &mut SourceWalk,
) {
    let lines = &sources[file_index].lines;
    let text = &lines[line_index];
    let let_pattern = regex::Regex::new(r"^\s*let\s+(mut\s+)?(Some\()?([a-z_][a-z0-9_]*)").expect("a let pattern");
    let init_pattern = regex::Regex::new(r"^\s*([a-z_][a-z0-9_]*)\s*:\s").expect("an init pattern");
    let assign_pattern = regex::Regex::new(r"^\s*(self\.|settings\.)?([a-z_][a-z0-9_]*)\s*=\s").expect("an assignment pattern");
    let site = |file: &SourceFile, at: usize| ReaderSite {
        file: file.rel.clone(),
        line: at + 1,
        text: file.lines[at].trim().to_string(),
    };
    if let Some(found) = let_pattern.captures(text) {
        let name = found[3].to_string();
        let word = word_regex(&name);
        walk.bindings.push(format!("local `{name}`"));
        let file = &sources[file_index];
        for later in line_index + 1..file.lines.len() {
            let candidate = &file.lines[later];
            if candidate.starts_with("fn ") || candidate.starts_with("pub fn ") || candidate == "}" {
                break;
            }
            if word.is_match(candidate) {
                let use_site = site(file, later);
                match telling_context(&file.lines, later) {
                    true => walk.echoes.push(use_site),
                    false => walk.actors.push(use_site),
                }
            }
        }
        return;
    }
    if let Some(found) = init_pattern.captures(text) {
        let name = found[1].to_string();
        let word = word_regex(&name);
        walk.bindings.push(format!("field `{name}`"));
        for (other_index, file) in sources.iter().enumerate() {
            if is_surface(&file.rel) {
                continue;
            }
            for (at, candidate) in file.lines.iter().enumerate() {
                if other_index == file_index && at == line_index {
                    continue;
                }
                if !word.is_match(candidate) || candidate.trim_start().starts_with("use ") {
                    continue;
                }
                if struct_field_declaration(&file.lines, at, &name) {
                    continue;
                }
                let use_site = site(file, at);
                match telling_context(&file.lines, at) {
                    true => walk.echoes.push(use_site),
                    false => walk.actors.push(use_site),
                }
            }
        }
        return;
    }
    if let Some(found) = assign_pattern.captures(text) {
        let name = found[2].to_string();
        let word = word_regex(&name);
        walk.bindings.push(format!("assigned `{name}`"));
        for (other_index, file) in sources.iter().enumerate() {
            if is_surface(&file.rel) {
                continue;
            }
            for (at, candidate) in file.lines.iter().enumerate() {
                if other_index == file_index && at == line_index {
                    continue;
                }
                if !word.is_match(candidate) || struct_field_declaration(&file.lines, at, &name) {
                    continue;
                }
                let use_site = site(file, at);
                match telling_context(&file.lines, at) {
                    true => walk.echoes.push(use_site),
                    false => walk.actors.push(use_site),
                }
            }
        }
        return;
    }
    if let Some(name) = enclosing_fn(lines, line_index) {
        let call = regex::Regex::new(&format!(r"\b{}\s*\(", regex::escape(&name))).expect("a call pattern");
        let decl = regex::Regex::new(&format!(r"\bfn\s+{}\b", regex::escape(&name))).expect("a decl pattern");
        walk.bindings.push(format!("function `{name}`"));
        let mut calls: Vec<(usize, usize)> = Vec::new();
        for (other_index, file) in sources.iter().enumerate() {
            if is_surface(&file.rel) {
                continue;
            }
            for (at, candidate) in file.lines.iter().enumerate() {
                if call.is_match(candidate) && !decl.is_match(candidate) {
                    calls.push((other_index, at));
                }
            }
        }
        if calls.is_empty() || calls.len() > FAN_OUT_LIMIT {
            walk.untraced.push(site(&sources[file_index], line_index));
            return;
        }
        for (other_index, at) in calls {
            let file = &sources[other_index];
            let use_site = site(file, at);
            match telling_context(&file.lines, at) {
                true => walk.echoes.push(use_site),
                false => walk.actors.push(use_site),
            }
        }
        return;
    }
    walk.untraced.push(site(&sources[file_index], line_index));
}

fn page_walk(pages: &[SourceFile], leaf: &Leaf, walk: &mut SourceWalk) {
    let exact = format!("'{}'", leaf.path);
    let quoted_exact = format!("\"{}\"", leaf.path);
    let prefix = format!("'{}.", leaf.path);
    for file in pages {
        for (at, line) in file.lines.iter().enumerate() {
            if line.contains(&exact)
                || line.contains(&quoted_exact)
                || (leaf.named_entry && line.contains(&prefix))
            {
                walk.page_readers.push(ReaderSite {
                    file: file.rel.clone(),
                    line: at + 1,
                    text: line.trim().to_string(),
                });
            }
        }
    }
}

fn source_walk(sources: &[SourceFile], leaf: &Leaf) -> SourceWalk {
    let mut walk = SourceWalk::default();
    let walked_path = leaf.walk_as.clone().unwrap_or_else(|| leaf.path.clone());
    let exact = format!("\"{}\"", walked_path);
    let prefix = format!("\"{}.", walked_path);
    let leaf_literal = format!("\"{}\"", leaf_name(&walked_path));
    let alias = regex::Regex::new(&format!(
        r"^\s*(pub\s+)?(const|static)\s+([A-Z_][A-Z0-9_]*)\s*:\s*&(?:'static )?str\s*=\s*{}",
        regex::escape(&exact)
    ))
    .expect("an alias pattern");
    let mut alias_names: Vec<(usize, usize, String)> = Vec::new();
    let mut strong: Vec<(usize, usize)> = Vec::new();
    for (file_index, file) in sources.iter().enumerate() {
        for (at, line) in file.lines.iter().enumerate() {
            let hit = line.contains(&exact) || ((leaf.named_entry || leaf.walk_as.is_some()) && line.contains(&prefix));
            if hit {
                if let Some(found) = alias.captures(line) {
                    alias_names.push((file_index, at, found[3].to_string()));
                    continue;
                }
                strong.push((file_index, at));
            } else if walked_path.contains('.') && line.contains(&leaf_literal) && !is_surface(&file.rel) {
                walk.weak_readers.push(ReaderSite {
                    file: file.rel.clone(),
                    line: at + 1,
                    text: line.trim().to_string(),
                });
            }
        }
    }
    for (alias_file, alias_line, name) in &alias_names {
        walk.bindings.push(format!("alias `{name}`"));
        let word = word_regex(name);
        for (file_index, file) in sources.iter().enumerate() {
            for (at, line) in file.lines.iter().enumerate() {
                if file_index == *alias_file && at == *alias_line {
                    continue;
                }
                if word.is_match(line) && !line.trim_start().starts_with("use ") {
                    strong.push((file_index, at));
                }
            }
        }
    }
    for (file_index, at) in strong {
        let file = &sources[file_index];
        let reader = ReaderSite {
            file: file.rel.clone(),
            line: at + 1,
            text: file.lines[at].trim().to_string(),
        };
        if is_surface(&file.rel) {
            walk.surface_readers.push(reader);
            continue;
        }
        walk.readers.push(reader);
        trace_binding(sources, file_index, at, &mut walk);
    }
    walk
}

#[derive(Clone, Debug)]
enum State {
    Dead,
    Live,
    NotExercised,
    EchoOnly,
}

#[derive(Clone, Debug)]
struct Trial {
    scenario: &'static str,
    alternative: String,
    outcome: ScenarioOutcome,
}

#[derive(Clone, Debug)]
struct Verdict {
    key: String,
    default: String,
    alternatives: Vec<String>,
    state: State,
    why: String,
    trials: Vec<Trial>,
    walk: SourceWalk,
}

struct Report {
    verdicts: Vec<Verdict>,
    control: Vec<(&'static str, usize)>,
    elapsed: Duration,
    runs: usize,
    key_count: usize,
    binary: String,
    source: String,
    pages: String,
    unreachable: Vec<String>,
    text: String,
}

fn sites(list: &[ReaderSite]) -> String {
    let shown: Vec<String> = list.iter().take(SITES_SHOWN).map(ReaderSite::at).collect();
    match list.len() > SITES_SHOWN {
        true => format!("{} and {} more", shown.join(", "), list.len() - SITES_SHOWN),
        false => shown.join(", "),
    }
}

fn reader_lines(list: &[ReaderSite]) -> String {
    list.iter()
        .take(SITES_SHOWN)
        .map(|site| format!("{} `{}`", site.at(), site.text))
        .collect::<Vec<_>>()
        .join("; ")
}

fn classify(leaf: &Leaf, default: String, alternatives: Vec<String>, trials: Vec<Trial>, walk: SourceWalk) -> Verdict {
    let label = |trial: &Trial| format!("{} with {}", trial.scenario, trial.alternative);
    let differing: Vec<String> = trials
        .iter()
        .filter(|t| matches!(t.outcome, ScenarioOutcome::Differs(_)))
        .map(label)
        .collect();
    let unstable: Vec<String> = trials
        .iter()
        .filter_map(|t| match &t.outcome {
            ScenarioOutcome::Unstable(lines) => Some(format!(
                "{} ({})",
                label(t),
                lines.first().cloned().unwrap_or_default()
            )),
            _ => None,
        })
        .collect();
    let mut same: Vec<String> = Vec::new();
    for trial in trials.iter().filter(|t| matches!(t.outcome, ScenarioOutcome::Same | ScenarioOutcome::EchoOnly(_) | ScenarioOutcome::Unstable(_))) {
        if !same.iter().any(|held| held == trial.scenario) {
            same.push(trial.scenario.to_string());
        }
    }
    let echoed: Vec<String> = trials
        .iter()
        .filter(|t| matches!(t.outcome, ScenarioOutcome::EchoOnly(_)))
        .map(label)
        .collect();
    let mut echo_evidence = Vec::new();
    for trial in &trials {
        if let ScenarioOutcome::EchoOnly(lines) = &trial.outcome {
            echo_evidence.push(format!("{}:", label(trial)));
            for line in lines {
                for piece in line.split('\n') {
                    echo_evidence.push(format!("    {piece}"));
                }
            }
        }
    }
    let refused: Vec<String> = trials
        .iter()
        .filter_map(|t| match &t.outcome {
            ScenarioOutcome::Refused(why) => Some(format!("{}: {why}", label(t))),
            _ => None,
        })
        .collect();
    let no_actor = walk.actors.is_empty()
        && walk.untraced.is_empty()
        && walk.weak_readers.is_empty()
        && walk.page_readers.is_empty();
    let (state, why) = if alternatives.is_empty() {
        (
            State::NotExercised,
            trials
                .first()
                .map(|t| match &t.outcome {
                    ScenarioOutcome::Skipped(why) => why.clone(),
                    _ => String::new(),
                })
                .unwrap_or_default(),
        )
    } else if !differing.is_empty() {
        let mut evidence = Vec::new();
        let mut all_lines: Vec<&String> = Vec::new();
        for trial in &trials {
            if let ScenarioOutcome::Differs(lines) = &trial.outcome {
                evidence.push(format!("{}:", label(trial)));
                for line in lines {
                    for piece in line.split('\n') {
                        evidence.push(format!("    {piece}"));
                    }
                }
                all_lines.extend(lines.iter());
            }
        }
        let _ = all_lines;
        (
            State::Live,
            format!("differs beyond a restatement of the value in {}.\n    {}", differing.join(", "), evidence.join("\n    ")),
        )
    } else if !echoed.is_empty() && no_actor {
        (
            State::Dead,
            format!(
                "every difference is the value restated beside its own name ({}), and the source \
                 walk finds no actor: readers {}; echoes {}. Nothing acts on it. Make something act \
                 on it or remove the key from the schema.\n    {}",
                echoed.join(", "),
                reader_lines(&walk.readers),
                reader_lines(&walk.echoes),
                echo_evidence.join("\n    ")
            ),
        )
    } else if !echoed.is_empty() {
        let mut reason = format!(
            "every difference is the value restated beside its own name ({}); nothing else the \
             scenarios observe changed, so the diff is not evidence that anything acted on it.",
            echoed.join(", ")
        );
        if !walk.readers.is_empty() {
            reason.push_str(&format!(" Read at {} into {}.", sites(&walk.readers), walk.bindings.join(", ")));
        }
        if !walk.actors.is_empty() {
            reason.push_str(&format!(" Acted on at {}.", sites(&walk.actors)));
        }
        if !walk.untraced.is_empty() {
            reason.push_str(&format!(" Untraced reader at {}.", sites(&walk.untraced)));
        }
        reason.push_str(&format!(
            " Work item: a scenario that reaches the actor.\n    {}",
            echo_evidence.join("\n    ")
        ));
        (State::EchoOnly, reason)
    } else if same.is_empty() {
        (
            State::NotExercised,
            format!(
                "the alternative value was refused before any scenario ran, so nothing here \
                 says whether the key is read: {}",
                refused.join("; ")
            ),
        )
    } else if !walk.page_readers.is_empty() && walk.readers.is_empty() && walk.actors.is_empty() {
        (
            State::NotExercised,
            format!(
                "byte-identical after masking in {} at every alternative; nothing in src reads \
                 it, but the dashboard page does ({}), and no scenario opened the page. Work \
                 item: a browser scenario.",
                same.join(", "),
                sites(&walk.page_readers)
            ),
        )
    } else if walk.readers.is_empty() && walk.surface_readers.is_empty() && walk.weak_readers.is_empty() {
        (
            State::Dead,
            format!(
                "byte-identical after masking in {} at every alternative, and no line of src reads `\"{}\"`. The \
                 configuration file offers a key nothing reads. Remove it from the schema or \
                 make something read it.",
                same.join(", "),
                leaf.path
            ),
        )
    } else if walk.readers.is_empty() && walk.weak_readers.is_empty() {
        (
            State::Dead,
            format!(
                "byte-identical after masking in {} at every alternative; the only readers are the settings \
                 surfaces that show the value back to the operator ({}). Nothing acts on it. \
                 Remove it from the schema or make something read it.",
                same.join(", "),
                reader_lines(&walk.surface_readers)
            ),
        )
    } else if !walk.readers.is_empty() && no_actor {
        (
            State::Dead,
            format!(
                "byte-identical after masking in {} at every alternative; read at {} into {}; every use of what was \
                 read is an echo inside a formatted message ({}). Reader, no actor. Make \
                 something act on it or remove the key from the schema.",
                same.join(", "),
                reader_lines(&walk.readers),
                walk.bindings.join(", "),
                reader_lines(&walk.echoes)
            ),
        )
    } else {
        let mut reason = format!(
            "byte-identical after masking in {} at every alternative, but the scenarios did not reach what reads it.",
            same.join(", ")
        );
        if !walk.readers.is_empty() {
            reason.push_str(&format!(" Read at {} into {}.", sites(&walk.readers), walk.bindings.join(", ")));
        }
        if !walk.actors.is_empty() {
            reason.push_str(&format!(" Acted on at {}.", sites(&walk.actors)));
        }
        if !walk.untraced.is_empty() {
            reason.push_str(&format!(
                " A reader at {} could not be traced to what it feeds (it sits in a function \
                 called from many places, or in no recognizable binding), so the walk does not \
                 call it dead.",
                sites(&walk.untraced)
            ));
        }
        if walk.readers.is_empty() && !walk.weak_readers.is_empty() {
            reason.push_str(&format!(
                " No line reads the full key; lines quoting the leaf name `\"{}\"` may be its \
                 reader: {}.",
                leaf_name(&leaf.path),
                sites(&walk.weak_readers)
            ));
        }
        if !refused.is_empty() {
            reason.push_str(&format!(" Refused in: {}.", refused.join("; ")));
        }
        reason.push_str(" Work item: add a scenario that reaches the actor and re-run.");
        (State::NotExercised, reason)
    };
    let why = match unstable.is_empty() {
        true => why,
        false => format!(
            "{why}\n    unstable (differed once, not on the repeat, so not counted): {}",
            unstable.join(", ")
        ),
    };
    Verdict {
        key: leaf.path.clone(),
        default,
        alternatives,
        state,
        why,
        trials,
        walk,
    }
}

fn selected(all: &[Leaf]) -> Vec<&Leaf> {
    match std::env::var("RESOLUTE_WALK_KEYS") {
        Ok(list) if !list.trim().is_empty() => {
            let wanted: Vec<&str> = list.split(',').map(str::trim).collect();
            all.iter().filter(|leaf| wanted.contains(&leaf.path.as_str())).collect()
        }
        _ => all.iter().collect(),
    }
}

fn selected_scenarios() -> Vec<Scenario> {
    match std::env::var("RESOLUTE_WALK_SCENARIOS") {
        Ok(list) if !list.trim().is_empty() => {
            let wanted: Vec<&str> = list.split(',').map(str::trim).collect();
            SCENARIOS.iter().copied().filter(|s| wanted.contains(&s.name())).collect()
        }
        _ => SCENARIOS.to_vec(),
    }
}

fn run_walk() -> Report {
    let started = Instant::now();
    let binary = std::env::var("RESOLUTE_WALK_BIN").unwrap_or_else(|_| BIN.to_string());
    let source_root = std::env::var("RESOLUTE_WALK_SRC")
        .map(PathBuf::from)
        .unwrap_or_else(|_| Path::new(env!("CARGO_MANIFEST_DIR")).join("src"));
    let jobs: usize = std::env::var("RESOLUTE_WALK_JOBS")
        .ok()
        .and_then(|raw| raw.parse().ok())
        .unwrap_or(DEFAULT_JOBS)
        .max(1);
    let scratch = scratch_root();
    let mut all = Vec::new();
    leaves(ROOT, "", &mut all);
    let keys: Vec<Leaf> = selected(&all).into_iter().cloned().collect();
    let scenarios = selected_scenarios();
    let (sources, unreachable) = load_sources(&source_root);
    let dashboard_root = std::env::var("RESOLUTE_WALK_DASHBOARD")
        .map(PathBuf::from)
        .unwrap_or_else(|_| source_root.join("../../../dashboard/src"));
    let pages = load_pages(&dashboard_root);
    assert!(
        !sources.is_empty(),
        "no Rust source under {}, so the source walk has nothing to corroborate with",
        source_root.display()
    );

    let mut control = Vec::new();
    let mut runs = 0usize;
    for scenario in &scenarios {
        let root = scratch.join(format!("walk-{}-control-{}", std::process::id(), scenario.name()));
        let mut texts = Vec::new();
        for _ in 0..CONTROL_RUNS {
            let attempt = observe(*scenario, &root, &binary, &|url| scenario.baseline(url));
            runs += 1;
            match attempt {
                Attempt::Observed(observation) => texts.push(observation.text()),
                Attempt::Refused(why) => panic!(
                    "the baseline configuration of the {} scenario is refused, so no key can \
                     be walked through it: {why}",
                    scenario.name()
                ),
            }
        }
        let _ = std::fs::remove_dir_all(&root);
        if let Some(other) = texts.iter().find(|text| **text != texts[0]) {
            let differences = first_differences(&texts[0], other);
            panic!(
                "{CONTROL_RUNS} runs of the {} scenario at the default configuration are not \
                 byte-identical after masking, so every key would look live. Mask what \
                 varies:\n{}",
                scenario.name(),
                differences.join("\n")
            );
        }
        control.push((scenario.name(), texts[0].lines().count()));
    }

    let probe_root = scratch.join("walk-probe");
    let planned: Vec<Result<Vec<(String, String)>, String>> =
        keys.iter().map(|leaf| alternatives(leaf, &probe_root)).collect();
    let mut jobs_planned: VecDeque<(usize, Scenario, usize)> = VecDeque::new();
    for (index, plan) in planned.iter().enumerate() {
        let count = plan.as_ref().map(|list| list.len()).unwrap_or(1);
        for scenario in &scenarios {
            for alt_index in 0..count {
                jobs_planned.push_back((index, *scenario, alt_index));
            }
        }
    }
    let queue: Mutex<VecDeque<(usize, Scenario, usize)>> = Mutex::new(jobs_planned);
    let results: Mutex<BTreeMap<(usize, &'static str, usize), ScenarioOutcome>> = Mutex::new(BTreeMap::new());
    let counted = Mutex::new(0usize);
    std::thread::scope(|scope| {
        for _ in 0..jobs {
            scope.spawn(|| {
                loop {
                    let next = queue.lock().unwrap().pop_front();
                    let Some((index, scenario, alt_index)) = next else { break };
                    let leaf = &keys[index];
                    let root = scratch.join(format!(
                        "walk-{}-{}-{index}-{alt_index}",
                        std::process::id(),
                        scenario.name()
                    ));
                    let planned_here = alternatives(leaf, &root).map(|list| list[alt_index].clone());
                    let outcome = match planned_here {
                        Err(why) => ScenarioOutcome::Skipped(why),
                        Ok((key, value)) => {
                            let default_text = match leaf.default {
                                Some(DefaultVal::Str(text)) => text.to_string(),
                                Some(DefaultVal::Int(number)) => number.to_string(),
                                Some(DefaultVal::Bool(state)) => state.to_string(),
                                Some(list) => list.written_as(),
                                None => String::new(),
                            };
                            let pair = || {
                                let first = observe(scenario, &root, &binary, &|url| scenario.baseline(url));
                                let second = observe(scenario, &root, &binary, &|url| {
                                    with_override(&scenario.baseline(url), &key, &value)
                                });
                                *counted.lock().unwrap() += 2;
                                match (first, second) {
                                    (Attempt::Observed(a), Attempt::Observed(b)) => {
                                        let (ta, tb) = (a.text(), b.text());
                                        if ta == tb {
                                            ScenarioOutcome::Same
                                        } else if !default_text.is_empty()
                                            && echo_only(&ta, &tb, leaf_name(&leaf.path), &default_text, &bare_value(&value))
                                        {
                                            ScenarioOutcome::EchoOnly(first_differences(&ta, &tb))
                                        } else {
                                            ScenarioOutcome::Differs(first_differences(&ta, &tb))
                                        }
                                    }
                                    (_, Attempt::Refused(why)) => ScenarioOutcome::Refused(why),
                                    (Attempt::Refused(why), _) => ScenarioOutcome::Refused(format!(
                                        "the default run was refused: {why}"
                                    )),
                                }
                            };
                            match pair() {
                                ScenarioOutcome::Differs(evidence) => match pair() {
                                    ScenarioOutcome::Differs(again) => ScenarioOutcome::Differs(again),
                                    _ => ScenarioOutcome::Unstable(evidence),
                                },
                                other => other,
                            }
                        }
                    };
                    let _ = std::fs::remove_dir_all(&root);
                    results.lock().unwrap().insert((index, scenario.name(), alt_index), outcome);
                }
            });
        }
    });
    runs += *counted.lock().unwrap();
    let results = results.into_inner().unwrap();

    let mut verdicts = Vec::new();
    for (index, leaf) in keys.iter().enumerate() {
        let labels: Vec<String> = match &planned[index] {
            Ok(list) => list.iter().map(|(key, value)| format!("{key} = {value}")).collect(),
            Err(_) => Vec::new(),
        };
        let mut trials = Vec::new();
        for s in &scenarios {
            let count = labels.len().max(1);
            for alt_index in 0..count {
                trials.push(Trial {
                    scenario: s.name(),
                    alternative: labels.get(alt_index).cloned().unwrap_or_else(|| "(none)".into()),
                    outcome: results
                        .get(&(index, s.name(), alt_index))
                        .cloned()
                        .unwrap_or_else(|| ScenarioOutcome::Skipped("not run".into())),
                });
            }
        }
        let mut walk = source_walk(&sources, leaf);
        page_walk(&pages, leaf, &mut walk);
        verdicts.push(classify(leaf, declared(leaf.default), labels, trials, walk));
    }

    let mut report = Report {
        verdicts,
        control,
        elapsed: started.elapsed(),
        runs,
        key_count: keys.len(),
        binary: binary.clone(),
        source: source_root.display().to_string(),
        pages: format!("{} ({} files)", dashboard_root.display(), pages.len()),
        unreachable,
        text: String::new(),
    };
    report.text = render_report(&report);
    let path = std::env::var("RESOLUTE_WALK_REPORT")
        .map(PathBuf::from)
        .unwrap_or_else(|_| scratch.join("dead-setting-walk.md"));
    std::fs::write(&path, &report.text).unwrap_or_else(|err| panic!("cannot write the report to {}: {err}", path.display()));
    println!("{}", report.text);
    println!("report written to {}", path.display());
    let _ = std::fs::remove_dir(&scratch);
    report
}

fn render_report(report: &Report) -> String {
    let mut out = String::new();
    out.push_str("# Dead-setting walk\n\n");
    out.push_str(&format!("binary: {}\nsource: {} (only files reachable from lib.rs and main.rs through `mod` declarations are read)\npages: {}\n", report.binary, report.source, report.pages));
    if !report.unreachable.is_empty() {
        out.push_str(&format!(
            "ignored: {} .rs file(s) under src/ that no `mod` declaration reaches, so they are not part of the program and cannot read anything: {}\n",
            report.unreachable.len(),
            report.unreachable.join(", ")
        ));
    }
    out.push_str(&format!(
        "keys walked: {}   product runs: {}   scenarios: {}   wall clock: {:.1}s\n",
        report.key_count,
        report.runs,
        report.control.iter().map(|(name, _)| *name).collect::<Vec<_>>().join(", "),
        report.elapsed.as_secs_f64()
    ));
    out.push_str(&format!("masking control ({CONTROL_RUNS} default runs per scenario, byte-identical after masking): passed for every scenario\n"));
    for (name, lines) in &report.control {
        out.push_str(&format!("  {name}: {lines} observed lines compared\n"));
    }
    for (state, title) in [
        (0, "## DEAD: a key nothing acts on"),
        (3, "## ECHO ONLY: the only difference restates the value beside its own name (not evidence of an actor)"),
        (2, "## NOT EXERCISED: no scenario reached what reads it (work items, not passes)"),
        (1, "## LIVE: a key that decided something"),
    ] {
        let rows: Vec<&Verdict> = report
            .verdicts
            .iter()
            .filter(|v| matches!((&v.state, state), (State::Dead, 0) | (State::Live, 1) | (State::NotExercised, 2) | (State::EchoOnly, 3)))
            .collect();
        out.push_str(&format!("\n{title} ({})\n\n", rows.len()));
        for verdict in rows {
            let alternatives = match verdict.alternatives.is_empty() {
                true => "(none constructed)".to_string(),
                false => verdict.alternatives.join(" | "),
            };
            out.push_str(&format!(
                "- `{}`  default {}  alternative {}\n    {}\n",
                verdict.key, verdict.default, alternatives, verdict.why
            ));
            if !verdict.walk.surface_readers.is_empty() && matches!(verdict.state, State::Live | State::NotExercised | State::EchoOnly) {
                out.push_str(&format!("    shown on a settings surface at {}\n", sites(&verdict.walk.surface_readers)));
            }
        }
    }
    out
}

fn scratch_root() -> PathBuf {
    if let Ok(named) = std::env::var("RESOLUTE_WALK_SCRATCH") {
        let path = PathBuf::from(named);
        std::fs::create_dir_all(&path).expect("the scratch directory named in RESOLUTE_WALK_SCRATCH");
        return path;
    }
    let shared = resolute::storage::scratch::root();
    let probe = shared.join(format!("walk-probe-{}", std::process::id()));
    if std::fs::create_dir_all(&probe).is_ok() {
        let _ = std::fs::remove_dir_all(&probe);
        return shared;
    }
    let own = PathBuf::from(format!("/tmp/rlt-walk-{}", std::process::id()));
    std::fs::create_dir_all(&own).expect("a scratch directory of the walk's own");
    own
}

fn walk() -> &'static Report {
    static WALK: OnceLock<Result<Report, String>> = OnceLock::new();
    match WALK.get_or_init(|| {
        std::panic::catch_unwind(run_walk).map_err(|payload| {
            payload
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_else(|| "the walk panicked without a message".to_string())
        })
    }) {
        Ok(report) => report,
        Err(why) => panic!("the walk did not complete, so no verdict can be read off it: {why}"),
    }
}

#[test]
fn every_declared_key_is_walked_and_lands_in_one_of_four_states() {
    let report = walk();
    let mut all = Vec::new();
    leaves(ROOT, "", &mut all);
    let expected = selected(&all).len();
    assert_eq!(
        report.verdicts.len(),
        expected,
        "the walk classified {} keys and the schema declares {expected}, so a key was \
         dropped between enumeration and verdict",
        report.verdicts.len()
    );
    assert!(
        report.control.len() == selected_scenarios().len(),
        "a scenario ran no masking control"
    );
    let dead = report.verdicts.iter().filter(|v| matches!(v.state, State::Dead)).count();
    let live = report.verdicts.iter().filter(|v| matches!(v.state, State::Live)).count();
    let not_exercised = report.verdicts.iter().filter(|v| matches!(v.state, State::NotExercised)).count();
    let echo_only = report.verdicts.iter().filter(|v| matches!(v.state, State::EchoOnly)).count();
    assert_eq!(dead + live + not_exercised + echo_only, expected);
    for verdict in &report.verdicts {
        if matches!(verdict.state, State::Dead) {
            assert!(
                verdict.trials.iter().any(|t| matches!(t.outcome, ScenarioOutcome::Same | ScenarioOutcome::Differs(_) | ScenarioOutcome::EchoOnly(_) | ScenarioOutcome::Unstable(_))),
                "`{}` is called dead without a scenario having run at both values: {}",
                verdict.key,
                verdict.why
            );
        }
    }
}

#[test]
fn a_key_with_an_actor_the_scenarios_did_not_reach_is_not_called_dead() {
    let report = walk();
    let mut checked = 0;
    for verdict in &report.verdicts {
        let unchanged = verdict
            .trials
            .iter()
            .all(|t| !matches!(t.outcome, ScenarioOutcome::Differs(_)));
        if !unchanged || verdict.walk.actors.is_empty() {
            continue;
        }
        checked += 1;
        assert!(
            !matches!(verdict.state, State::Dead),
            "`{}` has an actor at {} that no scenario reached, and the walk called it dead \
             instead of not exercised. A false dead is a fault-generating mistake: {}",
            verdict.key,
            sites(&verdict.walk.actors),
            verdict.why
        );
    }
    assert!(
        checked > 0,
        "no key was both unchanged and acted on somewhere, so this check measured nothing"
    );
}

const KNOWN_DEAD: &[(&str, &str)] = &[];

#[test]
fn no_declared_key_decides_nothing() {
    let report = walk();
    let restricted = std::env::var("RESOLUTE_WALK_KEYS").is_ok_and(|list| !list.trim().is_empty());
    let mut problems = Vec::new();
    for verdict in &report.verdicts {
        let listed = KNOWN_DEAD.iter().find(|(key, _)| *key == verdict.key);
        match (matches!(verdict.state, State::Dead), listed) {
            (true, None) => problems.push(format!(
                "  NEW: `{}` decides nothing and is not on the known list. Make something act \
                 on it, remove it from the schema, or add it to the list with its reason:\n    {}",
                verdict.key, verdict.why
            )),
            (false, Some((_, reason))) => problems.push(format!(
                "  FIXED OR MOVED: `{}` is no longer dead (now {:?}) and the known list still \
                 carries it as \"{}\". Remove it from the list so the ratchet holds:\n    {}",
                verdict.key, verdict.state, reason, verdict.why
            )),
            _ => {}
        }
    }
    for (key, _) in KNOWN_DEAD {
        if !restricted && !report.verdicts.iter().any(|v| v.key == *key) {
            problems.push(format!(
                "  MISSING: `{key}` is on the known list and the schema no longer declares it. \
                 Remove it from the list"
            ));
        }
    }
    assert!(
        problems.is_empty(),
        "the set of keys that decide nothing is not the known set (every known entry \
         carries its reason; a new one is a new dead setting, a vanished one is a fix to \
         record). The not-exercised list is a work item, not a suppression list, and is not \
         consulted here:\n{}",
        problems.join("\n")
    );
}
