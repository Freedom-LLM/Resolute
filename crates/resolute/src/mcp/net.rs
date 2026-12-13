use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::listen::Server;
use super::provider::{ClientHandle, Outbound, Provider};
use super::rpc;
use super::wire::Wire;
use super::network::TransportPolicy;

const WRITER_TICK: Duration = Duration::from_millis(250);

const A_CLIENT_IS_LOOKED_AT_EVERY: Duration = Duration::from_secs(30);

pub(super) const A_WRITE_TO_A_CLIENT_FINISHES_WITHIN: Duration = Duration::from_secs(60);

fn notices_a_peer_that_is_gone(stream: &TcpStream) {
    use std::os::fd::AsRawFd;
    let fd = stream.as_raw_fd();
    let set = |level: libc::c_int, name: libc::c_int, value: libc::c_int| {
        // SAFETY: fd is a live socket this function borrows, and value is a plain int option of its declared size.
        unsafe {
            libc::setsockopt(fd, level, name, std::ptr::from_ref(&value).cast(), std::mem::size_of::<libc::c_int>() as libc::socklen_t)
        };
    };
    set(libc::SOL_SOCKET, libc::SO_KEEPALIVE, 1);
    set(libc::IPPROTO_TCP, libc::TCP_KEEPIDLE, 60);
    set(libc::IPPROTO_TCP, libc::TCP_KEEPINTVL, 15);
    set(libc::IPPROTO_TCP, libc::TCP_KEEPCNT, 4);
}

const MAX_REQUEST_BYTES: usize = 1024 * 1024;

const MAX_CONNECTIONS: usize = 256;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(120);

const MAX_CONNECTIONS_PER_SOURCE: usize = 8;

const MAX_CONNECTIONS_PER_PREFIX: usize = 32;

#[derive(Default)]
struct Places {
    total: usize,
    sources: HashMap<String, usize>,
    prefixes: HashMap<String, usize>,
}

struct Slot {
    held: Arc<Mutex<Places>>,
    source: String,
    prefix: Option<String>,
}

impl Slot {
    fn take(held: &Arc<Mutex<Places>>, source: &str, capped_prefix: Option<&str>) -> Result<Slot, &'static str> {
        let mut places = held.lock().unwrap_or_else(|why| why.into_inner());
        if places.total >= MAX_CONNECTIONS { return Err("All transport connection places are busy."); }
        if places.sources.get(source).copied().unwrap_or_default() >= MAX_CONNECTIONS_PER_SOURCE {
            return Err("This source already holds eight transport connections.");
        }
        if capped_prefix.is_some_and(|prefix| places.prefixes.get(prefix).copied().unwrap_or_default() >= MAX_CONNECTIONS_PER_PREFIX) {
            return Err("This source's IPv6 /64 already holds thirty-two transport connections.");
        }
        places.total += 1;
        *places.sources.entry(source.to_string()).or_default() += 1;
        if let Some(prefix) = capped_prefix { *places.prefixes.entry(prefix.to_string()).or_default() += 1; }
        Ok(Slot { held:Arc::clone(held), source:source.to_string(), prefix:capped_prefix.map(str::to_string) })
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut places = self.held.lock().unwrap_or_else(|why| why.into_inner());
        places.total -= 1;
        if let Some(count) = places.sources.get_mut(&self.source) {
            *count -= 1;
            if *count == 0 { places.sources.remove(&self.source); }
        }
        if let Some(prefix) = &self.prefix
            && let Some(count) = places.prefixes.get_mut(prefix) {
            *count -= 1;
            if *count == 0 { places.prefixes.remove(prefix); }
        }
    }
}

struct Connected {
    provider: Arc<Provider>,
    client: Arc<ClientHandle>,
}

impl Drop for Connected {
    fn drop(&mut self) { self.provider.disconnect(&self.client); }
}

fn refuse_connection(provider: &Provider, stream: &mut TcpStream, status: u16, why: &str) {
    if status == 503 {
        let source = stream.peer_addr().map(|peer| peer.ip().to_string()).unwrap_or_else(|_| "unknown".to_string());
        provider.note_network_refusal(&source, why);
    }
    let _ = stream.set_nonblocking(true);
    respond(stream, status, "text/plain", why);
}

pub fn origin_allowed(allowed: &[String], origin: Option<&str>) -> bool {
    let Some(origin) = origin else {
        return true;
    };
    allowed
        .iter()
        .any(|entry| entry == "*" || entry.eq_ignore_ascii_case(origin))
}

pub fn serve_websocket(provider: Arc<Provider>) -> Result<Server, String> {
    provider.network_capacity()?;
    let policy = super::network::transport(provider.settings())?;
    let port = provider.settings().websocket_port;
    let listener = bind(provider.settings(), port, "WebSocket")?;
    let stop = Arc::new(AtomicBool::new(false));
    let server = Server::tcp(Arc::clone(&provider), Arc::clone(&stop), port);
    let held = Arc::new(Mutex::new(Places::default()));

    std::thread::Builder::new()
        .name("mcp-ws-accept".to_string())
        .spawn(move || {
            for incoming in listener.incoming() {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = incoming else { continue };
                let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                let permitted = stream.local_addr().ok().zip(stream.peer_addr().ok()).ok_or_else(|| format!("The MCP connection's addresses cannot be read. {}", super::admission::MANUAL)).and_then(|(local, peer)| super::network::permits(provider.settings(), local.ip(), peer.ip()));
                if let Err(why) = permitted { refuse_connection(&provider, &mut stream, 403, &why); continue; }
                let source = match tcp_source(&provider, &stream) { Some(source) => source, None => continue };
                let handshake = match provider.begin_handshake(&source, super::Transport::WebSocket, &stream) {
                    Ok(handshake) => handshake,
                    Err(why) => { refuse_connection(&provider, &mut stream, 403, &why); continue; }
                };
                let slot = match Slot::take(&held, &source.source_id(), provider.capped_prefix_of(&source).as_deref()) {
                    Ok(slot) => slot,
                    Err(why) => {
                        refuse_connection(&provider, &mut stream, 503, &format!("{why} Close unused connections and retry after a place is released. {}", super::admission::MANUAL));
                        continue;
                    }
                };
                let provider = Arc::clone(&provider);
                let policy = policy.clone();
                let _ = std::thread::Builder::new()
                    .name("mcp-ws-conn".to_string())
                    .spawn(move || {
                        let _slot = slot;
                        websocket_connection(&provider, stream, Instant::now() + HANDSHAKE_TIMEOUT, policy, handshake)
                    });
            }
        })
        .map_err(|e| format!("cannot start the WebSocket accept loop: {e}"))?;

    Ok(server)
}

fn websocket_connection(provider: &Arc<Provider>, mut stream: TcpStream, handshake_by: Instant, policy: TransportPolicy, handshake: super::provider::Handshake) {
    let Some(source) = tcp_source(provider, &stream) else { return; };
    let client = match provider.admit_source_since(super::Transport::WebSocket, source.clone(), handshake_by - HANDSHAKE_TIMEOUT) { Ok(client) => client, Err(why) => { respond(&mut stream, 403, "text/plain", &why); return; } };
    let _connected = Connected { provider:Arc::clone(provider), client:Arc::clone(&client) };
    let allow_plain = policy.plain || stream.peer_addr().is_ok_and(|peer| peer.ip().is_loopback());
    let mut stream = match Wire::accept(stream, handshake_by, policy.encryption, allow_plain) {
        Ok(stream) => stream,
        Err(_) => {
            if Instant::now() >= handshake_by { let _ = provider.source_failure(&source); }
            return;
        }
    };
    drop(handshake);

    let binding = match stream.channel_binding() {
        Ok(binding) => binding,
        Err(why) => { respond(&mut stream, 500, "text/plain", &why); provider.disconnect(&client); return; }
    };
    if let Ok(peer) = stream.peer_addr() { client.set_peer_address(peer.ip()); }
    client.set_channel_binding(binding);
    client.set_encrypted(stream.encrypted());
    let allowed = provider.settings().allowed_origins.clone();

    #[allow(clippy::result_large_err)]
    let check = |request: &tungstenite::handshake::server::Request,
                 response: tungstenite::handshake::server::Response| {
        let origin = request
            .headers()
            .get("origin")
            .and_then(|v| v.to_str().ok());
        let presented = request
            .headers()
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .map(|value| value.strip_prefix("Bearer ").unwrap_or(value).to_string());
        if presented.is_some_and(|bearer| !provider.accepts_bearer(&bearer)) {
            provider.authentication_failed(&client);
            let mut refused = tungstenite::handshake::server::ErrorResponse::new(Some(
                format!("That token is not valid. Generate one with `resolute mcp server token generate`. {}", super::admission::MANUAL),
            ));
            *refused.status_mut() = tungstenite::http::StatusCode::UNAUTHORIZED;
            return Err(refused);
        }
        if origin_allowed(&allowed, origin) {
            Ok(response)
        } else {
            Err(tungstenite::handshake::server::ErrorResponse::new(Some(
                "Origin not in `[mcp_server] allowed_origins`.".to_string(),
            )))
        }
    };
    let limits = tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(MAX_REQUEST_BYTES))
        .max_frame_size(Some(MAX_REQUEST_BYTES));
    let socket = tungstenite::accept_hdr_with_config(stream, check, Some(limits));
    let Ok(mut socket) = socket else {
        if Instant::now() >= handshake_by { provider.authentication_failed(&client); }
        return;
    };
    if socket.get_mut().release_peer_deadline().is_err() {
        return;
    }

    notices_a_peer_that_is_gone(socket.get_ref().tcp_stream());
    let Ok(write_half) = socket.get_ref().try_clone() else {
        provider.disconnect(&client);
        return;
    };
    let _ = write_half.set_write_timeout(Some(A_WRITE_TO_A_CLIENT_FINISHES_WITHIN));
    let outbound = Arc::clone(&client.outbound);
    let writer = std::thread::Builder::new()
        .name("mcp-ws-writer".to_string())
        .spawn(move || pump_websocket(outbound, write_half));

    loop {
        let wait = provider.unproved_for(&client);
        if wait.is_some_and(|left| left.is_zero()) {
            let _ = socket.get_ref().tcp_stream().shutdown(std::net::Shutdown::Both);
            break;
        }
        let _ = socket.get_ref().tcp_stream().set_read_timeout(Some(wait.unwrap_or(A_CLIENT_IS_LOOKED_AT_EVERY)));
        let read = socket.read();
        if provider.unproved_for(&client).is_some_and(|left| left.is_zero()) {
            let _ = socket.get_ref().tcp_stream().shutdown(std::net::Shutdown::Both);
            break;
        }
        if client.outbound.is_closed() {
            break;
        }
        match read {
            Ok(tungstenite::Message::Text(text)) => {
                match dispatch(provider, &client, text.as_str()) {
                    Dispatched::Queued => {}
                    Dispatched::RateLimited(answer) => client.outbound.push(answer, None),
                    Dispatched::Closed => break,
                }
            }
            Ok(tungstenite::Message::Binary(_)) => {
                client.outbound.push(
                    rpc::Response::error(
                        None,
                        rpc::code::INVALID_REQUEST,
                        "This transport carries JSON-RPC in text frames; binary frames are \
                         not part of it.",
                    )
                    .line(),
                    None,
                );
            }
            Ok(tungstenite::Message::Close(_)) => break,
            Ok(_) => {}
            Err(tungstenite::Error::Io(why))
                if matches!(why.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut)
                    && provider.unproved_for(&client).is_none() => {}
            Err(_) => break,
        }
        if client.outbound.is_closed() {
            break;
        }
    }

    if client.trust().is_none() { let _ = socket.get_ref().tcp_stream().shutdown(std::net::Shutdown::Both); }
    client.outbound.close();
    if let Ok(writer) = writer {
        let _ = writer.join();
    }
    provider.disconnect(&client);
}

fn pump_websocket(outbound: Arc<Outbound>, stream: Wire) {
    let mut socket =
        tungstenite::WebSocket::from_raw_socket(stream, tungstenite::protocol::Role::Server, None);
    loop {
        match outbound.pop(WRITER_TICK) {
            Some(line) => {
                if socket
                    .send(tungstenite::Message::Text(line.into()))
                    .is_err()
                {
                    outbound.close();
                    return;
                }
                if socket.flush().is_err() { outbound.close(); return; }
                outbound.acknowledge_written();
            }
            None if outbound.is_closed() => {
                let _ = socket.close(None);
                let _ = socket.flush();
                return;
            }
            None => {}
        }
    }
}

type Streams = Arc<Mutex<HashMap<String, Arc<ClientHandle>>>>;

pub fn serve_sse(provider: Arc<Provider>) -> Result<Server, String> {
    provider.network_capacity()?;
    let policy = super::network::transport(provider.settings())?;
    let port = provider.settings().sse_port;
    let listener = bind(provider.settings(), port, "SSE/HTTP")?;
    let stop = Arc::new(AtomicBool::new(false));
    let server = Server::tcp(Arc::clone(&provider), Arc::clone(&stop), port);
    let streams: Streams = Arc::new(Mutex::new(HashMap::new()));
    let held = Arc::new(Mutex::new(Places::default()));

    std::thread::Builder::new()
        .name("mcp-sse-accept".to_string())
        .spawn(move || {
            for incoming in listener.incoming() {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = incoming else { continue };
                let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                let permitted = stream.local_addr().ok().zip(stream.peer_addr().ok()).ok_or_else(|| format!("The MCP connection's addresses cannot be read. {}", super::admission::MANUAL)).and_then(|(local, peer)| super::network::permits(provider.settings(), local.ip(), peer.ip()));
                if let Err(why) = permitted { refuse_connection(&provider, &mut stream, 403, &why); continue; }
                let source = match tcp_source(&provider, &stream) { Some(source) => source, None => continue };
                let handshake = match provider.begin_handshake(&source, super::Transport::SseHttp, &stream) {
                    Ok(handshake) => handshake,
                    Err(why) => { refuse_connection(&provider, &mut stream, 403, &why); continue; }
                };
                let slot = match Slot::take(&held, &source.source_id(), provider.capped_prefix_of(&source).as_deref()) {
                    Ok(slot) => slot,
                    Err(why) => {
                        refuse_connection(&provider, &mut stream, 503, &format!("{why} Close unused connections and retry after a place is released. {}", super::admission::MANUAL));
                        continue;
                    }
                };
                let provider = Arc::clone(&provider);
                let policy = policy.clone();
                let streams = Arc::clone(&streams);
                let _ = std::thread::Builder::new()
                    .name("mcp-sse-conn".to_string())
                    .spawn(move || {
                        let _slot = slot;
                        sse_connection(&provider, &streams, stream, Instant::now() + HANDSHAKE_TIMEOUT, policy, handshake)
                    });
            }
        })
        .map_err(|e| format!("cannot start the SSE accept loop: {e}"))?;

    Ok(server)
}

fn sse_connection(provider: &Arc<Provider>, streams: &Streams, stream: TcpStream, handshake_by: Instant, policy: TransportPolicy, handshake: super::provider::Handshake) {
    let Some(source) = tcp_source(provider, &stream) else { return; };
    let allow_plain = policy.plain || stream.peer_addr().is_ok_and(|peer| peer.ip().is_loopback());
    let mut stream = match Wire::accept(stream, handshake_by, policy.encryption, allow_plain) {
        Ok(stream) => stream,
        Err(_) => { if Instant::now() >= handshake_by { let _ = provider.source_failure(&source); } return; }
    };
    let read = read_request(&mut stream);
    if read.is_none() && Instant::now() >= handshake_by { let _ = provider.source_failure(&source); }
    let Ok(()) = stream.release_peer_deadline() else {
        return;
    };
    let Some(request) = read else {
        respond(&mut stream, 400, "text/plain", "Malformed HTTP request.");
        return;
    };

    if !origin_allowed(
        &provider.settings().allowed_origins,
        request.origin.as_deref(),
    ) {
        respond(
            &mut stream,
            403,
            "text/plain",
            "Origin not in `[mcp_server] allowed_origins`.",
        );
        return;
    }

    if let Some(presented) = &request.authorization {
        let bearer = presented.strip_prefix("Bearer ").unwrap_or(presented);
        if !provider.accepts_bearer(bearer) {
            let _ = provider.source_failure(&source);
            respond(
                &mut stream,
                401,
                "text/plain",
                &format!("That token is not valid. Generate one with `resolute mcp server token generate`. {}", super::admission::MANUAL),
            );
            return;
        }
    }

    match request.method.as_str() {
        "GET" => open_stream(provider, streams, stream, handshake_by - HANDSHAKE_TIMEOUT, handshake),
        "POST" => { drop(handshake); post_message(provider, streams, stream, &request) },
        _ => respond(
            &mut stream,
            405,
            "text/plain",
            "This endpoint takes GET to open the event stream and POST to send a \
             JSON-RPC message.",
        ),
    }
}

fn open_stream(provider: &Arc<Provider>, streams: &Streams, mut stream: Wire, since: Instant, handshake: super::provider::Handshake) {
    notices_a_peer_that_is_gone(stream.tcp_stream());
    let Some(source) = tcp_source(provider, stream.tcp_stream()) else { return; };
    let client = match provider.admit_source_since(super::Transport::SseHttp, source, since) {
        Ok(client) => client,
        Err(why) => { respond(&mut stream, 503, "text/plain", &why); return; }
    };
    drop(handshake);
    let binding = match stream.channel_binding() {
        Ok(binding) => binding,
        Err(why) => { respond(&mut stream, 500, "text/plain", &why); provider.disconnect(&client); return; }
    };
    if let Ok(peer) = stream.peer_addr() { client.set_peer_address(peer.ip()); }
    client.set_channel_binding(binding);
    client.set_encrypted(stream.encrypted());
    let id = match super::tokens::random_hex_32() {
        Ok(id) => id,
        Err(message) => {
            respond(&mut stream, 500, "text/plain", &message);
            provider.disconnect(&client);
            return;
        }
    };
    streams
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(id.clone(), Arc::clone(&client));

    let head = concat!(
        "HTTP/1.1 200 OK\r\n",
        "Content-Type: text/event-stream\r\n",
        "Cache-Control: no-cache, no-store\r\n",
        "Connection: keep-alive\r\n",
        "X-Accel-Buffering: no\r\n\r\n"
    );
    if stream.write_all(head.as_bytes()).is_err() || stream.flush().is_err() {
        cleanup_stream(provider, streams, &id, &client);
        return;
    }

    let opened = write_event(&mut stream, "endpoint", &format!("/message?sessionId={id}"));
    if opened.is_err() {
        cleanup_stream(provider, streams, &id, &client);
        return;
    }

    let _ = stream.set_read_timeout(None);
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));

    loop {
        let left = provider.unproved_for(&client);
        if left.is_some_and(|left| left.is_zero()) {
            let _ = stream.shutdown(std::net::Shutdown::Both);
            break;
        }
        let _ = stream.set_write_timeout(Some(left.unwrap_or(Duration::from_secs(30)).min(Duration::from_secs(30))));
        match client.outbound.pop(WRITER_TICK) {
            Some(line) => {
                if write_event(&mut stream, "message", &line).is_err() {
                    break;
                }
                client.outbound.acknowledge_written();
            }
            None if client.outbound.is_closed() => break,
            None => {
                if stream.write_all(b": keepalive\n\n").is_err() || stream.flush().is_err() {
                    break;
                }
            }
        }
    }

    cleanup_stream(provider, streams, &id, &client);
}

fn cleanup_stream(
    provider: &Arc<Provider>,
    streams: &Streams,
    id: &str,
    client: &Arc<ClientHandle>,
) {
    streams.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
    client.outbound.close();
    provider.disconnect(client);
}

fn post_message(
    provider: &Arc<Provider>,
    streams: &Streams,
    mut stream: Wire,
    request: &HttpRequest,
) {
    let Some(id) = request.session_id() else {
        respond(
            &mut stream,
            400,
            "text/plain",
            "No `sessionId`. Open the event stream with GET first; it names the endpoint \
             to post to.",
        );
        return;
    };
    let client = streams
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&id)
        .map(Arc::clone);
    let Some(client) = client.filter(|client| !client.outbound.is_closed()) else {
        respond(
            &mut stream,
            404,
            "text/plain",
            "That event stream is not open. Re-open it with GET and use the endpoint it \
             sends.",
        );
        return;
    };

    let source = tcp_source(provider, stream.tcp_stream());
    if !source.as_ref().is_some_and(|source| client.accepts_request(source, stream.encrypted())) {
        respond(&mut stream, 403, "text/plain", &format!("This message did not come from the event stream's source address and encryption mode. Open the event stream and send its messages from the same device over the same encryption mode. {}", super::admission::MANUAL));
        return;
    }

    if request.body.trim().is_empty() {
        respond(&mut stream, 400, "text/plain", "Empty request body.");
        return;
    }
    match dispatch(provider, &client, &request.body) {
        Dispatched::RateLimited(answer) => {
            client.outbound.push(answer, None);
            respond(
                &mut stream,
                super::streaming::HTTP_TOO_MANY_REQUESTS,
                "text/plain",
                "Over the MCP server's rate limit. Back off and retry.",
            )
        }
        _ => respond(&mut stream, 202, "text/plain", "Accepted."),
    }
}

fn write_event(stream: &mut impl Write, event: &str, data: &str) -> std::io::Result<()> {
    let mut out = format!("event: {event}\n");
    for line in data.split('\n') {
        out.push_str("data: ");
        out.push_str(line);
        out.push('\n');
    }
    out.push('\n');
    stream.write_all(out.as_bytes())?;
    stream.flush()
}

fn respond(stream: &mut impl Write, status: u16, content_type: &str, body: &str) {
    let reason = match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        _ => "Error",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    let response = format!("{head}{body}");
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

#[derive(Debug, Default)]
pub struct HttpRequest {
    pub method: String,
    pub target: String,
    pub origin: Option<String>,
    pub authorization: Option<String>,
    pub body: String,
}

impl HttpRequest {
    pub fn session_id(&self) -> Option<String> {
        let query = self.target.split_once('?')?.1;
        query.split('&').find_map(|pair| {
            let (key, value) = pair.split_once('=')?;
            (key == "sessionId").then(|| value.to_string())
        })
    }
}

fn read_request(stream: &mut impl Read) -> Option<HttpRequest> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_len;
    let mut parsed_headers;

    loop {
        let read = stream.read(&mut chunk).ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if buffer.len() > MAX_REQUEST_BYTES {
            return None;
        }
        let mut headers = [httparse::EMPTY_HEADER; 64];
        let mut request = httparse::Request::new(&mut headers);
        match request.parse(&buffer).ok()? {
            httparse::Status::Complete(at) => {
                head_len = at;
                parsed_headers = HttpRequest {
                    method: request.method?.to_string(),
                    target: request.path?.to_string(),
                    origin: None,
                    authorization: None,
                    body: String::new(),
                };
                let mut content_length = 0usize;
                for header in request.headers.iter() {
                    if header.name.eq_ignore_ascii_case("origin") {
                        parsed_headers.origin =
                            std::str::from_utf8(header.value).ok().map(str::to_string);
                    } else if header.name.eq_ignore_ascii_case("authorization") {
                        parsed_headers.authorization =
                            std::str::from_utf8(header.value).ok().map(str::to_string);
                    } else if header.name.eq_ignore_ascii_case("content-length") {
                        content_length = std::str::from_utf8(header.value)
                            .ok()
                            .and_then(|v| v.trim().parse().ok())?;
                    }
                }
                if content_length > MAX_REQUEST_BYTES {
                    return None;
                }
                let mut body = buffer[head_len..].to_vec();
                while body.len() < content_length {
                    let read = stream.read(&mut chunk).ok()?;
                    if read == 0 {
                        break;
                    }
                    body.extend_from_slice(&chunk[..read]);
                    if body.len() > MAX_REQUEST_BYTES {
                        return None;
                    }
                }
                body.truncate(content_length);
                parsed_headers.body = String::from_utf8(body).ok()?;
                return Some(parsed_headers);
            }
            httparse::Status::Partial => continue,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Dispatched {
    Queued,
    RateLimited(String),
    Closed,
}

fn dispatch(provider: &Arc<Provider>, client: &Arc<ClientHandle>, line: &str) -> Dispatched {
    let line = line.trim();
    if line.is_empty() {
        return Dispatched::Queued;
    }
    if line.len() > MAX_REQUEST_BYTES {
        client.outbound.push(
            rpc::Response::error(None, rpc::code::INVALID_REQUEST, "Request exceeds 1 MiB.").line(),
            None,
        );
        return Dispatched::Closed;
    }
    if provider.settle_elicitation(client, line) {
        return Dispatched::Queued;
    }
    let response = match rpc::parse(line) {
        Ok(request) => provider.handle_waiting(client, request),
        Err(response) => Some(response),
    };
    if let Some(response) = response {
        let limited = response.error_code() == Some(super::streaming::RPC_RATE_LIMITED);
        if limited {
            return Dispatched::RateLimited(response.line());
        }
        client.outbound.push(response.line(), None);
    }
    if client.outbound.is_closed() {
        Dispatched::Closed
    } else {
        Dispatched::Queued
    }
}

struct Listeners(Vec<TcpListener>);

impl Listeners {
    fn incoming(&self) -> impl Iterator<Item = std::io::Result<TcpStream>> + '_ {
        std::iter::from_fn(move || {
            for listener in &self.0 {
                match listener.accept() {
                    Ok((stream, _)) => return Some(Ok(stream)),
                    Err(why) if why.kind() == std::io::ErrorKind::WouldBlock => {},
                    Err(why) => return Some(Err(why)),
                }
            }
            use std::os::fd::AsRawFd;
            let mut descriptors: Vec<libc::pollfd> = self.0.iter().map(|listener| libc::pollfd { fd: listener.as_raw_fd(), events: libc::POLLIN, revents: 0 }).collect();
            // SAFETY: the descriptors borrow live listeners and remain allocated through poll.
            unsafe { libc::poll(descriptors.as_mut_ptr(), descriptors.len() as libc::nfds_t, 250); }
            Some(Err(std::io::ErrorKind::WouldBlock.into()))
        })
    }
}

fn bind_addresses(settings: &super::provider::Settings) -> Result<Vec<std::net::IpAddr>, String> {
    super::network::transport(settings)?;
    let mut addresses = vec![std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)];
    if settings.network_enabled {
        let interfaces = super::network::interfaces(settings)?;
        if interfaces.is_empty() { return Err(format!("No private home or named VPN address is available for MCP. Check the trusted interface configuration before enabling network access. {}", super::admission::MANUAL)); }
        addresses.extend(interfaces.into_iter().map(|(address, _)| address));
    }
    addresses.sort(); addresses.dedup();
    Ok(addresses)
}

fn bind(settings: &super::provider::Settings, port: u16, what: &str) -> Result<Listeners, String> {
    let addresses = bind_addresses(settings)?;
    let mut listeners = Vec::new();
    for address in addresses {
        let listener = TcpListener::bind((address, port)).map_err(|why| format!("cannot bind the {what} transport on port {port} at {address}: {why}. {}", super::admission::MANUAL))?;
        listener.set_nonblocking(true).map_err(|why| why.to_string())?;
        listeners.push(listener);
    }
    Ok(Listeners(listeners))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_access_stays_held_without_an_encrypted_transport() {
        let settings = super::super::provider::Settings { network_enabled: true, ..Default::default() };
        assert!(bind_addresses(&settings).is_err(), "network access resolved off-host addresses before an encrypted transport was available");
    }

    #[test]
    fn a_request_with_no_origin_is_a_non_browser_client_and_passes() {
        assert!(origin_allowed(&[], None));
        assert!(origin_allowed(&["https://app.example.com".into()], None));
    }

    #[test]
    fn an_empty_allowlist_accepts_no_browser_origin_at_all() {
        assert!(!origin_allowed(&[], Some("https://evil.example")));
    }

    #[test]
    fn a_listed_origin_passes_and_an_unlisted_one_does_not() {
        let allowed = vec!["https://app.example.com".to_string()];
        assert!(origin_allowed(&allowed, Some("https://app.example.com")));
        assert!(origin_allowed(&allowed, Some("HTTPS://APP.EXAMPLE.COM")));
        assert!(!origin_allowed(
            &allowed,
            Some("https://app.example.com.evil")
        ));
        assert!(!origin_allowed(&allowed, Some("http://app.example.com")));
    }

    #[test]
    fn a_star_is_honored_because_the_operator_meant_it() {
        assert!(origin_allowed(&["*".to_string()], Some("https://anything")));
    }

    #[test]
    fn a_length_that_is_not_a_number_is_refused_rather_than_read_as_empty() {
        let counted = read_request(&mut std::io::Cursor::new(b"POST /message HTTP/1.1\r\nContent-Length: 4\r\n\r\nabcd".to_vec()));
        assert_eq!(counted.map(|request| request.body).as_deref(), Some("abcd"));
        let worded = read_request(&mut std::io::Cursor::new(b"POST /message HTTP/1.1\r\nContent-Length: four\r\n\r\nabcd".to_vec()));
        assert!(worded.is_none(), "a worded Content-Length was read as a request: {:?}", worded.map(|request| request.body));
    }

    #[test]
    fn the_session_id_is_read_off_the_query_string() {
        let request = HttpRequest {
            target: "/message?sessionId=sse_7".to_string(),
            ..HttpRequest::default()
        };
        assert_eq!(request.session_id().as_deref(), Some("sse_7"));

        let with_more = HttpRequest {
            target: "/message?other=1&sessionId=sse_9&x=2".to_string(),
            ..HttpRequest::default()
        };
        assert_eq!(with_more.session_id().as_deref(), Some("sse_9"));

        let none = HttpRequest {
            target: "/message".to_string(),
            ..HttpRequest::default()
        };
        assert_eq!(none.session_id(), None);
    }

    #[test]
    fn an_sse_event_escapes_a_payload_that_contains_a_newline() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let reader = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut buf = Vec::new();
            let _ = socket.read_to_end(&mut buf);
            String::from_utf8_lossy(&buf).into_owned()
        });

        let mut client = TcpStream::connect(addr).unwrap();
        write_event(&mut client, "message", "one\ntwo").unwrap();
        drop(client);

        let written = reader.join().unwrap();
        assert_eq!(written, "event: message\ndata: one\ndata: two\n\n");
    }

    fn a_provider_for_handshakes() -> Arc<Provider> {
        let dir = crate::storage::scratch::root().join(format!("handshake-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::create_dir_all(&dir);
        Arc::new(Provider::new(
            crate::daemon::registry::Registry::new(dir.join("home"), crate::daemon::perm::Broker::new()),
            crate::storage::Layout::at(&dir),
            super::super::provider::Settings::default(),
        ))
    }

    fn bytes_sent_before_a_trickled_handshake_expires(connection: impl FnOnce(TcpStream, Instant) + Send + 'static) -> usize {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let mut trickler = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        trickler.write_all(b"G").unwrap();
        let (accepted, _) = listener.accept().unwrap();
        let (ready, waiting) = std::sync::mpsc::sync_channel(0);
        let served = std::thread::spawn(move || {
            ready.send(()).unwrap();
            connection(accepted, Instant::now() + Duration::from_millis(600));
        });
        waiting.recv().unwrap();
        let head = b"GET /sse HTTP/1.1\r\nX-Trickle: aaaaaaaaaaaaaaaaaaaa";
        let mut sent = 1;
        for byte in head.iter().skip(1) {
            if served.is_finished() || trickler.write_all(&[*byte]).is_err() {
                break;
            }
            sent += 1;
            std::thread::sleep(Duration::from_millis(50));
        }
        drop(trickler);
        served.join().unwrap();
        assert!(sent > 0, "the client never offered a handshake byte");
        assert!(sent < head.len(), "every trickled byte was accepted without exhausting the absolute handshake deadline");
        sent
    }

    #[test]
    fn a_byte_trickle_cannot_renew_the_sse_handshake_deadline() {
        let provider = a_provider_for_handshakes();
        let streams: Streams = Arc::new(Mutex::new(HashMap::new()));
        let sent = bytes_sent_before_a_trickled_handshake_expires(move |stream, by| test_sse_connection(&provider, &streams, stream, by, super::super::network::transport(provider.settings()).unwrap()));
        eprintln!("SSE handshake expired after {sent} trickled bytes, before the client closed");
    }

    #[test]
    fn a_byte_trickle_cannot_renew_the_websocket_handshake_deadline() {
        let provider = a_provider_for_handshakes();
        let sent = bytes_sent_before_a_trickled_handshake_expires(move |stream, by| test_websocket_connection(&provider, stream, by, super::super::network::transport(provider.settings()).unwrap()));
        eprintln!("WebSocket handshake expired after {sent} trickled bytes, before the client closed");
    }
}

#[cfg(test)]
mod transport_security_tests {
    use super::*;

    fn fixture() -> (std::path::PathBuf, Arc<Provider>) {
        let root = crate::storage::scratch::root().join(format!("mcp-transport-policy-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let provider = Arc::new(Provider::new(crate::daemon::registry::Registry::new(root.join("sessions"), crate::daemon::perm::Broker::new()), crate::storage::Layout::at(&root), super::super::provider::Settings { network_enabled:true, ..Default::default() }));
        (root, provider)
    }

    fn pair() -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        client.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let (server, _) = listener.accept().unwrap();
        (server, client)
    }

    #[test]
    fn a_closed_probe_cannot_refuse_the_next_event_stream_while_its_worker_is_delayed() {
        let (root, provider) = fixture();
        let (probe, peer) = pair();
        let source = tcp_source(&provider, &probe).unwrap();
        let delayed = provider.begin_handshake(&source, super::super::Transport::SseHttp, &probe).unwrap();
        drop(peer);
        let (server, mut client) = pair();
        let serving_provider = Arc::clone(&provider);
        let streams = Arc::new(Mutex::new(HashMap::new()));
        let serving = std::thread::spawn(move || test_sse_connection(&serving_provider, &streams, server, Instant::now() + Duration::from_secs(3), TransportPolicy { encryption:None, plain:false }));
        client.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
        let mut response = [0u8; 2048];
        let read = client.read(&mut response).unwrap();
        let response = String::from_utf8_lossy(&response[..read]).to_string();
        provider.disconnect_everyone("The fixture has finished.");
        drop(client);
        serving.join().unwrap();
        drop(delayed);
        drop(probe);
        std::fs::remove_dir_all(root).unwrap();
        assert!(response.starts_with("HTTP/1.1 200"), "a closed readiness probe refused the real event stream: {response}");
    }

    #[test]
    fn a_closed_probe_releases_only_its_own_handshake_claim() {
        let (root, provider) = fixture();
        let (probe, peer) = pair();
        let source = tcp_source(&provider, &probe).unwrap();
        let old = provider.begin_handshake(&source, super::super::Transport::SseHttp, &probe).unwrap();
        drop(peer);
        let (next, next_peer) = pair();
        let replacement = provider.begin_handshake(&source, super::super::Transport::SseHttp, &next);
        let admitted = replacement.is_ok();
        drop(old);
        if let Ok(replacement) = replacement {
            assert!(provider.begin_handshake(&source, super::super::Transport::SseHttp, &next).is_err(), "the old worker released the live replacement's source claim");
            drop(replacement);
        }
        drop((probe, next, next_peer));
        std::fs::remove_dir_all(root).unwrap();
        assert!(admitted, "a dead readiness probe retained its source claim");
    }

    #[test]
    fn an_event_stream_enables_tcp_keepalive_on_its_actual_socket() {
        use std::os::fd::AsRawFd;
        let (root, provider) = fixture();
        let (server, mut client) = pair();
        let probe = server.try_clone().unwrap();
        client.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
        let source = tcp_source(&provider, &server).unwrap();
        let handshake = provider.begin_handshake(&source, super::super::Transport::SseHttp, &server).unwrap();
        let stream = Wire::accept(server, Instant::now() + Duration::from_secs(3), None, true).unwrap();
        let streams = Arc::new(Mutex::new(HashMap::new()));
        let server_provider = Arc::clone(&provider);
        let serving = std::thread::spawn(move || open_stream(&server_provider, &streams, stream, Instant::now(), handshake));
        let mut first = [0u8; 1];
        client.read_exact(&mut first).unwrap();
        let mut value: libc::c_int = 0;
        let mut length = std::mem::size_of_val(&value) as libc::socklen_t;
        // SAFETY: probe remains a live borrowed socket and both option buffers have the declared integer size.
        let result = unsafe { libc::getsockopt(probe.as_raw_fd(), libc::SOL_SOCKET, libc::SO_KEEPALIVE, std::ptr::from_mut(&mut value).cast(), &mut length) };
        provider.disconnect_everyone("The fixture has finished.");
        drop(client);
        serving.join().unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(result, 0);
        assert_eq!(value, 1, "the event stream can retain a vanished peer until the operating system's long default timeout");
    }

    #[test]
    fn the_network_plain_policy_does_not_refuse_an_existing_loopback_websocket() {
        let (root, provider) = fixture();
        let (server, client) = pair();
        let server_provider = Arc::clone(&provider);
        let serving = std::thread::spawn(move || test_websocket_connection(&server_provider, server, Instant::now() + Duration::from_secs(3), TransportPolicy { encryption:None, plain:false }));
        let connected = tungstenite::client("ws://localhost/", client);
        let accepted = connected.is_ok();
        drop(connected);
        provider.disconnect_everyone("The fixture has finished.");
        serving.join().unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert!(accepted, "enabling the network policy refused an ordinary local plaintext client");
    }
}
#[cfg(test)]
mod door_capacity_tests {
    use super::*;

    fn fixture() -> (std::path::PathBuf, Arc<Provider>, u16) {
        let root = crate::storage::scratch::root().join(format!("network-door-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let settings = super::super::provider::Settings { sse_port:port, websocket_port:port, slots:512, ..Default::default() };
        let provider = Arc::new(Provider::new(crate::daemon::registry::Registry::new(root.join("sessions"), crate::daemon::perm::Broker::new()), crate::storage::Layout::at(&root), settings));
        (root, provider, port)
    }

    fn bound_client_at(runtime: &tokio::runtime::Runtime, port: u16, source: std::net::Ipv4Addr) -> TcpStream {
        runtime.block_on(async {
            let socket = tokio::net::TcpSocket::new_v4().unwrap();
            socket.bind((source, 0).into()).unwrap();
            let stream = socket.connect((std::net::Ipv4Addr::LOCALHOST, port).into()).await.unwrap().into_std().unwrap();
            stream.set_nonblocking(false).unwrap();
            stream
        })
    }

    #[test]
    fn another_accounts_pending_connection_does_not_take_the_loopback_door() {
        let mut outcomes = Vec::new();
        for websocket in [false, true] {
            let (root, provider, port) = fixture();
            let server = if websocket { serve_websocket(Arc::clone(&provider)) } else { serve_sse(Arc::clone(&provider)) }.unwrap();
            let probe_listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let probe_peer = TcpStream::connect(probe_listener.local_addr().unwrap()).unwrap();
            let (probe, _) = probe_listener.accept().unwrap();
            let source = tcp_source_with(&probe, |_| Some(12345)).unwrap();
            let transport = if websocket { super::super::Transport::WebSocket } else { super::super::Transport::SseHttp };
            let claim = provider.begin_handshake(&source, transport, &probe).unwrap();
            let held = Arc::new(Mutex::new(Places::default()));
            let mut silent = Vec::new();
            for _ in 0..257 { if let Ok(slot) = Slot::take(&held, &source.source_id(), None) { silent.push(slot); } }
            assert_eq!(silent.len(), 8);
            let mut local = TcpStream::connect(("127.0.0.1", port)).unwrap();
            local.set_read_timeout(Some(Duration::from_millis(900))).unwrap();
            let started = Instant::now();
            let answer = if websocket {
                tungstenite::client("ws://localhost/", local).map(|(socket, _)| drop(socket)).map_err(|why| why.to_string())
            } else {
                let mut reply = [0; 2048];
                local.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n")
                    .and_then(|()| local.read(&mut reply)).map_err(|why| why.to_string()).and_then(|count| {
                    String::from_utf8_lossy(&reply[..count]).starts_with("HTTP/1.1 200").then_some(()).ok_or_else(|| format!("unexpected local answer: {}", String::from_utf8_lossy(&reply[..count])))
                })
            };
            let elapsed = started.elapsed();
            drop((silent, claim, probe_peer, probe));
            provider.disconnect_everyone("The fixture has finished.");
            server.stop();
            drop(server);
            std::thread::sleep(Duration::from_millis(100));
            std::fs::remove_dir_all(root).unwrap();
            outcomes.push((websocket, answer, elapsed));
        }
        eprintln!("transport answers while another account has a pending connection: {outcomes:?}");
        assert!(outcomes.iter().all(|(_, answer, elapsed)| answer.is_ok() && *elapsed < Duration::from_secs(1)), "another account prevented local answers within a second: {outcomes:?}");
    }
    #[test]
    fn one_ipv6_host_cannot_take_every_place_with_the_addresses_of_its_64() {
        let held = Arc::new(Mutex::new(Places::default()));
        let address = |prefix: u16, host: u16| super::super::admission::Source::Network(std::net::Ipv6Addr::new(0xfd12, 0x3456, 0x789a, prefix, 0, 0, 0, host).into());
        let taken: Vec<_> = (1..=40u16).filter_map(|host| { let source = address(1, host); Slot::take(&held, &source.source_id(), source.prefix_id().as_deref()).ok() }).collect();
        let source = address(1, 41);
        let refused = Slot::take(&held, &source.source_id(), source.prefix_id().as_deref()).err();
        let elsewhere = address(2, 1);
        let other = Slot::take(&held, &elsewhere.source_id(), elsewhere.prefix_id().as_deref());
        let known = Slot::take(&held, &address(1, 99).source_id(), None);
        let per_source: Vec<_> = (0..9).filter_map(|_| Slot::take(&held, &address(3, 1).source_id(), address(3, 1).prefix_id().as_deref()).ok()).collect();
        assert_eq!(per_source.len(), MAX_CONNECTIONS_PER_SOURCE, "the control failed: the per-address cap no longer holds");
        assert_eq!(taken.len(), MAX_CONNECTIONS_PER_PREFIX, "one IPv6 /64 took {} places", taken.len());
        assert!(refused.is_some_and(|why| why.contains("/64")), "the place past the /64's share was not refused by its /64");
        assert!(other.is_ok(), "another /64 was refused by this one's share");
        assert!(known.is_ok(), "an address the /64 cap does not count (the operator's own client) was refused");
        drop(taken);
        assert!(Slot::take(&held, &source.source_id(), source.prefix_id().as_deref()).is_ok(), "the /64's places were not given back");
        let source_text = crate::storage::atomic::read_regular_text(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/mcp/net.rs")).unwrap();
        let wired = crate::reachability::strip_test_blocks(&source_text);
        assert_eq!(wired.matches("Slot::take(&held, &source.source_id(), provider.capped_prefix_of(&source).as_deref())").count(), 2, "an accept loop does not count its places per /64");
    }

    #[test]
    fn a_reserved_clients_last_address_is_not_held_to_its_64s_share() {
        let held = super::super::admission::Source::Network("fd12:3456:789a:1::10".parse().unwrap());
        let neighbor = super::super::admission::Source::Network("fd12:3456:789a:1::11".parse().unwrap());
        let root = crate::storage::scratch::root().join(format!("mcp-prefix-share-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let layout = crate::storage::Layout::at(&root);
        let (token, _) = super::super::tokens::Store::load(super::super::tokens::store_path(&layout)).generate(crate::mcp::server::ClientTrust::Operator, Vec::new(), Vec::new(), crate::storage::perms::Policy::default()).unwrap();
        super::super::admission::Admission::load(&root).reserve(&token.id, 32, Some(&held), 0).unwrap();
        let provider = Provider::new(crate::daemon::registry::Registry::new(root.join("sessions"), crate::daemon::perm::Broker::new()), crate::storage::Layout::at(&root), super::super::provider::Settings { network_enabled:true, ..Default::default() });
        let (own, other) = (provider.capped_prefix_of(&held), provider.capped_prefix_of(&neighbor));
        drop(provider);
        let _ = std::fs::remove_dir_all(root);
        assert_eq!(other.as_deref(), Some("fd12:3456:789a:1::/64"), "the control failed: a neighbor on the /64 is not held to the /64's share");
        assert_eq!(own, None, "the operator's reserved client is held to the share a neighbor on its /64 can fill");
    }

    #[test]
    fn a_full_transport_answers_with_a_manual_pointer_and_logs_once() {
        let (root, provider, _) = fixture();
        let held = Arc::new(Mutex::new(Places::default()));
        let slots: Vec<_> = (0..256).map(|n| Slot::take(&held, &format!("account:{n}"), None).unwrap()).collect();
        let reason = Slot::take(&held, "account:65535", None).err().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        for _ in 0..2 {
            let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            client.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
            let (mut stream, _) = listener.accept().unwrap();
            refuse_connection(&provider, &mut stream, 503, &format!("{reason} Close unused connections and retry. {}", super::super::admission::MANUAL));
            let mut reply = [0; 2048];
            let count = client.read(&mut reply).unwrap();
            let reply = String::from_utf8_lossy(&reply[..count]);
            assert!(reply.starts_with("HTTP/1.1 503") && reply.contains("MCP network access and client places"), "{reply}");
        }
        let log = std::fs::read_to_string(root.join("daemon.log")).unwrap();
        assert!(log.contains(reason));
        assert_eq!(log.matches("MCP connection refused for 127.0.0.1:").count(), 1);
        drop(slots);
        assert!(Slot::take(&held, "account:65535", None).is_ok());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn one_authenticated_source_cannot_take_more_than_its_share_of_places() {
        let (root, provider, port) = fixture();
        let layout = crate::storage::Layout::at(&root);
        let mut store = crate::mcp::tokens::Store::load(crate::mcp::tokens::store_path(&layout));
        let tokens: Vec<_> = (0..9).map(|_| store.generate(crate::mcp::server::ClientTrust::Operator, Vec::new(), Vec::new(), crate::storage::perms::Policy::default()).unwrap().1).collect();
        provider.reload_tokens();
        let server = serve_websocket(Arc::clone(&provider)).unwrap();
        let mut clients = Vec::new();
        for token in tokens {
            let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            if let Ok((mut client, _)) = tungstenite::client("ws://localhost/", stream) {
                let request = serde_json::json!({"jsonrpc":"2.0", "id":1, "method":"initialize", "params":{"token":token}}).to_string();
                client.send(tungstenite::Message::Text(request.into())).unwrap();
                let answer = client.read().unwrap().into_text().unwrap();
                assert!(answer.contains("\"result\""), "{answer}");
                clients.push(client);
            }
        }
        let count = clients.len();
        drop(clients);
        provider.disconnect_everyone("The fixture has finished.");
        server.stop();
        drop(server);
        std::thread::sleep(Duration::from_millis(100));
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(count, 8, "one authenticated source can exhaust transport places with many tokens");
    }

    #[test]
    fn a_pending_source_is_refused_before_it_sends_transport_bytes() {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let mut replies = Vec::new();
        for websocket in [false, true] {
            let (root, provider, port) = fixture();
            let server = if websocket { serve_websocket(Arc::clone(&provider)) } else { serve_sse(Arc::clone(&provider)) }.unwrap();
            let first = bound_client_at(&runtime, port, std::net::Ipv4Addr::new(127, 0, 0, 2));
            let mut second = bound_client_at(&runtime, port, std::net::Ipv4Addr::new(127, 0, 0, 2));
            second.set_read_timeout(Some(Duration::from_millis(900))).unwrap();
            let mut bytes = [0; 2048];
            let answer = second.read(&mut bytes).map(|count| String::from_utf8_lossy(&bytes[..count]).to_string());
            drop((first, second));
            provider.disconnect_everyone("The fixture has finished.");
            server.stop();
            drop(server);
            std::thread::sleep(Duration::from_millis(100));
            std::fs::remove_dir_all(root).unwrap();
            replies.push((websocket, answer));
        }
        assert!(replies.iter().all(|(_, reply)| reply.as_ref().is_ok_and(|reply| reply.starts_with("HTTP/1.1 403") && reply.contains("MCP network access and client places"))), "an already-pending source was allowed to wait for transport bytes: {replies:?}");
    }

}

#[cfg(test)]
fn test_websocket_connection(provider: &Arc<Provider>, stream: TcpStream, by: Instant, policy: TransportPolicy) {
    let source = tcp_source(provider, &stream).unwrap();
    let handshake = provider.begin_handshake(&source, super::Transport::WebSocket, &stream).unwrap();
    websocket_connection(provider, stream, by, policy, handshake);
}

#[cfg(test)]
fn test_sse_connection(provider: &Arc<Provider>, streams: &Streams, mut stream: TcpStream, by: Instant, policy: TransportPolicy) {
    let source = tcp_source(provider, &stream).unwrap();
    let handshake = match provider.begin_handshake(&source, super::Transport::SseHttp, &stream) {
        Ok(handshake) => handshake,
        Err(why) => { respond(&mut stream, 403, "text/plain", &why); return; }
    };
    sse_connection(provider, streams, stream, by, policy, handshake);
}

#[cfg(test)]
mod loopback_account_boundary_tests {
    use super::*;

    #[test]
    fn loopback_tcp_is_owned_by_its_connecting_account() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (accepted, _) = listener.accept().unwrap();
        let source = tcp_source_with(&accepted, |_| Some(12345)).unwrap();
        assert_eq!(source, super::super::admission::Source::Account(12345), "loopback accounts still share their pending claim and transport places");
        drop(peer);
    }

    #[test]
    fn kernel_tables_identify_both_loopback_families_and_keep_unknown_accounts_separate() {
        for host in ["127.0.0.1:0", "[::1]:0"] {
            let listener = TcpListener::bind(host).unwrap();
            let peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let (accepted, _) = listener.accept().unwrap();
            // SAFETY: geteuid has no arguments or borrowed storage.
            let uid = unsafe { libc::geteuid() };
            assert_eq!(connecting_uid(&accepted), Some(uid));
            assert_eq!(tcp_source_with(&accepted, connecting_uid), Some(super::super::admission::Source::Account(uid)));
            assert_eq!(tcp_source_with(&accepted, |_| None), Some(super::super::admission::Source::Network(peer.local_addr().unwrap().ip())));
            let table = format!("0: {} {} 01 0:0 0:0 0 45678 0 1", proc_endpoint(peer.local_addr().unwrap()), proc_endpoint(peer.peer_addr().unwrap()));
            assert_eq!(uid_in_tcp_table(&table, accepted.peer_addr().unwrap(), accepted.local_addr().unwrap()), Some(45678));
            assert_eq!(uid_in_tcp_table(&table, accepted.local_addr().unwrap(), accepted.peer_addr().unwrap()), None);
            assert_eq!(uid_in_tcp_table(&table.replace(" 01 ", " 06 "), accepted.peer_addr().unwrap(), accepted.local_addr().unwrap()), None);
        }
    }

    #[test]
    fn closing_the_clients_write_half_does_not_lose_its_connecting_account() {
        for host in ["127.0.0.1:0", "[::1]:0"] {
            let listener = TcpListener::bind(host).unwrap();
            let peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let (accepted, _) = listener.accept().unwrap();
            peer.shutdown(std::net::Shutdown::Write).unwrap();
            // SAFETY: geteuid has no arguments or borrowed storage.
            let uid = unsafe { libc::geteuid() };
            assert_eq!(connecting_uid(&accepted), Some(uid), "a live half-closed socket lost its account identity");
        }
    }

    #[test]
    fn capacity_log_says_once_when_it_stops_counting_sources() {
        let root = crate::storage::scratch::root().join(crate::session::live::new_id());
        let provider = Provider::new(crate::daemon::registry::Registry::new(root.join("sessions"), crate::daemon::perm::Broker::new()), crate::storage::Layout::at(&root), Default::default());
        for number in 0..1030 { provider.note_network_refusal(&format!("source-{number}"), "All transport connection places are busy."); }
        let log = std::fs::read_to_string(root.join("daemon.log")).unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(log.matches("Further capacity refusals are no longer counted").count(), 1, "capacity overflow went silent");
    }
}

fn tcp_source_with(stream: &TcpStream, uid: impl FnOnce(&TcpStream) -> Option<u32>) -> Option<super::admission::Source> {
    let peer = stream.peer_addr().ok()?;
    let loopback = peer.ip().is_loopback() || matches!(peer.ip(), std::net::IpAddr::V6(ip) if ip.to_ipv4_mapped().is_some_and(|ip| ip.is_loopback()));
    Some(if loopback && let Some(uid) = uid(stream) { super::admission::Source::Account(uid) } else { super::admission::Source::Network(peer.ip()) })
}

fn tcp_source(provider: &Provider, stream: &TcpStream) -> Option<super::admission::Source> {
    tcp_source_with(stream, |stream| {
        let uid = connecting_uid(stream);
        if uid.is_none() { provider.note_tcp_account_fallback(); }
        uid
    })
}

fn proc_endpoint(address: std::net::SocketAddr) -> String {
    let ip = match address.ip() {
        std::net::IpAddr::V4(ip) => format!("{:08X}", u32::from_ne_bytes(ip.octets())),
        std::net::IpAddr::V6(ip) => ip.octets().as_chunks::<4>().0.iter().map(|word| format!("{:08X}", u32::from_ne_bytes(*word))).collect(),
    };
    format!("{ip}:{:04X}", address.port())
}

fn uid_in_tcp_table(table: &str, peer: std::net::SocketAddr, local: std::net::SocketAddr) -> Option<u32> {
    let peer = proc_endpoint(peer);
    let local = proc_endpoint(local);
    table.lines().find_map(|line| {
        let mut fields = line.split_whitespace();
        fields.next()?;
        if fields.next()? != peer || fields.next()? != local || !matches!(fields.next()?, "01" | "04" | "05" | "08" | "09" | "0B") { return None; }
        fields.nth(3)?.parse().ok()
    })
}

fn connecting_uid(stream: &TcpStream) -> Option<u32> {
    let peer = stream.peer_addr().ok()?;
    let local = stream.local_addr().ok()?;
    let path = if peer.is_ipv4() { "/proc/net/tcp" } else { "/proc/net/tcp6" };
    let table = crate::security::outbound::read_text_within(std::path::Path::new(path), 4 * 1024 * 1024).ok()?;
    uid_in_tcp_table(&table, peer, local)
}
