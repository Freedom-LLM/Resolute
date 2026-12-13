use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::provider::{ClientHandle, Provider};
use super::rpc;

const WRITER_TICK: Duration = Duration::from_millis(250);

const MAX_LINE_BYTES: u64 = 1024 * 1024;

pub struct Server {
    provider: Arc<Provider>,
    stop: Arc<AtomicBool>,
    owned_path: Option<std::path::PathBuf>,
    wake_port: Option<u16>,
}

impl Server {
    pub(super) fn tcp(provider: Arc<Provider>, stop: Arc<AtomicBool>, port: u16) -> Server {
        Server {
            provider,
            stop,
            owned_path: None,
            wake_port: Some(port),
        }
    }
}

impl Server {
    pub fn provider(&self) -> &Arc<Provider> {
        &self.provider
    }

    pub fn stop(&self) {
        if self.stop.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Some(path) = &self.owned_path {
            let _ = UnixStream::connect(path);
        }
        if let Some(port) = self.wake_port {
            let _ = std::net::TcpStream::connect(("127.0.0.1", port));
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
        if let Some(path) = &self.owned_path {
            let _ = std::fs::remove_file(path);
        }
    }
}

pub fn unsupported(settings: &super::provider::Settings) -> Vec<String> {
    settings
        .transports
        .iter()
        .filter_map(|transport| match transport {
            super::Transport::Stdio
            | super::Transport::UnixSocket
            | super::Transport::SseHttp
            | super::Transport::WebSocket => None,
        })
        .collect()
}

pub fn serve_unix(
    provider: Arc<Provider>,
    policy: crate::storage::perms::Policy,
) -> Result<Server, String> {
    let path = provider.settings().unix_socket.clone();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    match std::fs::symlink_metadata(&path) {
        Ok(found) if std::os::unix::fs::FileTypeExt::is_socket(&found.file_type()) => {
            if UnixStream::connect(&path).is_err() {
                let _ = std::fs::remove_file(&path);
            }
        }
        Ok(_) => {
            return Err(format!(
                "{} is already there and is not a socket, so the MCP server does not replace it. \
                 Move it aside or set `mcp_server.unix_socket` to another path.",
                path.display()
            ));
        }
        Err(_) => {}
    }
    let listener = UnixListener::bind(&path)
        .map_err(|e| format!("cannot bind the MCP socket at {}: {}", path.display(), crate::daemon::socket::why_no_socket_binds_at(&path, e, "mcp_server.unix_socket")))?;
    if let Err(err) = set_mode(&path, policy.mode_for(crate::storage::perms::Class::Data)) {
        drop(listener);
        let _ = std::fs::remove_file(&path);
        return Err(format!(
            "the MCP socket at {} could not be made private ({err}), so it is not served: \
             anyone the directory lets in could connect to it",
            path.display()
        ));
    }

    let stop = Arc::new(AtomicBool::new(false));
    let server = Server {
        provider: Arc::clone(&provider),
        stop: Arc::clone(&stop),
        owned_path: Some(path),
        wake_port: None,
    };

    std::thread::Builder::new()
        .name("mcp-accept".to_string())
        .spawn(move || {
            for incoming in listener.incoming() {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(stream) = incoming else { continue };
                let admission = crate::daemon::accept::examine(peer_pid(&stream));
                if !admission.admitted() {
                    let refused = rpc::Response::error(None, rpc::code::FORBIDDEN, &admission.refusal_on("MCP socket", "MCP clients"));
                    crate::daemon::accept::deliver_refusal(stream, format!("{}\n", refused.value()));
                    continue;
                }
                let provider = Arc::clone(&provider);
                let spawned = std::thread::Builder::new()
                    .name("mcp-conn".to_string())
                    .spawn(move || {
                        let Some(uid) = peer_uid(&stream) else { return; };
                        let client = match provider.admit_source(super::Transport::UnixSocket, super::admission::Source::Account(uid)) {
                            Ok(client) => client,
                            Err(why) => {
                                let refused = rpc::Response::error(None, rpc::code::FORBIDDEN, &why);
                                crate::daemon::accept::deliver_refusal(stream, format!("{}\n", refused.value()));
                                return;
                            }
                        };
                        serve_stream(&provider, &client, stream);
                        provider.disconnect(&client);
                    });
                if spawned.is_err() {
                    continue;
                }
            }
        })
        .map_err(|e| format!("cannot start the MCP accept loop: {e}"))?;

    Ok(server)
}

pub(crate) fn peer_pid(stream: &UnixStream) -> Option<u32> {
    use std::os::fd::AsRawFd;
    let mut cred = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: getsockopt writes at most `length` bytes into `cred`, which lives across the call.
    let answered = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut length,
        )
    };
    (answered == 0 && cred.pid > 0).then_some(cred.pid as u32)
}

fn peer_uid(stream: &UnixStream) -> Option<u32> {
    use std::os::fd::AsRawFd;
    let mut cred = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: the live socket is borrowed and cred has room for the peer credentials.
    let answered = unsafe { libc::getsockopt(stream.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&mut cred as *mut libc::ucred).cast(), &mut length) };
    (answered == 0).then_some(cred.uid)
}

fn set_mode(path: &std::path::Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

struct HeldToItsWindow {
    stream: UnixStream,
    provider: Arc<Provider>,
    client: Arc<ClientHandle>,
}

impl std::io::Read for HeldToItsWindow {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        let wait = match self.provider.unproved_for(&self.client) {
            Some(left) if left.is_zero() => {
                let _ = self.stream.shutdown(std::net::Shutdown::Both);
                return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "The client did not authenticate within its window."));
            }
            Some(left) => left,
            None => Duration::from_secs(self.provider.settings().unauthenticated_secs.max(1)),
        };
        self.stream.set_read_timeout(Some(wait))?;
        let read = std::io::Read::read(&mut self.stream, bytes);
        if self.provider.unproved_for(&self.client).is_some_and(|left| left.is_zero()) { let _ = self.stream.shutdown(std::net::Shutdown::Both); }
        read
    }
}

fn serve_stream(provider: &Arc<Provider>, client: &Arc<ClientHandle>, stream: UnixStream) {
    let Ok(write_half) = stream.try_clone() else {
        return;
    };
    let Ok(shutdown_half) = stream.try_clone() else { return; };
    let _ = write_half.set_write_timeout(Some(super::net::A_WRITE_TO_A_CLIENT_FINISHES_WITHIN));
    let outbound = Arc::clone(&client.outbound);
    let writer = std::thread::Builder::new()
        .name("mcp-writer".to_string())
        .spawn(move || pump(outbound, write_half));

    let reader = BufReader::new(HeldToItsWindow {
        stream,
        provider: Arc::clone(provider),
        client: Arc::clone(client),
    });
    read_loop(provider, client, reader);
    if client.trust().is_none() { let _ = shutdown_half.shutdown(std::net::Shutdown::Both); }

    client.outbound.close();
    if let Ok(writer) = writer {
        let _ = writer.join();
    }
}

pub fn serve_stdio(provider: &Arc<Provider>) {
    let Some(client) = provider.admit_client(super::Transport::Stdio) else { return; };
    let outbound = Arc::clone(&client.outbound);
    let writer = std::thread::Builder::new()
        .name("mcp-writer".to_string())
        .spawn(move || pump(outbound, std::io::stdout()));

    read_loop(provider, &client, BufReader::new(std::io::stdin()));

    client.outbound.close();
    if let Ok(writer) = writer {
        let _ = writer.join();
    }
    provider.disconnect(&client);
}

fn pump(outbound: Arc<super::provider::Outbound>, mut sink: impl Write) {
    loop {
        match outbound.pop(WRITER_TICK) {
            Some(line) => {
                if writeln!(sink, "{line}").is_err() || sink.flush().is_err() {
                    outbound.close();
                    return;
                }
                outbound.acknowledge_written();
            }
            None if outbound.is_closed() => return,
            None => {}
        }
    }
}

fn read_past_the_rest_of_the_line(mut reader: impl BufRead) {
    let mut passed = 0u64;
    while passed < 16 * MAX_LINE_BYTES {
        let Ok(held) = reader.fill_buf() else { return };
        if held.is_empty() {
            return;
        }
        if let Some(end) = held.iter().position(|byte| *byte == b'\n') {
            reader.consume(end + 1);
            return;
        }
        let read = held.len();
        reader.consume(read);
        passed += read as u64;
    }
}

fn read_loop(provider: &Arc<Provider>, client: &Arc<ClientHandle>, reader: impl BufRead) {
    let mut reader = reader.take(MAX_LINE_BYTES);
    let mut line = String::new();
    loop {
        reader.set_limit(MAX_LINE_BYTES.saturating_sub(line.len() as u64));
        match reader.read_line(&mut line) {
            Ok(0) => return,
            Ok(_) => {}
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) && !provider
                    .unproved_for(client)
                    .is_some_and(|left| left.is_zero()) =>
            {
                continue;
            }
            Err(_) => return,
        }
        if client.outbound.is_closed() {
            return;
        }
        if line.trim().is_empty() {
            line.clear();
            continue;
        }
        if line.len() as u64 >= MAX_LINE_BYTES {
            client.outbound.push(
                rpc::Response::error(
                    None,
                    rpc::code::INVALID_REQUEST,
                    "Request line exceeds 1 MiB.",
                )
                .line(),
                None,
            );
            read_past_the_rest_of_the_line(reader.into_inner());
            return;
        }

        let text = std::mem::take(&mut line);
        if provider.settle_elicitation(client, &text) {
            continue;
        }
        let response = match rpc::parse(&text) {
            Ok(request) => provider.handle_waiting(client, request),
            Err(response) => Some(response),
        };
        if let Some(response) = response {
            client.outbound.push(response.line(), None);
        }
        if client.outbound.is_closed() {
            return;
        }
    }
}

pub struct Control {
    registry: crate::daemon::registry::Registry,
    layout: crate::storage::Layout,
    settings: super::provider::Settings,
    policy: crate::storage::perms::Policy,
    running: std::sync::Mutex<Option<(Arc<Provider>, Vec<Server>)>>,
    plain_warning: std::sync::Mutex<Option<(String, std::time::Instant)>>,
}

impl Control {
    pub fn new(
        registry: crate::daemon::registry::Registry,
        layout: crate::storage::Layout,
        settings: super::provider::Settings,
        policy: crate::storage::perms::Policy,
    ) -> Control {
        Control {
            registry,
            layout,
            settings,
            policy,
            running: std::sync::Mutex::new(None),
            plain_warning: std::sync::Mutex::new(None),
        }
    }

    pub fn settings(&self) -> &super::provider::Settings {
        &self.settings
    }

    pub fn provider(&self) -> Option<Arc<Provider>> {
        self.running
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|(provider, _)| Arc::clone(provider))
    }

    pub fn start(&self) -> Result<Vec<String>, String> {
        let mut running = self.running.lock().unwrap_or_else(|e| e.into_inner());
        if running.is_some() {
            return Err("The MCP server is already running.".to_string());
        }
        let config = crate::config::load_for_the_daemon(self.layout.root()).map_err(|why| format!("{why}. {}", super::admission::MANUAL))?;
        let security = super::provider::Settings::from_config(&config, &self.layout);
        if !config.get("mcp_server.allow_plain").and_then(|entry| entry.node.as_bool()).unwrap_or(false) {
            let mut admission = super::admission::Admission::load(self.layout.root());
            if admission.plain_consent() { admission.set_plain_consent(false)?; }
        }
        let mut settings = self.settings.clone();
        settings.network_enabled = security.network_enabled;
        settings.allow_plain = security.allow_plain;
        settings.certificate_file = security.certificate_file;
        settings.identity_file = security.identity_file;
        settings.trusted_interfaces = security.trusted_interfaces;
        settings.trusted_ranges = security.trusted_ranges;
        settings.slots = security.slots;
        let provider = Arc::new(Provider::new(
            self.registry.clone(),
            self.layout.clone(),
            settings,
        ));
        let mut notes = Vec::new();
        if let Err(why) = provider.watch_for_a_lockdown() {
            notes.push(format!("The MCP server could not start its lockdown watch ({why}), so a connection from away is closed at its next event or request after a lockdown, not at once. Restart the daemon with `resolute daemon restart` to retry."));
        }
        self.registry.route_elicitation_to(Some(
            Arc::clone(&provider) as Arc<dyn super::elicitation::Route>
        ));
        let mut servers = Vec::new();

        if self.settings.serves(super::Transport::UnixSocket) {
            servers.push(serve_unix(Arc::clone(&provider), self.policy)?);
            notes.push(format!(
                "MCP server listening on {}",
                self.settings.unix_socket.display()
            ));
        }
        if self.settings.serves(super::Transport::SseHttp) {
            servers.push(super::net::serve_sse(Arc::clone(&provider))?);
            notes.push(format!(
                "MCP server listening for SSE/HTTP on 127.0.0.1:{}{}",
                self.settings.sse_port,
                if provider.settings().network_enabled { " and configured private interfaces" } else { "" }
            ));
        }
        if self.settings.serves(super::Transport::WebSocket) {
            servers.push(super::net::serve_websocket(Arc::clone(&provider))?);
            notes.push(format!(
                "MCP server listening for WebSocket on 127.0.0.1:{}{}",
                self.settings.websocket_port,
                if provider.settings().network_enabled { " and configured private interfaces" } else { "" }
            ));
        }

        if servers.is_empty() {
            let mut why = unsupported(&self.settings);
            if why.is_empty() {
                why.push(
                    "No MCP server transport is configured. Add `unix`, `sse` or \
                     `websocket` to `[mcp_server] transports`."
                        .to_string(),
                );
            }
            return Err(why.join("\n"));
        }

        notes.extend(unsupported(&self.settings));
        *running = Some((provider, servers));
        Ok(notes)
    }

    pub fn stop(&self) -> Result<(), String> {
        let mut running = self.running.lock().unwrap_or_else(|e| e.into_inner());
        match running.take() {
            Some((provider, _servers)) => {
                self.registry.route_elicitation_to(None);
                provider.disconnect_everyone("The MCP server was stopped.");
                Ok(())
            }
            None => Err("The MCP server is not running.".to_string()),
        }
    }

    pub fn status(&self) -> serde_json::Value {
        match self.provider() {
            Some(provider) => {
                let mut status = provider.status();
                if let Some(object) = status.as_object_mut() {
                    object.insert("running".into(), serde_json::Value::Bool(true));
                }
                status
            }
            None => serde_json::json!({
                "running": false,
                "enabled": self.settings.enabled,
                "unix_socket": self.settings.unix_socket.display().to_string(),
                "transports": self
                    .settings
                    .transports
                    .iter()
                    .map(|t| t.as_str())
                    .collect::<Vec<_>>(),
                "clients": [],
            }),
        }
    }

    pub fn clients(&self) -> Vec<serde_json::Value> {
        self.provider()
            .map(|provider| provider.client_rows())
            .unwrap_or_default()
    }

    pub fn network_control(&self, action: &str, value: &str) -> Result<serde_json::Value, String> {
        let mut answer = self.network_control_without_restart(action, value)?;
        crate::daemon::restart::after_save(&self.registry, &mut answer);
        Ok(answer)
    }

    fn network_control_without_restart(&self, action: &str, value: &str) -> Result<serde_json::Value, String> {
        match action {
            "list" | "connections" | "disconnect" | "release" | "revoke" | "approve" | "pair_key" | "unpair_key" | "unblock" => {
                let mut status = if let Some(provider) = self.provider() { provider.admission_control(action, value)? }
                else { Provider::new(self.registry.clone(), self.layout.clone(), self.settings.clone()).admission_control(action, value)? };
                let config = crate::config::load_for_the_daemon(self.layout.root()).map_err(|why| format!("{why}. {}", super::admission::MANUAL))?;
                let configured = super::provider::Settings::from_config(&config, &self.layout);
                status["network_enabled"] = serde_json::json!(configured.network_enabled);
                let running = self.running.lock().unwrap_or_else(|e| e.into_inner());
                let network_running = running.as_ref().is_some_and(|(provider, servers)| provider.settings().network_enabled && servers.iter().any(|server| server.wake_port.is_some() && !server.stop.load(Ordering::SeqCst)));
                status["network_running"] = serde_json::json!(network_running);
                status["plain_running"] = serde_json::json!(network_running && running.as_ref().is_some_and(|(provider, _)| provider.settings().allow_plain));
                status["network_held_reason"] = serde_json::json!(if configured.network_enabled && !network_running {
                    Some(super::network::transport(&configured).err().unwrap_or_else(|| format!("Restart the MCP server to apply the saved network settings. {}", super::admission::MANUAL)))
                } else { None });
                status["plain_requested"] = serde_json::json!(config.get("mcp_server.allow_plain").and_then(|entry| entry.node.as_bool()).unwrap_or(false));
                status["plain_enabled"] = serde_json::json!(configured.allow_plain);
                status["trusted_interfaces"] = serde_json::json!(configured.trusted_interfaces);
                status["trusted_ranges"] = serde_json::json!(configured.trusted_ranges);
                Ok(status)
            }
            "enable" => {
                crate::daemon::settings::write(&self.layout.config(), "mcp_server.network_enabled", "true").map_err(|why| why.told())?;
                Ok(serde_json::json!({"network_enabled":true,"daemon_restart":true,"said":self.applies_at_the_next_start("Network access is saved on")}))
            }
            "plain_warning" => {
                let nonce = super::tokens::random_hex_32().map_err(|why| format!("The MCP plain-connection warning cannot be confirmed: {why}. {}", super::admission::MANUAL))?;
                *self.plain_warning.lock().unwrap_or_else(|e| e.into_inner()) = Some((nonce.clone(), std::time::Instant::now()));
                Ok(serde_json::json!({"warning":"An unencrypted MCP connection exposes this device, its token, requests and replies to anyone able to observe or change traffic on the network. Enable plain connections only for a device that cannot use encryption. Proceed?", "nonce":nonce,"expires_in_seconds":60,"confirmation_required":true}))
            }
            "plain_confirm" => {
                let pending = self.plain_warning.lock().unwrap_or_else(|e| e.into_inner()).take();
                if !pending.is_some_and(|(nonce, issued)| nonce == value && issued.elapsed() < Duration::from_secs(60)) {
                    return Err(format!("The MCP plain-connection warning was not confirmed, expired or was already used. Ask for the warning again and confirm it deliberately. {}", super::admission::MANUAL));
                }
                super::admission::Admission::load(self.layout.root()).set_plain_consent(true)?;
                crate::config::edit::set(&self.layout.config(), "mcp_server.allow_plain", crate::config::edit::Setting::Bool(true)).map_err(|why| format!("{why}. {}", super::admission::MANUAL))?;
                Ok(serde_json::json!({"plain_enabled":true,"daemon_restart":true,"said":self.applies_at_the_next_start("Plain connections are saved on")}))
            }
            "plain_disable" => {
                let stopped = self.stop().is_ok();
                self.plain_warning.lock().unwrap_or_else(|e| e.into_inner()).take();
                super::admission::Admission::load(self.layout.root()).set_plain_consent(false)?;
                crate::config::edit::set(&self.layout.config(), "mcp_server.allow_plain", crate::config::edit::Setting::Bool(false)).map_err(|why| format!("{why}. {}", super::admission::MANUAL))?;
                Ok(serde_json::json!({"plain_enabled":false,"daemon_restart":true,"stopped":stopped,"said":stopped_now("Plain connections are off", stopped)}))
            }
            "disable" => {
                crate::daemon::settings::write(&self.layout.config(), "mcp_server.network_enabled", "false").map_err(|why| why.told())?;
                let stopped = self.stop().is_ok();
                Ok(serde_json::json!({"network_enabled":false,"daemon_restart":true,"stopped":stopped,"said":stopped_now("Network access is off", stopped)}))
            }
            "add_interface" | "remove_interface" | "add_range" | "remove_range" => {
                let key = if action.ends_with("interface") { "mcp_server.trusted_interfaces" } else { "mcp_server.trusted_ranges" };
                if key.ends_with("trusted_ranges") { super::network::range(value)?; }
                else if value.is_empty() || value.len() > 15 || !value.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte)) { return Err(format!("A trusted interface needs its exact operating system name. {}", super::admission::MANUAL)); }
                let config = crate::config::load_for_the_daemon(self.layout.root()).map_err(|why| format!("{why}. {}", super::admission::MANUAL))?;
                let mut entries = config.get(key).and_then(|entry| entry.node.as_array()).map(|rows| rows.iter().filter_map(|row| row.as_str().map(str::to_string)).collect::<Vec<_>>()).unwrap_or_default();
                entries.retain(|entry| entry != value);
                if action.starts_with("add_") { entries.push(value.to_string()); }
                crate::config::edit::set(&self.layout.config(), key, crate::config::edit::Setting::StrArray(entries.clone())).map_err(|why| format!("{why}. {}", super::admission::MANUAL))?;
                Ok(serde_json::json!({"key":key,"value":entries,"daemon_restart":true,"said":self.applies_at_the_next_start("The trusted networks are saved")}))
            }
            _ => Err(format!("Unknown MCP network action. {}", super::admission::MANUAL)),
        }
    }

    pub fn the_places_count_is_saved(&self) -> String {
        self.applies_at_the_next_start("The number of MCP network places is saved")
    }

    fn applies_at_the_next_start(&self, what: &str) -> String {
        let start = if self.provider().is_some() { "run `resolute mcp server stop` and then `resolute mcp server start`" } else { "run `resolute mcp server start`" };
        let daemon = match starts_with_the_daemon(self.layout.root()) {
            Some(true) => ", or restart the daemon, which starts the MCP server because `mcp_server.enabled` is true",
            Some(false) => "; restarting the daemon does not start the MCP server while `mcp_server.enabled` is false",
            None => "; whether a daemon restart starts it could not be read, because the configuration could not be read: run `resolute config check`",
        };
        format!("{what}. It applies when the MCP server next starts: {start}{daemon}. {}", super::admission::MANUAL)
    }

    pub fn reload_tokens(&self) -> usize {
        self.provider()
            .map(|provider| provider.reload_tokens())
            .unwrap_or(0)
    }
}


fn stopped_now(what: &str, stopped: bool) -> String {
    if stopped {
        format!("{what}. The MCP server was stopped now: every MCP client, the local socket's included, was told it is disconnected and is served nothing more. Run `resolute mcp server start` to serve again under the saved settings. {}", super::admission::MANUAL)
    } else {
        format!("{what}. The MCP server was not running, so no client was disconnected. {}", super::admission::MANUAL)
    }
}

pub fn starts_with_the_daemon(home: &std::path::Path) -> Option<bool> {
    let config = crate::config::load_for_the_daemon(home).ok()?;
    Some(config.get("mcp_server.enabled").and_then(|entry| entry.node.as_bool()).unwrap_or(false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::provider::Settings;

    #[test]
    fn a_places_count_saved_while_the_daemon_runs_applies_when_the_mcp_server_starts() {
        let root = crate::storage::scratch::root().join(format!("mcp-places-start-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let settings = Settings { unix_socket: root.join("mcp.sock"), ..Settings::default() };
        let control = Control::new(crate::daemon::registry::Registry::new(root.join("sessions"), crate::daemon::perm::Broker::new()), crate::storage::Layout::at(&root), settings, crate::storage::perms::Policy::default());
        std::fs::write(root.join("config.toml"), "[mcp_server]\nslots = 48\n").unwrap();
        control.start().unwrap();
        let listed = control.network_control("list", "").unwrap();
        let _ = control.stop();
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(listed["slots"], 48, "a places count saved after the daemon started did not apply when the MCP server started, though the daemon says it does: {listed}");
    }

    #[test]
    fn a_change_that_waits_for_the_next_start_names_what_starts_the_server() {
        let root = crate::storage::scratch::root().join(format!("mcp-next-start-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let control = Control::new(crate::daemon::registry::Registry::new(root.join("sessions"), crate::daemon::perm::Broker::new()), crate::storage::Layout::at(&root), Settings::default(), crate::storage::perms::Policy::default());
        std::fs::write(root.join("config.toml"), "[mcp_server]\nenabled = false\n").unwrap();
        let by_hand = control.applies_at_the_next_start("Saved");
        std::fs::write(root.join("config.toml"), "[mcp_server]\nenabled = true\n").unwrap();
        let with_the_daemon = control.applies_at_the_next_start("Saved");
        std::fs::write(root.join("config.toml"), "[mcp_server\nenabled = = true\n").unwrap();
        let unread = control.applies_at_the_next_start("Saved");
        std::fs::remove_dir_all(root).unwrap();
        assert!(unread.contains("could not be read") && unread.contains("resolute config check") && !unread.contains("is false"), "a configuration that could not be read is said to say the server does not start with the daemon: {unread}");
        assert!(by_hand.contains("`resolute mcp server start`") && !by_hand.contains("or restart the daemon"), "a server the daemon does not start is said to start on a daemon restart: {by_hand}");
        assert!(with_the_daemon.contains("restart the daemon"), "a server the daemon starts is not said to start on a daemon restart: {with_the_daemon}");
        assert!(!by_hand.contains("server stop"), "a server that is not running is told to be stopped first: {by_hand}");
    }

    #[test]
    fn an_expired_plain_warning_cannot_enable_plain_access() {
        let root = crate::storage::scratch::root().join(format!("mcp-consent-expiry-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let control = Control::new(crate::daemon::registry::Registry::new(root.join("sessions"), crate::daemon::perm::Broker::new()), crate::storage::Layout::at(&root), Settings::default(), crate::storage::perms::Policy::default());
        *control.plain_warning.lock().unwrap() = Some(("nonce".into(), std::time::Instant::now().checked_sub(Duration::from_secs(61)).unwrap()));
        assert!(control.network_control("plain_confirm", "nonce").is_err());
        assert!(!root.join("mcp/admission.json").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn every_declared_transport_can_be_served() {
        let settings = Settings {
            transports: vec![
                super::super::Transport::Stdio,
                super::super::Transport::UnixSocket,
                super::super::Transport::SseHttp,
                super::super::Transport::WebSocket,
            ],
            ..Settings::default()
        };
        assert!(unsupported(&settings).is_empty());
        assert_eq!(
            settings.transports.len(),
            super::super::TRANSPORTS.len(),
            "the transport table has four and this covers all of them"
        );
    }

    #[test]
    fn an_mcp_socket_path_too_long_to_bind_names_the_setting_that_shortens_it() {
        let dir = crate::storage::scratch::root().join(format!("mcp-socket-too-long-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let settings = Settings { unix_socket: dir.join(format!("{}.sock", "s".repeat(120))), ..Settings::default() };
        let provider = Arc::new(Provider::new(
            crate::daemon::registry::Registry::new(dir.join("home"), crate::daemon::perm::Broker::new()),
            crate::storage::Layout::at(&dir),
            settings,
        ));
        let refused = serve_unix(provider, crate::storage::perms::Policy::default()).err();
        let _ = std::fs::remove_dir_all(&dir);
        let said = refused.expect("an MCP socket was bound at a path longer than a Unix socket path may be");
        assert!(said.contains("mcp_server.unix_socket") && said.contains("longer than"), "an MCP socket path too long to bind does not say so or name `mcp_server.unix_socket`: {said}");
    }

    #[test]
    fn a_server_stopped_then_dropped_dials_its_wake_port_once() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let dir = crate::storage::scratch::root().join(format!("listen-wake-once-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let provider = Arc::new(Provider::new(
            crate::daemon::registry::Registry::new(dir.join("home"), crate::daemon::perm::Broker::new()),
            crate::storage::Layout::at(&dir),
            Settings::default(),
        ));
        let server = Server::tcp(provider, Arc::new(AtomicBool::new(false)), port);
        server.stop();
        drop(server);
        let mut dialed = 0;
        while listener.accept().is_ok() {
            dialed += 1;
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(dialed, 1, "a server stopped and then dropped dialed its wake port {dialed} times; the second dial can reach whatever holds that port by then");
    }

    #[test]
    fn a_unix_only_configuration_reports_nothing_unbuilt() {
        assert!(unsupported(&Settings::default()).is_empty());
    }

    #[test]
    fn the_writer_stops_once_the_queue_is_drained_and_closed() {
        let outbound = Arc::new(super::super::provider::Outbound::new_for_test(4));
        outbound.push("one".into(), None);
        outbound.push("two".into(), None);
        outbound.close();
        let mut sink = Vec::new();
        pump(Arc::clone(&outbound), &mut sink);
        assert_eq!(String::from_utf8_lossy(&sink), "one\ntwo\n");
    }
}
