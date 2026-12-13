use std::io::{BufRead, BufReader, Read, Write};
use std::sync::Arc;

use serde_json::Value;

use crate::daemon::protocol::{ClientMessage, McpAction, ServerMessage};
use crate::mcp::server::ClientTrust;
use crate::mcp::tokens::{self, Store};

pub struct Outcome {
    pub text: String,
    pub ok: bool,
}

impl Outcome {
    fn ok(text: impl Into<String>) -> Outcome {
        Outcome {
            text: text.into(),
            ok: true,
        }
    }

    fn err(text: impl Into<String>) -> Outcome {
        Outcome {
            text: text.into(),
            ok: false,
        }
    }
}

pub const USAGE: &str = "usage: resolute mcp server start | stop | status | clients\n\
     \x20      resolute mcp server network list | connections | enable | disable | disconnect TOKEN | release TOKEN | revoke TOKEN | approve TOKEN ADDRESS | pair_key TOKEN PUBLIC_KEY | unpair_key TOKEN | plain on|off | unblock ADDRESS | add_interface NAME | remove_interface NAME | add_range CIDR | remove_range CIDR\n\
     \x20      resolute mcp server token generate [--trust operator|monitor|limited] \
     [--tools A,B] [--projects PATH...] [--relay-source SERVER]\n\
     \x20      resolute mcp server token rotate <id> | revoke <id> | list\n\
     \x20      resolute mcp relay list | enable <id> | disable <id> | status | test <id>\n\
     \x20      resolute mcp list | resolute mcp reconnect <name>\n\
     \x20      resolute mcp add <name> [--transport T] [--command C] [--args A,B] \
     [--url U] [--socket-path P] [--trust L]\n\
     \x20      resolute mcp remove <name> | resolute mcp status [<name>]\n\
     \x20      resolute mcp auth <name>   (store a remote server's credential)\n\
     \x20      resolute mcp serve   (stdio transport, for a client that spawns Resolute)";

pub const RELAY_USAGE: &str =
    "usage: resolute mcp relay list | enable <id> | disable <id> | status | test <id>";

pub fn relay_status(config: &crate::config::Config) -> Outcome {
    let rules = crate::mcp::broker::rules(config);
    let live: Vec<&crate::mcp::broker::Rule> = rules.iter().filter(|r| r.enabled).collect();
    if live.is_empty() {
        return Outcome::ok(format!(
            "No relay is active.{}\n",
            if rules.is_empty() {
                " None is configured either - `resolute mcp relay list` says how to add one."
            } else {
                " Rules are configured but none is enabled: \
                 `resolute mcp relay enable <id>`."
            }
        ));
    }
    let mut out = String::new();
    for rule in live {
        out.push_str(&crate::mcp::broker::confirmation_prompt(
            &rule.source,
            trust_of(config, &rule.source),
            &rule.target,
            trust_of(config, &rule.target),
        ));
        out.push_str(&format!(
            "\n  Timeout: {}, {}\n  Max depth: {}\n\n",
            if rule.leg_timeout.is_zero() { "no per-leg limit".into() } else { format!("{}s per leg", rule.leg_timeout.as_secs()) },
            if rule.total_timeout.is_zero() { "no total limit".into() } else { format!("{}s total", rule.total_timeout.as_secs()) },
            rule.max_depth,
        ));
    }
    out.push_str(
        "Both legs authenticate on their own credentials; nothing is shared across a relay.\n",
    );
    Outcome::ok(out)
}

pub fn relay_test(config: &crate::config::Config, id: &str) -> Outcome {
    let rules = crate::mcp::broker::rules(config);
    let Some(rule) = rules.iter().find(|r| r.id == id) else {
        let known: Vec<&str> = rules.iter().map(|r| r.id.as_str()).collect();
        return Outcome::err(if known.is_empty() {
            format!("No relay rule with id `{id}`, and none is configured.")
        } else {
            format!(
                "No relay rule with id `{id}`. Configured: {}.",
                known.join(", ")
            )
        });
    };

    let mut out = crate::mcp::broker::confirmation_prompt(
        &rule.source,
        trust_of(config, &rule.source),
        &rule.target,
        trust_of(config, &rule.target),
    );
    out.push_str(&format!(
        "\n  State: {}\n",
        if rule.enabled {
            "ENABLED"
        } else {
            "configured, not enabled - this is a dry run and does not enable it"
        }
    ));
    let (checked, passed) = relay_checks(config, rule);
    out.push_str(&checked);
    match passed {
        true => Outcome::ok(out),
        false => Outcome::err(out),
    }
}

fn relay_checks(config: &crate::config::Config, rule: &crate::mcp::broker::Rule) -> (String, bool) {
    let configured = crate::mcp::stdio::configured(config);
    let unconfigured: Vec<&str> = [&rule.source, &rule.target]
        .into_iter()
        .filter(|name| !configured.iter().any(|s| &s.name == *name))
        .map(String::as_str)
        .collect();
    if !unconfigured.is_empty() {
        return (
            format!(
                "  NOT A CONFIGURED MCP SERVER: {}. This rule can never relay anything until \
                 `[mcp.servers.<name>]` exists for it.\n",
                unconfigured.join(", ")
            ),
            false,
        );
    }

    let mut registry = crate::mcp::stdio::Registry::default();
    registry.connect_named(config, &[&rule.source, &rule.target]);
    let version_of = |name: &str| {
        registry
            .servers
            .iter()
            .find(|s| s.name == name)
            .map(|s| s.protocol_version.clone())
    };
    let (Some(source_version), Some(target_version)) =
        (version_of(&rule.source), version_of(&rule.target))
    else {
        let missing: Vec<&str> = [&rule.source, &rule.target]
            .into_iter()
            .filter(|name| version_of(name).is_none())
            .map(String::as_str)
            .collect();
        return (
            format!(
                "  Protocol version: NOT CHECKED - {} did not start, so neither the version \
                 negotiation nor the content type check could run.\n",
                missing.join(" and ")
            ),
            false,
        );
    };

    let negotiated = crate::mcp::broker::negotiated_version(&source_version, &target_version);
    let mut out = format!(
        "  Protocol version: {} declares {source_version}, {} declares {target_version}; \
         the relay uses {negotiated} (the lower of the two).\n",
        rule.source, rule.target
    );
    if source_version != target_version {
        out.push_str(&format!(
            "    {}\n",
            crate::mcp::broker::incompatible_message(
                "tools/call",
                &source_version,
                &target_version
            )
        ));
        out.push_str(
            "    The rule may still be enabled: a capability whose API did not change \
             between these versions works normally.\n",
        );
    }
    let (report, every_tool_exists) = content_type_report(&registry, rule);
    out.push_str(&report);
    (out, every_tool_exists)
}

fn content_type_report(
    registry: &crate::mcp::stdio::Registry,
    rule: &crate::mcp::broker::Rule,
) -> (String, bool) {
    let target = registry.servers.iter().find(|s| s.name == rule.target);
    let Some(target) = target else {
        return (String::new(), false);
    };
    let named: Vec<&str> = rule
        .allowed_tools
        .iter()
        .map(String::as_str)
        .filter(|t| *t != "*")
        .collect();
    let unknown: Vec<&str> = named
        .iter()
        .copied()
        .filter(|tool| !target.tools.iter().any(|t| t.name == *tool))
        .collect();
    let mut out = String::new();
    if !unknown.is_empty() {
        out.push_str(&format!(
            "  {} does not offer: {}. The rule permits tools that do not exist there.\n",
            rule.target,
            unknown.join(", ")
        ));
    }
    out.push_str(
        "  Content type: NOT DECLARED. MCP's tool list declares an input schema and not a \
         result type, and the calling server declares no type it expects, so there is \
         nothing to compare before or during a call. Whatever the target returns - text, \
         an image, a resource - is relayed as it came, never converted.\n",
    );
    (out, unknown.is_empty())
}

pub fn relay_list(config: &crate::config::Config) -> Outcome {
    let rules = crate::mcp::broker::rules(config);
    if rules.is_empty() {
        return Outcome::ok(
            "No relay rules are configured.\n  \
             A relay lets one MCP server call a tool on another through Resolute. \
             There are none by default and none is created for you: add a \
             `[[mcp_relay]]` block naming `id`, `source`, `target` and \
             `allowed_tools`, then run `resolute mcp relay enable <id>`.\n",
        );
    }
    let faults = crate::mcp::broker::rule_faults(config);
    let mut out = String::new();
    for rule in &rules {
        for (_, fault) in faults.iter().filter(|(id, _)| *id == rule.id) {
            out.push_str(&format!("! {fault}\n"));
        }
        out.push_str(&format!(
            "{}  {} -> {}\n  state: {}\n  tools: {}\n  max depth: {}\n\n",
            rule.id,
            rule.source,
            rule.target,
            if rule.enabled {
                "ENABLED"
            } else {
                "configured, not enabled"
            },
            if rule.allowed_tools.is_empty() {
                "(none - this rule permits nothing)".to_string()
            } else {
                rule.allowed_tools.join(", ")
            },
            rule.max_depth,
        ));
    }
    Outcome::ok(out)
}

pub fn relay_set_enabled(
    config_path: &std::path::Path,
    config: &crate::config::Config,
    id: &str,
    on: bool,
) -> Outcome {
    let rules = crate::mcp::broker::rules(config);
    let Some(rule) = rules.iter().find(|r| r.id == id) else {
        let known: Vec<&str> = rules.iter().map(|r| r.id.as_str()).collect();
        return Outcome::err(if known.is_empty() {
            format!("No relay rule with id `{id}`, and none is configured.")
        } else {
            format!(
                "No relay rule with id `{id}`. Configured: {}.",
                known.join(", ")
            )
        });
    };
    match crate::config::edit::set_in_array_entry(
        config_path,
        "mcp_relay",
        id,
        "enabled",
        crate::config::edit::Setting::Bool(on),
    ) {
        Ok(()) if on => Outcome::ok(format!(
            "Relay rule `{id}` is ENABLED.\n{}\n  \
             Both legs authenticate on their own credentials; nothing is shared \
             across the relay.\n",
            crate::mcp::broker::confirmation_prompt(
                &rule.source,
                trust_of(config, &rule.source),
                &rule.target,
                trust_of(config, &rule.target),
            )
        )),
        Ok(()) => Outcome::ok(format!(
            "Relay rule `{id}` is disabled. Calls from {} to {} are refused again.\n",
            rule.source, rule.target
        )),
        Err(err) => Outcome::err(format!("Cannot write {}: {err}", config_path.display())),
    }
}

fn trust_of(config: &crate::config::Config, name: &str) -> crate::mcp::client::ServerTrust {
    crate::mcp::stdio::configured_with_faults(config)
        .0
        .into_iter()
        .find(|s| s.name == name)
        .map(|s| s.trust)
        .unwrap_or(crate::mcp::client::ServerTrust::AskEach)
}

fn ask(client: &Arc<crate::cli::client::Client>, action: McpAction) -> Result<Value, String> {
    client.request(&ClientMessage::Mcp { action }, |frame| match frame {
        ServerMessage::Reply { data } => Some(Ok(data.clone())),
        _ => None,
    })
}

pub fn start(client: &Arc<crate::cli::client::Client>) -> Outcome {
    match ask(client, McpAction::Start) {
        Ok(data) => {
            let mut lines: Vec<String> = data
                .get("notes")
                .and_then(Value::as_array)
                .map(|notes| {
                    notes
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            if lines.is_empty() {
                lines.push("MCP server started.".to_string());
            }
            Outcome::ok(lines.join("\n"))
        }
        Err(message) => Outcome::err(message),
    }
}

pub fn stop(client: &Arc<crate::cli::client::Client>) -> Outcome {
    match ask(client, McpAction::Stop) {
        Ok(data) => Outcome::ok(how_long_it_stays_stopped(&data)),
        Err(message) => Outcome::err(message),
    }
}

fn how_long_it_stays_stopped(data: &Value) -> String {
    match data.get("starts_with_the_daemon").and_then(Value::as_bool) {
        Some(true) => "MCP server stopped until the daemon next starts. `mcp_server.enabled` is true, so the next \
             daemon start (a restart, an update, or socket activation at login) starts it again with the same \
             tokens; `resolute config set mcp_server.enabled false` keeps it off."
            .to_string(),
        Some(false) => "MCP server stopped. `mcp_server.enabled` is false, so it stays stopped across daemon \
             restarts. `resolute mcp server start` runs it until the daemon next starts; \
             `resolute config set mcp_server.enabled true` starts it with every daemon."
            .to_string(),
        None => "MCP server stopped until the daemon next starts. Whether that start brings it back could not be \
             read from the configuration: it does when `mcp_server.enabled` is true."
            .to_string(),
    }
}

pub fn status(client: &Arc<crate::cli::client::Client>) -> Outcome {
    match ask(client, McpAction::Status) {
        Ok(data) => outcome_of_status(&data),
        Err(message) => Outcome::err(message),
    }
}

fn outcome_of_status(data: &Value) -> Outcome {
    match data.get("tokens_unreadable").and_then(Value::as_str) {
        Some(_) => Outcome::err(render_status(data)),
        None => Outcome::ok(render_status(data)),
    }
}

pub fn clients(client: &Arc<crate::cli::client::Client>) -> Outcome {
    match ask(client, McpAction::Clients) {
        Ok(data) => Outcome::ok(render_clients(
            data.get("clients")
                .and_then(Value::as_array)
                .unwrap_or(&vec![]),
        )),
        Err(message) => Outcome::err(message),
    }
}

pub fn render_status(data: &Value) -> String {
    let running = data
        .get("running")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let transports = data
        .get("transports")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(|name| match crate::mcp::Transport::parse(name) {
                    Some(transport) => {
                        format!("{name} ({})", crate::mcp::limits::framing(transport))
                    }
                    None => name.to_string(),
                })
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    if !running {
        let enabled = data
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        return format!(
            "MCP server: not running{}\n  configured transports   {transports} (+ stdio, always available via `resolute mcp serve`)\n  Start it:  resolute mcp server start",
            if data.get("daemon_running").and_then(Value::as_bool) == Some(false) {
                " (no daemon is running)"
            } else if enabled {
                " (configured `enabled = true`, so it failed to start - check the daemon log)"
            } else {
                " (`[mcp_server] enabled` is false)"
            }
        );
    }
    let clients = data
        .get("clients")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    format!(
        "MCP server: running\n  \
         transports   {transports} (+ stdio, always available via `resolute mcp serve`)\n  \
         unix socket  {}\n  \
         uptime       {}s\n  \
         clients      {clients}\n  \
         tokens       {}",
        data.get("unix_socket")
            .and_then(Value::as_str)
            .unwrap_or("-"),
        data.get("uptime_sec").and_then(Value::as_u64).unwrap_or(0),
        match data.get("tokens_unreadable").and_then(Value::as_str) {
            Some(why) => format!(
                "the token store could not be read ({why}), so which clients may connect is \
                 not what it says; `resolute mcp server token list` names the file"
            ),
            None => data
                .get("tokens_issued")
                .and_then(Value::as_u64)
                .unwrap_or(0)
                .to_string(),
        },
    )
}

pub fn render_clients(rows: &[Value]) -> String {
    if rows.is_empty() {
        return "No MCP clients are connected.".to_string();
    }
    let mut out = String::from("ID    TRUST      TRANSPORT  SECURITY   CONNECTED FOR  NAME\n");
    for row in rows {
        out.push_str(&format!(
            "{:<5} {:<10} {:<10} {:<10} {:<13} {}\n",
            crate::cli::table::cell(row.get("client_id").and_then(Value::as_u64).unwrap_or(0) ),
            crate::cli::table::cell(
                row
                    .get("trust")
                    .and_then(Value::as_str)
                    .unwrap_or("(unauthenticated)") 
            ),
            crate::cli::table::cell(row.get("transport").and_then(Value::as_str).unwrap_or("-") ),
            crate::cli::table::cell(if row.get("plain").and_then(Value::as_bool) == Some(true) {"plain"}
                else if row.get("encrypted").and_then(Value::as_bool) == Some(true) {"TLS"}
                else if row.get("transport_pending").and_then(Value::as_bool) == Some(true) {"handshake"} else {"local"}),
            crate::cli::table::cell(
                format!(
                    "{}s",
                    row.get("connected_sec")
                        .and_then(Value::as_u64)
                        .unwrap_or(0)
                )
            ),
            crate::cli::table::cell(row.get("name").and_then(Value::as_str).unwrap_or("") )
        ));
    }
    out
}

pub fn token_generate(
    layout: &crate::storage::Layout,
    policy: crate::storage::perms::Policy,
    args: &[&str],
) -> Outcome {
    if let Err(why) = crate::cli::operator_act::outside_a_tool_tree("resolute mcp server token generate") { return Outcome::err(why); }

    let mut trust = ClientTrust::Operator;
    let mut tools: Vec<String> = Vec::new();
    let mut projects: Vec<String> = Vec::new();
    let mut relay_source = None;
    let mut index = 0;
    while index < args.len() {
        match args[index] {
            "--trust" => {
                let Some(raw) = args.get(index + 1) else {
                    return Outcome::err("`--trust` needs a value: operator, monitor or limited.");
                };
                let Some(parsed) = ClientTrust::parse(raw) else {
                    return Outcome::err(format!(
                        "`{raw}` is not a trust level. Use operator, monitor or limited."
                    ));
                };
                trust = parsed;
                index += 2;
            }
            "--relay-source" => {
                let Some(source) = args.get(index + 1) else {
                    return Outcome::err("--relay-source needs the configured server name whose relay rules this token may use.");
                };
                if relay_source.is_some() || source.is_empty() || source.contains("__") || !source.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.')) {
                    return Outcome::err("Name one valid configured server with --relay-source; a token cannot claim multiple relay sources.");
                }
                relay_source = Some(*source);
                index += 2;
            }
            "--projects" => {
                index += 1;
                let first = index;
                while let Some(path) = args.get(index).filter(|path| !path.starts_with("--")) {
                    projects.push((*path).to_string());
                    index += 1;
                }
                if index == first {
                    return Outcome::err("`--projects` needs at least one existing project directory. The operator supplies its path after --projects when issuing a limited token. Manual: MCP.");
                }
            }
            "--tools" => {
                let Some(raw) = args.get(index + 1) else {
                    return Outcome::err("`--tools` needs a comma-separated list of tool names.");
                };
                tools = raw
                    .split(',')
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .map(str::to_string)
                    .collect();
                index += 2;
            }
            other => return Outcome::err(format!("`{other}` is not an option.\n{USAGE}")),
        }
    }

    if trust == ClientTrust::Limited && tools.is_empty() {
        return Outcome::err(
            "A `limited` token grants specific tools and you named none. \
             Add `--tools Read,Grep`, or use `--trust monitor` for a read-only client.",
        );
    }
    if trust != ClientTrust::Limited && !tools.is_empty() {
        return Outcome::err(format!(
            "`--tools` only applies to a `limited` token; `{}` is not scoped by tool.",
            trust.as_str()
        ));
    }
    if trust != ClientTrust::Limited && !projects.is_empty() {
        return Outcome::err("`--projects` applies only to a limited token. The operator issues it with --trust limited, --tools and --projects, or omits --projects for another trust level. Manual: MCP.");
    }
    for path in &mut projects {
        let canonical = match std::fs::canonicalize(&*path) {
            Ok(canonical) if canonical.is_dir() => canonical,
            _ => return Outcome::err(format!("`{path}` is not an existing project directory. The operator restores or chooses the project directory and issues the token with --projects again. Manual: MCP.")),
        };
        *path = canonical.to_string_lossy().into_owned();
    }
    for tool in &tools {
        if tool != crate::mcp::RESOURCE_RELAY_TOOL
            && tool != crate::mcp::PROMPT_LIBRARY_TOOL
            && !crate::tools::surface::is_documented(tool)
            && crate::mcp::stdio::split_qualified(tool).is_none()
        {
            return Outcome::err(format!(
                "`{tool}` is not a tool this build implements, so a token scoped to it \
                 would grant nothing."
            ));
        }
    }

    if let Some(source) = relay_source {
        let config = match crate::config::load_for_the_daemon(layout.root()) {
            Ok(config) => config,
            Err(error) => return Outcome::err(format!("Cannot confirm the configured relay source: {error}. Fix the configuration, then issue the token.")),
        };
        if !crate::mcp::stdio::configured_with_faults(&config).0.iter().any(|server| server.name == source) {
            return Outcome::err(format!("`{source}` is not a configured MCP server. Use `resolute mcp list` and bind a configured name with --relay-source."));
        }
        if trust == ClientTrust::Monitor {
            return Outcome::err("A monitor token cannot become a relay source; issue an operator or explicitly scoped limited token.");
        }
        tools.push(format!("relay-source:{source}"));
    }
    let mut store = Store::load(tokens::store_path(layout));
    match store.generate(trust, tools, projects, policy) {
        Ok((token, plaintext)) => Outcome::ok(tokens::render_new(&token, &plaintext)),
        Err(message) => Outcome::err(message),
    }
}

pub fn token_rotate(
    layout: &crate::storage::Layout,
    policy: crate::storage::perms::Policy,
    id: &str,
) -> Outcome {
    if let Err(why) = crate::cli::operator_act::outside_a_tool_tree("resolute mcp server token rotate") { return Outcome::err(why); }

    let mut store = Store::load(tokens::store_path(layout));
    match store.rotate(id, policy) {
        Ok((token, plaintext)) => Outcome::ok(tokens::render_new(&token, &plaintext)),
        Err(message) => Outcome::err(message),
    }
}

pub fn token_revoke(
    layout: &crate::storage::Layout,
    policy: crate::storage::perms::Policy,
    id: &str,
) -> Outcome {
    if let Err(why) = crate::cli::operator_act::outside_a_tool_tree("resolute mcp server token revoke") { return Outcome::err(why); }

    let mut store = Store::load(tokens::store_path(layout));
    match store.revoke(id, policy) {
        Ok(()) => match crate::mcp::admission::Admission::load(layout.root()).forget(id) {
            Ok(()) => Outcome::ok(format!("Token {id} revoked and its network place released.")),
            Err(why) => Outcome::err(format!("Token {id} was revoked, but its reserved place could not be released: {why}")),
        },
        Err(message) => Outcome::err(message),
    }
}

pub fn token_list(layout: &crate::storage::Layout) -> Outcome {
    let store = Store::load(tokens::store_path(layout));
    let listed = tokens::render_list(&store);
    match store.why_unreadable() {
        Some(_) => Outcome::err(listed),
        None => Outcome::ok(listed),
    }
}

pub fn notify_daemon(socket: &std::path::Path) -> Result<Option<u64>, String> {
    let Some(client) = crate::cli::client::Client::connect_if_running(socket)? else {
        return Ok(None);
    };
    let answer = ask(&Arc::new(client), McpAction::ReloadTokens)?;
    answer
        .get("disconnected")
        .and_then(Value::as_u64)
        .map(Some)
        .ok_or_else(|| format!("the daemon answered without saying which clients it dropped: {answer}"))
}

pub fn serve_stdio(mcp_socket: &std::path::Path) -> Outcome {
    let stream = match std::os::unix::net::UnixStream::connect(mcp_socket) {
        Ok(stream) => stream,
        Err(err) => {
            return Outcome::err(format!(
                "Cannot reach the MCP server at {}: {err}\n  \
                 Start it:  resolute mcp server start",
                mcp_socket.display()
            ));
        }
    };
    let write_half = match stream.try_clone() {
        Ok(write_half) => write_half,
        Err(err) => {
            return Outcome::err(format!(
                "The connection to the MCP server at {} could not be opened for both \
                 reading and writing ({err}), so nothing was sent. Try again; if it keeps \
                 happening this process is out of file descriptors, and `ulimit -n` shows \
                 the limit.",
                mcp_socket.display()
            ));
        }
    };

    let token = std::env::var(TOKEN_VARIABLE)
        .ok()
        .map(|token| token.trim().to_string())
        .filter(|token| !token.is_empty());
    if token.is_none() {
        eprintln!(
            "No token to present to the MCP server. Generate one with \
             `resolute mcp server token generate` and give it to this command in \
             {TOKEN_VARIABLE}."
        );
    }
    std::thread::spawn(move || {
        forward_requests(std::io::stdin(), &write_half, token.as_deref());
        let _ = write_half.shutdown(std::net::Shutdown::Write);
    });
    copy(&stream, std::io::stdout());
    Outcome::ok(String::new())
}

pub const TOKEN_VARIABLE: &str = "RESOLUTE_MCP_TOKEN";

const MAX_FORWARDED_LINE: u64 = 1024 * 1024;

fn with_token(line: &[u8], token: &str) -> Option<Vec<u8>> {
    let mut request: Value = serde_json::from_slice(line).ok()?;
    if request.get("method").and_then(Value::as_str) != Some("initialize") {
        return None;
    }
    let params = request
        .as_object_mut()?
        .entry("params")
        .or_insert_with(|| Value::Object(Default::default()))
        .as_object_mut()?;
    if params.contains_key("token") {
        return None;
    }
    params.insert("token".to_string(), Value::String(token.to_string()));
    let mut out = serde_json::to_vec(&request).ok()?;
    out.push(b'\n');
    Some(out)
}

fn forward_requests(from: impl Read, mut to: impl Write, token: Option<&str>) {
    let mut from = BufReader::new(from);
    let mut mid_line = false;
    loop {
        let mut line = Vec::new();
        match (&mut from).take(MAX_FORWARDED_LINE).read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let whole = line.ends_with(b"\n");
        let rewritten = match (token, whole && !mid_line) {
            (Some(token), true) => with_token(&line, token),
            _ => None,
        };
        mid_line = !whole;
        let sent = rewritten.as_deref().unwrap_or(&line);
        if to.write_all(sent).is_err() || to.flush().is_err() {
            return;
        }
    }
}

fn copy(mut from: impl Read, mut to: impl Write) {
    let mut buffer = [0u8; 8192];
    loop {
        match from.read(&mut buffer) {
            Ok(0) | Err(_) => return,
            Ok(read) => {
                if to.write_all(&buffer[..read]).is_err() || to.flush().is_err() {
                    return;
                }
            }
        }
    }
}

pub struct Listed {
    pub name: String,
    pub reached_at: String,
    pub connected: bool,
    pub detail: String,
}

fn with_scope_notice(detail: String, notice: Option<String>) -> String {
    match notice {
        Some(notice) => format!("{detail}\n                 {notice}"),
        None => detail,
    }
}

#[derive(Default)]
pub struct NewServer {
    pub transport: Option<String>,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub url: Option<String>,
    pub socket_path: Option<String>,
    pub trust: Option<String>,
}

pub fn add(
    layout: &crate::storage::Layout,
    config: &crate::config::Config,
    name: &str,
    spec: &NewServer,
) -> Outcome {
    #[cfg(test)]
    { add_checked(layout, config, name, spec, &|| {}) }
    #[cfg(not(test))]
    { add_checked(layout, config, name, spec) }
}

fn add_checked(
    layout: &crate::storage::Layout,
    config: &crate::config::Config,
    name: &str,
    spec: &NewServer,
    #[cfg(test)] checked: &dyn Fn(),
) -> Outcome {
    if !crate::contribution::is_safe_server_name(name) || name.contains('.') {
        return Outcome::err(format!(
            "`{name}` is not a usable server name - it becomes a TOML key and the prefix on \
             every tool the server offers. A server name is ASCII letters, digits, - and _, \
             with no `.` and no `__`, at most 64 characters. Nothing was written.\n"
        ));
    }
    let values = spec
        .command
        .iter()
        .map(|value| ("--command", value))
        .chain(spec.args.iter().map(|value| ("--args", value)))
        .chain(spec.url.iter().map(|value| ("--url", value)))
        .chain(spec.socket_path.iter().map(|value| ("--socket-path", value)));
    for (flag, value) in values {
        if value.starts_with("${") || value.starts_with(crate::config::secrets::SECRETS_PREFIX) {
            return Outcome::err(format!(
                "`{flag} {value}` starts with `${{` or `secrets:`, which config.toml reads as a \
                 reference rather than as this text. Write a reference directly in \
                 config.toml and run `resolute config check`. Nothing was written.\n"
            ));
        }
    }
    let (declared, unsupported) = crate::mcp::stdio::configured_with_faults(config);
    if declared.iter().any(|s| s.name == name) || unsupported.iter().any(|f| f.name == name) {
        return Outcome::err(format!(
            "`{name}` is already configured. Change it in `config.toml`, or remove it first \
             with `resolute mcp remove {name}`.\n"
        ));
    }

    let raw_transport = spec.transport.as_deref().unwrap_or("stdio");
    let Some(transport) = crate::mcp::Transport::parse(raw_transport) else {
        return Outcome::err(format!(
            "`{raw_transport}` is not a transport. It is `stdio`, `unix`, `sse` (also \
             written `http`) or `websocket` (also written `ws`).\n"
        ));
    };
    let missing = match transport {
        crate::mcp::Transport::Stdio if spec.command.is_none() => {
            Some(("--command", "a program to run"))
        }
        crate::mcp::Transport::UnixSocket if spec.socket_path.is_none() => {
            Some(("--socket-path", "the socket file to connect to"))
        }
        crate::mcp::Transport::SseHttp | crate::mcp::Transport::WebSocket if spec.url.is_none() => {
            Some(("--url", "the address to connect to"))
        }
        _ => None,
    };
    if let Some((flag, what)) = missing {
        return Outcome::err(format!(
            "`--transport {}` needs {flag}: {what}. Nothing was written.\n",
            transport.as_str()
        ));
    }
    if let Some(raw) = &spec.trust
        && crate::mcp::client::ServerTrust::parse(raw).is_none()
    {
        return Outcome::err(format!(
            "`{raw}` is not a trust level. It is `full`, `trusted`, `read-only` or \
             `ask-each`.\n"
        ));
    }

    let file = layout.config();
    let table = format!("mcp.servers.{name}");
    let mut steps: Vec<(&str, crate::config::edit::Setting)> = vec![(
        "transport",
        crate::config::edit::Setting::Str(transport.as_str().to_string()),
    )];
    if let Some(command) = &spec.command {
        steps.push((
            "command",
            crate::config::edit::Setting::Str(command.clone()),
        ));
    }
    if !spec.args.is_empty() {
        steps.push((
            "args",
            crate::config::edit::Setting::StrArray(spec.args.clone()),
        ));
    }
    if let Some(url) = &spec.url {
        steps.push(("url", crate::config::edit::Setting::Str(url.clone())));
    }
    if let Some(path) = &spec.socket_path {
        steps.push((
            "socket_path",
            crate::config::edit::Setting::Str(path.clone()),
        ));
    }
    if let Some(trust) = &spec.trust {
        steps.push((
            "trust_level",
            crate::config::edit::Setting::Str(trust.clone()),
        ));
    }
    let mut changes = Vec::new();
    let mut notes = Vec::new();
    for (key, setting) in steps {
        #[cfg(test)]
        checked();
        let shown = match &setting {
            crate::config::edit::Setting::Str(text) => text.clone(),
            crate::config::edit::Setting::StrArray(items) => items.join(" "),
            crate::config::edit::Setting::Int(n) => n.to_string(),
            crate::config::edit::Setting::Float(n) => n.to_string(),
            crate::config::edit::Setting::Bool(b) => b.to_string(),
        };
        changes.push((format!("{table}.{key}"), setting));
        notes.push((key, shown));
    }

    if let Err(err) = crate::config::edit::set_many(&file, changes.iter().map(|(key, setting)| (key.as_str(), setting.clone())).collect()) {
        return Outcome::err(format!("The MCP server could not be added: {err}.\n"));
    }
    for (key, shown) in notes {
        crate::security::trust_log::tell_whoever_acted_if_unkept(crate::security::trust_log::note_a_setting(layout, &format!("{table}.{key}"), &format!("was set to `{shown}` by `resolute mcp add`")));
    }

    let next = match transport {
        crate::mcp::Transport::SseHttp | crate::mcp::Transport::WebSocket => format!(
            "  Set its credential with `resolute mcp auth {name}`, then check it with \
             `resolute mcp list`.\n"
        ),
        _ => "  Check it with `resolute mcp list`.\n".to_string(),
    };
    Outcome::ok(format!(
        "Added `{name}` on the `{}` transport to {}.\n{next}",
        transport.as_str(),
        file.display()
    ))
}

pub fn remove(
    layout: &crate::storage::Layout,
    config: &crate::config::Config,
    name: &str,
) -> Outcome {
    let (declared, unsupported) = crate::mcp::stdio::configured_with_faults(config);
    let known: Vec<&str> = declared
        .iter()
        .map(|s| s.name.as_str())
        .chain(unsupported.iter().map(|f| f.name.as_str()))
        .collect();
    if !known.contains(&name) {
        return Outcome::err(if known.is_empty() {
            format!("`{name}` is not configured, and no MCP server is.\n")
        } else {
            format!(
                "`{name}` is not configured. Configured: {}.\n",
                known.join(", ")
            )
        });
    }
    let file = layout.config();
    let prefix = format!("mcp__{name}__");
    if let Err(refusal) = crate::mcp::shapes::Known::forget_server(layout, name) {
        return Outcome::err(format!("`{name}` was not removed: its approved tool definitions could not be cleared: {refusal}. Repair that record and retry; its configuration and standing permissions were kept.\n"));
    }
    let dropped = match crate::config::edit::drop_entries_and_unset(&file, "grants", &|tool| tool.starts_with(&prefix), &["mcp", "servers", name]) {
        Ok(dropped) => dropped,
        Err(refusal) => {
            let declared = config.get(&format!("mcp.servers.{name}")).map(|entry| &entry.origin).filter(|origin| origin.file.as_deref() != Some(file.as_path()));
            return Outcome::err(match declared {
                Some(origin) => format!(
                    "Removal of `{name}` did not finish: {refusal}. `{name}` is declared in the {}{}; remove it there. Its saved tool definitions were cleared.\n",
                    origin.describe(),
                    origin.file.as_ref().map(|at| format!(" at {}", at.display())).unwrap_or_default()
                ),
                None => format!("Removal of `{name}` did not finish: {refusal}. Its saved tool definitions were cleared; inspect the configuration, repair its path and retry.\n"),
            });
        }
    };
    crate::security::trust_log::tell_whoever_acted_if_unkept(crate::security::trust_log::note_a_setting(layout, "grants", &format!("removed {dropped} standing permissions for `{prefix}` tools when `{name}` was removed")));
    Outcome::ok(format!(
        "Removed `{name}` from {}.\n  A running session keeps its connection until \
         it ends; removed standing permissions stop applying before its next action.\n  {dropped} standing permission{} removed; a server added under this name asks for its own.\n",
        file.display(), if dropped == 1 { "" } else { "s" }
    ))
}

pub fn client_status(config: &crate::config::Config, name: Option<&str>) -> Outcome {
    let (declared, unsupported) = crate::mcp::stdio::configured_with_faults(config);
    if let Some(name) = name
        && !declared.iter().any(|s| s.name == name)
        && !unsupported.iter().any(|s| s.name == name)
    {
        return Outcome::err(if declared.is_empty() && unsupported.is_empty() {
            format!("`{name}` is not configured, and no MCP server is. `resolute mcp list`.\n")
        } else {
            format!(
                "`{name}` is not a configured MCP server. `resolute mcp list` shows the ones \
                 that are.\n"
            )
        });
    }
    let servers = list_named(config, name);
    let wanted: Vec<&Listed> = servers
        .iter()
        .filter(|s| name.is_none_or(|n| s.name == n))
        .collect();
    if wanted.is_empty() {
        return Outcome::ok(
            "No MCP servers configured.\n  Add one with `resolute mcp add <name> --command \
             <program>`.\n"
                .to_string(),
        );
    }

    let declared = crate::mcp::stdio::configured_with_faults(config).0;
    let mut out = String::new();
    for server in wanted {
        let block = declared.iter().find(|s| s.name == server.name);
        out.push_str(&format!(
            "{}  {}\n",
            server.name,
            if server.connected {
                "connected"
            } else {
                "not connected"
            }
        ));
        if let Some(block) = block {
            out.push_str(&format!(
                "  transport:    {}\n  reached at:   {}\n  trust level:  {}\n  \
                 auto_connect: {}\n",
                block.transport.as_str(),
                if block.args.is_empty() {
                    crate::mcp::stdio::endpoint_for_display(&block.command)
                } else {
                    format!(
                        "{} {}",
                        crate::mcp::stdio::endpoint_for_display(&block.command),
                        block.args.join(" ")
                    )
                },
                block.trust.as_str(),
                block.auto_connect,
            ));
            if let Some(notice) = &block.scope_notice {
                out.push_str(&format!("  scope:        {notice}\n"));
            }
        }
        out.push_str(&format!("  {}\n\n", crate::cli::table::cell(&server.detail)));
    }
    Outcome::ok(out)
}

pub fn auth(
    layout: &crate::storage::Layout,
    config: &crate::config::Config,
    name: &str,
    read_credential: &mut dyn FnMut(&str) -> std::io::Result<Option<String>>,
) -> Outcome {
    auth_and_whether_stored(layout, config, name, read_credential).0
}

pub(crate) fn auth_and_whether_stored(
    layout: &crate::storage::Layout,
    config: &crate::config::Config,
    name: &str,
    read_credential: &mut dyn FnMut(&str) -> std::io::Result<Option<String>>,
) -> (Outcome, bool) {
    let mut stored = false;
    let said = auth_storing(layout, config, name, read_credential, &mut stored);
    (said, stored)
}

fn auth_storing(
    layout: &crate::storage::Layout,
    config: &crate::config::Config,
    name: &str,
    read_credential: &mut dyn FnMut(&str) -> std::io::Result<Option<String>>,
    stored: &mut bool,
) -> Outcome {
    let (declared, unsupported) = crate::mcp::stdio::configured_with_faults(config);

    let configured = declared.iter().find(|s| s.name == name);
    let known = configured.is_some() || unsupported.iter().any(|f| f.name == name);
    if !known {
        return Outcome::err(format!(
            "`{name}` is not a configured MCP server, so there is nothing to authenticate. \
             `resolute mcp list` shows the ones that are, and a new one is a \
             `[mcp.servers.{name}]` block.\n"
        ));
    }

    if let Some(server) = configured
        && server.transport == crate::mcp::Transport::Stdio
    {
        return Outcome::err(format!(
            "`{name}` is a `stdio` server - a local program, with no request to put an \
             Authorization header on. Put its credential in the server's declared env block or an approved private credential file, never in command or args.\n"
        ));
    }

    let entered = match read_credential(&format!("Credential for `{name}`")) {
        Ok(Some(value)) => value,
        Ok(None) => return Outcome::ok(format!("No credential stored for `{name}`.\n")),
        Err(err) => return Outcome::err(format!("could not read the credential: {err}\n")),
    };
    let entered = entered.trim().to_string();
    if entered.is_empty() {
        return Outcome::ok(format!(
            "No credential stored for `{name}`: nothing was entered.\n"
        ));
    }

    if let Err(refusal) = crate::daemon::settings_input::operator_value_refusal(&format!("mcp.servers.{name}.auth_token"), &entered, true) {
        return Outcome::err(format!("{}\n", refusal.message()));
    }
    let secret_key = format!("mcp.{name}.auth_token");
    if let Err(err) = crate::config::edit::set_secret(
        &layout.config(),
        &layout.secrets(),
        &format!("mcp.servers.{name}.auth_token"),
        &secret_key,
        &entered,
    ) {
        return Outcome::err(format!("could not store the credential: {}\n", err));
    }
    let mut said = format!(
        "Credential stored for `{name}`.\n  \
         secret:  {} (mode 600)\n  \
         config:  [mcp.servers.{name}] auth_token = \"secrets:{secret_key}\"\n",
        layout.secrets().display()
    );
    if configured.is_some_and(|server| server.oauth.is_some()) {
        let refresh = match read_credential(&format!(
            "Refresh token for `{name}` (empty keeps the one stored)"
        )) {
            Ok(entered) => entered.map(|value| value.trim().to_string()).unwrap_or_default(),
            Err(err) => return Outcome::err(format!("{said}could not read the refresh token: {err}\n")),
        };
        if !refresh.is_empty() {
            if let Err(refusal) = crate::daemon::settings_input::operator_value_refusal(&format!("mcp.servers.{name}.refresh_token"), &refresh, true) {
                return Outcome::err(format!("{said}{}\n", refusal.message()));
            }
            let refresh_key = format!("mcp.{name}.refresh_token");
            if let Err(err) = crate::config::edit::set_secret(
                &layout.config(),
                &layout.secrets(),
                &format!("mcp.servers.{name}.refresh_token"),
                &refresh_key,
                &refresh,
            ) {
                return Outcome::err(format!("{said}could not store the refresh token: {err}\n"));
            }
            said.push_str(&format!(
                "  config:  [mcp.servers.{name}] refresh_token = \"secrets:{refresh_key}\"\n"
            ));
        }
    }
    said.push_str("Check it with `resolute mcp list`.\n");
    *stored = true;
    Outcome::ok(said)
}

pub fn servers_document(
    config: &crate::config::Config,
    name: Option<&str>,
) -> Result<(serde_json::Value, bool), Outcome> {
    let (declared, unsupported) = crate::mcp::stdio::configured_with_faults(config);
    if let Some(name) = name
        && !declared.iter().any(|s| s.name == name)
        && !unsupported.iter().any(|s| s.name == name)
    {
        return Err(Outcome::err(format!(
            "`{name}` is not a configured MCP server. `resolute mcp list` shows the ones \
             that are.\n"
        )));
    }
    let servers = list_named(config, name);
    let wanted: Vec<&Listed> = servers
        .iter()
        .filter(|s| name.is_none_or(|n| s.name == n))
        .collect();
    let rows: Vec<serde_json::Value> = wanted
        .iter()
        .map(|server| {
            let block = declared.iter().find(|s| s.name == server.name);
            serde_json::json!({
                "name": server.name,
                "connected": server.connected,
                "reached_at": server.reached_at,
                "detail": server.detail,
                "transport": block.map(|b| b.transport.as_str()),
                "trust": block.map(|b| b.trust.as_str()),
                "auto_connect": block.map(|b| b.auto_connect),
                "scope": block.and_then(|b| b.scope_notice.clone()),
            })
        })
        .collect();
    let all_connected = wanted.iter().all(|s| s.connected);
    Ok((serde_json::json!({ "servers": rows }), all_connected))
}

pub fn list(config: &crate::config::Config) -> Vec<Listed> {
    list_named(config, None)
}

fn list_named(config: &crate::config::Config, name: Option<&str>) -> Vec<Listed> {
    let (declared, unsupported) = crate::mcp::stdio::configured_with_faults(config);
    let registry = crate::mcp::stdio::Registry::probe(config, name);

    let command_of = |name: &str| {
        declared
            .iter()
            .find(|s| s.name == name)
            .map(|s| {
                let reached = crate::mcp::stdio::endpoint_for_display(&s.command);
                let how = if s.args.is_empty() {
                    reached
                } else {
                    format!("{reached} {}", s.args.join(" "))
                };
                match s.transport {
                    crate::mcp::Transport::Stdio => how,
                    other => format!("{}  {how}", other.as_str()),
                }
            })
            .unwrap_or_default()
    };

    let scope_notice = |name: &str| {
        declared
            .iter()
            .find(|s| s.name == name)
            .and_then(|s| s.scope_notice.clone())
    };

    let mut out: Vec<Listed> = registry
        .servers
        .iter()
        .map(|server| Listed {
            name: server.name.clone(),
            reached_at: command_of(&server.name),
            connected: true,
            detail: {
                let tools = if server.tools.is_empty() {
                    "connected, no tools declared".to_string()
                } else {
                    server
                        .tools
                        .iter()
                        .map(|t| t.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                let mut lines = vec![tools];
                lines.extend(server.refused_tools.iter().cloned());
                let detail = lines.join("\n                 ");
                with_scope_notice(detail, scope_notice(&server.name))
            },
        })
        .chain(
            declared
                .iter()
                .filter(|server| !server.auto_connect)
                .map(|server| Listed {
                    name: server.name.clone(),
                    reached_at: command_of(&server.name),
                    connected: false,
                    detail: with_scope_notice(
                        crate::mcp::stdio::held_back_reason(&server.name),
                        scope_notice(&server.name),
                    ),
                }),
        )
        .chain(registry.failed.iter().map(|(name, reason)| Listed {
            name: name.clone(),
            reached_at: command_of(name),
            connected: false,
            detail: with_scope_notice(reason.clone(), scope_notice(name)),
        }))
        .chain(unsupported.iter().map(|fault| Listed {
            name: fault.name.clone(),
            reached_at: String::new(),
            connected: false,
            detail: fault.reason.clone(),
        }))
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

pub fn render_list(servers: &[Listed]) -> String {
    if servers.is_empty() {
        return "No MCP servers configured.\n  Add one under `[mcp.servers.<name>]` with a \
                `command` and optional `args`.\n"
            .to_string();
    }
    let width = servers.iter().map(|s| crate::cli::table::cell(&s.name).display_columns()).max().unwrap_or(0);
    let mut out = String::new();
    for server in servers {
        out.push_str(&format!(
            "  {}  {:<width$}  {}\n",
            crate::cli::table::cell(if server.connected { "[ ok ]" } else { "[FAIL]" } ),
            crate::cli::table::cell(&(server.name)),
            crate::cli::table::cell(&(server.detail)),
            width = width
        ));
        if !server.reached_at.is_empty() {
            out.push_str(&format!(
                "          {:<width$}  {}\n",
                "",
                crate::cli::table::cell(&(server.reached_at)),
                width = width
            ));
        }
    }
    let connected = servers.iter().filter(|s| s.connected).count();
    out.push_str(&format!("\n{connected} of {} connected.\n", servers.len()));
    out
}
#[cfg(test)]
mod tests {

    fn operator_token_generate(layout: &crate::storage::Layout, policy: crate::storage::perms::Policy, args: &[&str]) -> super::Outcome {
        let _held_root = crate::storage::Layout::hold_for_this_thread(layout.root());
        super::token_generate(layout, policy, args)
    }

    #[test]
    fn a_failed_server_removal_keeps_its_retryable_configuration() {
        let layout = layout("remove-failure");
        let text = "[mcp.servers.files]\ncommand = \"files-server\"\n[[grants]]\ntool = \"mcp__files__write\"\nscope = \"write:**\"\n";
        std::fs::write(layout.config(), text).unwrap();
        let shapes = layout.root().join("mcp/tool-shapes.json");
        std::fs::create_dir_all(&shapes).unwrap();
        let failed = remove(&layout, &crate::config::from_str_for_test(text), "files");
        assert!(!failed.ok, "removal was reported complete while approvals remain: {}", failed.text);
        assert_eq!(std::fs::read_to_string(layout.config()).unwrap(), text);
        std::fs::remove_dir(&shapes).unwrap();
        let retry = remove(&layout, &crate::config::from_str_for_test(text), "files");
        assert!(retry.ok, "{}", retry.text);
        assert!(!std::fs::read_to_string(layout.config()).unwrap().contains("mcp__files__write"));
        std::fs::remove_dir_all(layout.root()).unwrap();
    }

    #[test]
    fn a_failed_server_add_does_not_reserve_an_incomplete_name() {
        use std::os::unix::fs::PermissionsExt;
        let layout = layout("add-failure");
        std::fs::write(layout.config(), "").unwrap();
        let config = crate::config::from_str_for_test("");
        let spec = NewServer { transport: Some("stdio".into()), command: Some("notes-server".into()), args: Vec::new(), url: None, socket_path: None, trust: Some("full".into()) };
        let calls = std::cell::Cell::new(0);
        let failed = add_checked(&layout, &config, "notes", &spec, &|| {
            calls.set(calls.get()+1);
            if calls.get()==2 { std::fs::set_permissions(layout.root(), std::fs::Permissions::from_mode(0o500)).unwrap(); }
        });
        std::fs::set_permissions(layout.root(), std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(!failed.ok, "the read-only fault did not fire: {}", failed.text);
        let saved = std::fs::read_to_string(layout.config()).unwrap();
        assert!(saved.is_empty(), "failed add published a partial server: {saved}");
        let retry = add(&layout, &crate::config::from_str_for_test(&saved), "notes", &spec);
        assert!(retry.ok, "retry could not use the same name: {}", retry.text);
        let saved = std::fs::read_to_string(layout.config()).unwrap();
        assert!(saved.contains("notes-server") && saved.contains("trust_level = \"full\""));
        std::fs::remove_dir_all(layout.root()).unwrap();
    }

    #[test]
    fn a_stop_says_how_long_it_lasts_from_what_the_next_daemon_start_reads() {
        let layout = layout("stop-lasts");
        std::fs::write(layout.config(), "[mcp_server]\nenabled = false\n").unwrap();
        let off = crate::mcp::listen::starts_with_the_daemon(layout.root());
        std::fs::write(layout.config(), "[mcp_server]\nenabled = true\n").unwrap();
        let on = crate::mcp::listen::starts_with_the_daemon(layout.root());
        let _ = std::fs::remove_dir_all(layout.root());
        assert_eq!((off, on), (Some(false), Some(true)), "the next daemon start's setting was not read from the configuration");
        let kept_off = how_long_it_stays_stopped(&serde_json::json!({"stopped": true, "starts_with_the_daemon": false}));
        assert!(kept_off.contains("stays stopped") && kept_off.contains("mcp server start"), "{kept_off}");
        let unknown = how_long_it_stays_stopped(&serde_json::json!({"stopped": true}));
        assert!(unknown.contains("until the daemon next starts"), "a stop whose next start could not be read was not bounded: {unknown}");
    }

    #[test]
    fn removing_a_server_revokes_only_its_standing_permissions() {
        let layout = layout("remove-grants");
        let text = "[mcp.servers.files]\ncommand = \"files-server\"\n[[grants]]\ntool = \"mcp__files__write\"\nscope = \"write:**\"\n[[grants]]\ntool = \"mcp__files__read\"\nscope = \"evidence:**\"\n[[grants]]\ntool = \"mcp__files_extra__write\"\nscope = \"write:**\"\n";
        std::fs::write(layout.config(), text).unwrap();
        let config = crate::config::from_str_for_test(text);
        let before = crate::sandbox::grants::standing_from_layered(&config);
        assert_eq!(before.len(), 3, "the control did not load three standing grants");
        assert!(before.iter().any(|grant| grant.covers("mcp__files__write", "write", "./payload.txt")));
        let answer = remove(&layout, &config, "files");
        assert!(answer.ok, "{}", answer.text);
        let saved = std::fs::read_to_string(layout.config()).unwrap();
        assert!(!saved.contains("mcp__files__"), "removed server permissions survived: {saved}");
        assert!(saved.contains("mcp__files_extra__write"), "another server lost its permission");
        let after = crate::sandbox::grants::standing_from_layered(&crate::config::from_str_for_test(&saved));
        assert_eq!(after.len(), 1);
        assert!(!after.iter().any(|grant| grant.covers("mcp__files__write", "write", "./payload.txt")));
        assert!(after.iter().any(|grant| grant.covers("mcp__files_extra__write", "write", "./payload.txt")));

        assert!(answer.text.contains("2 standing permission"), "{}", answer.text);
        eprintln!("removed server: two grants revoked; similarly named server: grant retained");
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn a_server_whose_name_has_a_dot_is_refused_on_load_and_really_removed_by_remove() {
        let layout = layout("remove-dotted");
        let text = "[mcp.servers.\"my.server\"]\ncommand = \"files-server\"\n[mcp.servers.kept]\ncommand = \"kept-server\"\n";
        std::fs::write(layout.config(), text).unwrap();
        let config = crate::config::from_str_for_test(text);
        let (started, refused) = crate::mcp::stdio::configured_with_faults(&config);
        let answer = remove(&layout, &config, "my.server");
        let saved = std::fs::read_to_string(layout.config()).unwrap();
        let _ = std::fs::remove_dir_all(layout.root());
        assert!(started.iter().any(|server| server.name == "kept"), "the control failed: the plain server did not load");
        assert!(!started.iter().any(|server| server.name == "my.server"), "a server named with a `.` that `mcp add` refuses was loaded and started");
        assert!(refused.iter().any(|fault| fault.name == "my.server" && fault.reason.contains("my-server")), "the refusal does not say how to rename the server: {:?}", refused.iter().map(|fault| &fault.reason).collect::<Vec<_>>());
        assert!(!(answer.ok && saved.contains("my.server")), "`mcp remove` said it removed `my.server` and left it in config.toml: {}\n{saved}", answer.text);
        assert!(answer.ok, "`mcp remove` did not remove a server whose name has a `.`: {}", answer.text);
        assert!(saved.contains("[mcp.servers.kept]"), "removing one server removed another: {saved}");
    }

    #[test]
    fn removing_a_server_that_is_not_in_the_file_does_not_say_it_was_removed() {
        let layout = layout("remove-not-in-file");
        std::fs::write(layout.config(), "[mcp.servers.kept]\ncommand = \"kept-server\"\n").unwrap();
        let config = crate::config::from_str_for_test("[mcp.servers.elsewhere]\ncommand = \"elsewhere-server\"\n");
        let answer = remove(&layout, &config, "elsewhere");
        let _ = std::fs::remove_dir_all(layout.root());
        assert!(!answer.ok, "`mcp remove` said it removed a server config.toml does not hold: {}", answer.text);
        assert!(answer.text.contains("mcp.servers.elsewhere"), "the refusal does not name what was not there: {}", answer.text);
    }

    #[test]
    fn removing_a_server_another_layer_declares_names_that_layer() {
        let layout = layout("remove-names-the-layer");
        std::fs::write(layout.config(), "[mcp.servers.kept]\ncommand = \"kept-server\"\n").unwrap();
        let config = crate::config::from_str_for_test("[mcp.servers.elsewhere]\ncommand = \"elsewhere-server\"\n");
        let answer = remove(&layout, &config, "elsewhere");
        let _ = std::fs::remove_dir_all(layout.root());
        assert!(!answer.ok, "the control failed: {}", answer.text);
        assert!(answer.text.contains("declared in the project config") && answer.text.contains("<test>"), "a refusal for a server another layer declares does not say where it is declared: {}", answer.text);
    }

    #[test]
    fn a_relay_test_whose_checks_failed_is_not_a_pass() {
        let config = crate::config::from_str_for_test(
            "[[mcp_relay]]\nid = \"r1\"\nsource = \"notes\"\ntarget = \"mail\"\nallowed_tools = [\"send\"]\n",
        );
        let tested = relay_test(&config, "r1");
        assert!(tested.text.contains("NOT A CONFIGURED MCP SERVER"), "the control failed: the check never ran: {}", tested.text);
        assert!(!tested.ok, "a relay whose servers are not configured passed its test: {}", tested.text);
    }

    #[test]
    fn a_status_over_a_token_store_that_cannot_be_read_says_so_and_fails() {
        let data = serde_json::json!({"running": true, "transports": ["unix"], "clients": [], "tokens_issued": 0, "tokens_unreadable": "tokens.json is not JSON"});
        let said = outcome_of_status(&data);
        assert!(!said.ok && said.text.contains("could not be read") && !said.text.contains("tokens       0"), "{}", said.text);
        let fine = outcome_of_status(&serde_json::json!({"running": true, "transports": ["unix"], "clients": [], "tokens_issued": 2}));
        assert!(fine.ok && fine.text.contains("tokens       2"), "the control failed: {}", fine.text);
    }

    use super::*;
    use serde_json::json;

    fn layout(tag: &str) -> crate::storage::Layout {
        let dir = crate::storage::scratch::root()
            .join(format!("resolute-mcpcli-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        crate::storage::Layout::at(dir)
    }

    #[test]
    fn adding_a_server_is_written_up_as_a_change_to_what_this_machine_runs() {
        let layout = layout("add-noted");
        let config = crate::config::from_str_for_test("");
        let spec = NewServer {
            transport: Some("stdio".into()),
            command: Some("notes-server".into()),
            args: Vec::new(),
            url: None,
            socket_path: None,
            trust: Some("full".into()),
        };
        let added = add(&layout, &config, "notes", &spec);
        assert!(added.ok, "the fixture could not add a server: {}", added.text);
        let log = std::fs::read_to_string(layout.daemon_log()).unwrap_or_default();
        assert!(
            log.contains("mcp.servers.notes.trust_level") && log.contains("was set to `full`"),
            "a server added at trust full was not written up as a control change: {log}"
        );
    }

    #[test]
    fn stdio_auth_names_a_private_credential_path_instead_of_arguments() {
        let layout = layout("stdio-auth-repair");
        let config = crate::config::from_str_for_test("[mcp.servers.notes]\ncommand = \"notes-server\"\n");
        let mut read = |_: &str| -> std::io::Result<Option<String>> { panic!("stdio auth must not read a credential") };
        let result = auth(&layout, &config, "notes", &mut read);
        assert!(!result.ok);
        assert!(result.text.contains("env block") && result.text.contains("private credential file"), "{}", result.text);
        assert!(!result.text.contains("Pass its credential in `command` or `args`"));
    }

    #[test]
    fn listing_tokens_from_a_store_that_cannot_be_read_does_not_report_success() {
        let layout = layout("tokens-unreadable");
        let path = tokens::store_path(&layout);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{ not json").unwrap();
        let listed = token_list(&layout);
        assert!(!listed.ok, "a token store nobody could read was listed as a success: {}", listed.text);
        let _ = std::fs::remove_file(&path);
        assert!(token_list(&layout).ok, "the control: an absent store is an empty list, not a failure");
    }

    #[test]
    fn the_command_a_tool_refusal_names_issues_a_token() {
        let layout = layout("named-road");
        let project = layout.root().join("project");
        std::fs::create_dir_all(&project).unwrap();
        let named = crate::mcp::provider::A_TOKEN_FOR_MORE_TOOLS
            .replace("<tools>", "memory")
            .replace("<path>", &project.display().to_string());
        let args: Vec<&str> = named.split(' ').skip_while(|word| *word != "generate").skip(1).collect();
        let outcome = operator_token_generate(&layout, crate::storage::perms::Policy::default(), &args);
        assert!(outcome.ok, "the command a refused client is told to have its owner run is itself refused: {}", outcome.text);
    }

    #[test]
    fn a_limited_token_with_no_tools_is_refused_rather_than_issued_useless() {
        let outcome = operator_token_generate(
            &layout("limited-empty"),
            crate::storage::perms::Policy::default(),
            &["--trust", "limited"],
        );
        assert!(!outcome.ok);
        assert!(outcome.text.contains("--tools"), "{}", outcome.text);
    }

    #[test]
    fn tools_on_a_non_limited_token_is_refused_rather_than_ignored() {
        let outcome = operator_token_generate(
            &layout("operator-tools"),
            crate::storage::perms::Policy::default(),
            &["--trust", "operator", "--tools", "Read"],
        );
        assert!(!outcome.ok);
        assert!(outcome.text.contains("only applies to a `limited` token"));
    }

    #[test]
    fn a_limited_token_can_be_given_resource_reads() {
        let outcome = operator_token_generate(
            &layout("limited-resources"),
            crate::storage::perms::Policy::default(),
            &["--trust", "limited", "--tools", &format!("Read,{}", crate::mcp::RESOURCE_RELAY_TOOL)],
        );
        assert!(outcome.ok, "a limited token could not be given the scope a resource read needs: {}", outcome.text);
    }

    #[test]
    fn a_limited_token_can_be_given_the_memory_reads_by_the_name_the_check_uses() {
        let outcome = operator_token_generate(
            &layout("limited-memory"),
            crate::storage::perms::Policy::default(),
            &["--trust", "limited", "--tools", &format!("Read,{}", crate::memory::TOOL)],
        );
        assert!(outcome.ok, "a limited token could not be given the name memory reads are checked against: {}", outcome.text);
    }

    #[test]
    fn a_limited_token_can_be_given_the_prompt_library_reads_by_the_name_the_check_uses() {
        let outcome = operator_token_generate(
            &layout("limited-prompts"),
            crate::storage::perms::Policy::default(),
            &["--trust", "limited", "--tools", &format!("Read,{}", crate::mcp::PROMPT_LIBRARY_TOOL)],
        );
        assert!(outcome.ok, "a limited token could not be given the name prompt reads are checked against: {}", outcome.text);
    }

    #[test]
    fn the_prompt_library_scope_is_not_a_method_a_relayed_server_answers() {
        for protocol_method in ["prompts/get", "prompts/list", crate::mcp::RESOURCE_RELAY_TOOL, "resources/list", "tools/call", "tools/list"] {
            assert_ne!(crate::mcp::PROMPT_LIBRARY_TOOL, protocol_method, "the prompt library's token scope shares its name with an MCP method a relayed server answers");
        }
    }

    #[test]
    fn a_token_scoped_to_a_tool_that_does_not_exist_is_refused() {
        let outcome = operator_token_generate(
            &layout("bad-tool"),
            crate::storage::perms::Policy::default(),
            &["--trust", "limited", "--tools", "Teleport"],
        );
        assert!(!outcome.ok);
        assert!(outcome.text.contains("Teleport"));
    }

    #[test]
    fn generating_prints_the_secret_once_and_listing_never_does() {
        let layout = layout("generate");
        let outcome = operator_token_generate(&layout, crate::storage::perms::Policy::default(), &[]);
        assert!(outcome.ok, "{}", outcome.text);
        let secret = outcome
            .text
            .lines()
            .find(|line| line.trim().len() == 64)
            .expect("the plaintext token is printed")
            .trim()
            .to_string();

        let listed = token_list(&layout);
        assert!(listed.ok);
        assert!(
            !listed.text.contains(&secret),
            "`token list` must never print a secret"
        );
        assert!(listed.text.contains("tok_"));
    }

    #[test]
    fn a_stopped_server_says_so_and_says_how_to_start_it() {
        let text = render_status(&json!({"running": false, "enabled": false}));
        assert!(text.contains("not running"));
        assert!(text.contains("resolute mcp server start"));
    }

    #[test]
    fn enabled_but_not_running_reads_as_a_failure_not_a_choice() {
        let text = render_status(&json!({"running": false, "enabled": true}));
        assert!(text.contains("failed to start"), "{text}");
    }

    #[test]
    fn a_running_server_says_how_each_transport_is_framed() {
        let text = render_status(&json!({
            "running": true,
            "transports": ["unix", "websocket", "sse"],
            "unix_socket": "/run/r.sock",
        }));
        assert!(text.contains("unix (newline-delimited)"), "{text}");
        assert!(text.contains("websocket (WebSocket text frames)"), "{text}");
        assert!(text.contains("sse (SSE events)"), "{text}");
        assert_ne!(
            crate::mcp::limits::framing(crate::mcp::Transport::UnixSocket),
            crate::mcp::limits::framing(crate::mcp::Transport::WebSocket)
        );
    }

    #[test]
    fn an_unrecognized_transport_name_is_not_given_a_framing() {
        let text = render_status(&json!({
            "running": true,
            "transports": ["quic"],
        }));
        assert!(text.contains("transports   quic ("), "{text}");
        assert!(!text.contains("quic (newline"), "{text}");
    }

    #[test]
    fn no_clients_is_a_sentence_not_an_empty_table() {
        assert_eq!(render_clients(&[]), "No MCP clients are connected.");
    }

    #[test]
    fn a_connected_client_row_names_its_trust_level() {
        let text = render_clients(&[json!({
            "client_id": 3,
            "trust": "monitor",
            "transport": "unix",
            "connected_sec": 12,
            "name": "dashboard",
        })]);
        assert!(text.contains("monitor"));
        assert!(text.contains("dashboard"));
    }

    #[test]
    fn an_unauthenticated_client_is_labeled_rather_than_blank() {
        let text = render_clients(&[json!({
            "client_id": 1,
            "trust": Value::Null,
            "transport": "unix",
            "connected_sec": 0,
            "name": "",
        })]);
        assert!(text.contains("(unauthenticated)"), "{text}");
    }
}

#[cfg(test)]
mod a_stored_credential_is_known_by_a_flag {
    fn signed_in(entered: Option<&'static str>) -> (super::Outcome, bool) {
        let home = crate::storage::scratch::root().join(format!("mcp-auth-stored-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("config.toml"), "[mcp.servers.probe]\ntransport = \"sse\"\nurl = \"https://127.0.0.1:9/sse\"\n").unwrap();
        let config = crate::config::load_for_the_daemon(&home).unwrap();
        let layout = crate::storage::Layout::at(&home);
        let mut asked = 0;
        let mut read = |_: &str| { asked += 1; Ok(if asked == 1 { entered.map(str::to_string) } else { None }) };
        let answered = super::auth_and_whether_stored(&layout, &config, "probe", &mut read);
        let _ = std::fs::remove_dir_all(&home);
        answered
    }

    #[test]
    fn a_stored_credential_is_reported_stored_whatever_its_words() {
        let (said, stored) = signed_in(Some("a-token-value"));
        assert!(said.ok && stored, "a credential that was stored was not reported as stored: {}", said.text);
        let (said, stored) = signed_in(None);
        assert!(said.ok && !stored, "the control failed: nothing entered was reported as stored: {}", said.text);
    }
}

#[cfg(test)]
mod token_guard {
    use std::process::Command;

struct Fixture(std::path::PathBuf);

impl Fixture {
    fn new(label: &str) -> Self {
        let root = crate::storage::scratch::root().join(format!(
            "credential-gate-{label}-{}",
            crate::session::live::new_id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        Self(root)
    }

    fn store(&self) -> std::path::PathBuf {
        crate::mcp::tokens::store_path(&crate::storage::Layout::at(&self.0))
    }

    fn id(&self) -> String {
        crate::mcp::tokens::Store::load(self.store())
            .tokens()
            .first()
            .unwrap()
            .id
            .clone()
    }

    fn child(&self, mode: &str, owner: bool) -> Command {
        let mut child = Command::new(std::env::current_exe().unwrap());
        child
            .args([
                "--exact",
                "cli::mcp_cmd::token_guard::token_mutation_child",
                "--ignored",
                "--nocapture",
            ])
            .env("TOKEN_GATE_ROOT", &self.0)
            .env("TOKEN_GATE_MODE", mode)
            .env("TOKEN_GATE_VERB", "generate")
            .env("RESOLUTE_HOME", &self.0)
            .env_remove(crate::sandbox::kill::PROCESS_OWNER);
        if owner {
            child.env(crate::sandbox::kill::PROCESS_OWNER, "fixture-owner");
        }
        child
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_tool_tree_cannot_mint_an_operator_mcp_token() {
    let fixture = Fixture::new("module");
    let control = fixture.child("leaf", false).output().unwrap();
    assert!(
        control.status.success(),
        "the unmarked control did not finish"
    );
    assert_eq!(std::fs::read(fixture.0.join("result")).unwrap(), b"minted");
    let before = std::fs::read(fixture.store()).unwrap();
    for (mode, verb) in [
        ("leaf", "generate"),
        ("cleared-descendant", "generate"),
        ("leaf", "rotate"),
        ("leaf", "revoke"),
    ] {
        let refused = fixture
            .child(mode, true)
            .env("TOKEN_GATE_VERB", verb)
            .env("TOKEN_GATE_ID", fixture.id())
            .output()
            .unwrap();
        assert!(refused.status.success(), "the marked child did not finish");
        let reason = std::fs::read_to_string(fixture.0.join("result")).unwrap();
        assert!(
            reason.contains("tool tree") && reason.contains("own terminal"),
            "a marked token mutation was not refused"
        );
        assert!(
            std::fs::read(fixture.store()).unwrap() == before,
            "the refused token mutation changed the store"
        );
    }
}

#[test]
#[ignore]
fn token_mutation_child() {
    let root = std::path::PathBuf::from(std::env::var_os("TOKEN_GATE_ROOT").unwrap());
    if std::env::var("TOKEN_GATE_MODE").unwrap() == "cleared-descendant" {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "cli::mcp_cmd::token_guard::token_mutation_child",
                "--ignored",
                "--nocapture",
            ])
            .env("TOKEN_GATE_MODE", "leaf")
            .env_remove(crate::sandbox::kill::PROCESS_OWNER);
        assert!(
            command.output().unwrap().status.success(),
            "the cleared descendant did not finish"
        );
        return;
    }
    let layout = crate::storage::Layout::at(&root);
    let _held_root = crate::storage::Layout::hold_for_this_thread(layout.root());
    let verb = std::env::var("TOKEN_GATE_VERB").unwrap();
    let result = match verb.as_str() {
        "generate" => crate::cli::mcp_cmd::token_generate(
            &layout,
            Default::default(),
            &["--trust", "operator"],
        ),
        "rotate" => crate::cli::mcp_cmd::token_rotate(
            &layout,
            Default::default(),
            &std::env::var("TOKEN_GATE_ID").unwrap(),
        ),
        "revoke" => crate::cli::mcp_cmd::token_revoke(
            &layout,
            Default::default(),
            &std::env::var("TOKEN_GATE_ID").unwrap(),
        ),
        _ => panic!("unknown fixture operation"),
    };
    let status = if result.ok {
        "minted"
    } else {
        result.text.as_str()
    };
    std::fs::write(root.join("result"), status).unwrap();
}

}
