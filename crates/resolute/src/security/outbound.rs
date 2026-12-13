pub(crate) fn credential_transport_refusal(url: &str, credential: bool) -> Result<(), String> {
    if !credential { return Ok(()); }
    let parsed = reqwest::Url::parse(url).map_err(|_| "The credential destination is not a usable URL. Use https or wss for a remote MCP server.".to_string())?;
    if matches!(parsed.scheme(), "https" | "wss") { return Ok(()); }
    let host = parsed.host_str().unwrap_or_default().trim_matches(['[', ']']);
    let loopback = match host.parse::<std::net::IpAddr>() {
        Ok(ip) => ip.to_canonical().is_loopback(),
        Err(_) if host.eq_ignore_ascii_case("localhost") => true,
        Err(_) => {
            use std::net::ToSocketAddrs;
            (host, parsed.port_or_known_default().unwrap_or(80)).to_socket_addrs().is_ok_and(|addresses| {
                let addresses: Vec<_> = addresses.collect();
                !addresses.is_empty() && addresses.iter().all(|address| address.ip().to_canonical().is_loopback())
            })
        }
    };
    if loopback { return Ok(()); }
    Err("The MCP credential was not sent: plain http/ws to a non-loopback host exposes it. Use https or wss for the remote server.".to_string())
}

pub(crate) fn check_credential_peer(tls: bool, credential: bool, peer: std::net::IpAddr) -> std::io::Result<()> {
    if credential && !tls && !peer.to_canonical().is_loopback() {
        return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied,
            "The MCP credential was not sent: the plain connection is not loopback. Use https or wss for the remote server."));
    }
    Ok(())
}

pub fn a_client_that_stays_where_it_was_sent() -> reqwest::ClientBuilder {
    reqwest::Client::builder().redirect(reqwest::redirect::Policy::none())
}

pub fn is_a_redirect(status: u16) -> bool {
    (300..400).contains(&status)
}

pub fn redirect_notice(status: u16) -> String {
    format!(
        "The endpoint answered {status}, which points the request at a different \
         address. Nothing was sent there: where a request goes is decided by the \
         address you configured, not by the answer that comes back, because the \
         request carries what only that address is trusted with. Check the address \
         you set."
    )
}


const MAX_PEER_REPLY_BYTES: usize = 16 * 1024 * 1024;

async fn peer_reply_bytes(mut response: reqwest::Response) -> Result<Vec<u8>, String> {
    let read = async {
        let refused = || "The peer's reply exceeds the 16 MiB byte limit. The operator must check the configured endpoint; its provider must reduce the reply below this limit.".to_string();
        if response.content_length().is_some_and(|n| n > MAX_PEER_REPLY_BYTES as u64) { return Err(refused()); }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|why| format!("The peer reply could not be read: {why}. The operator should check the configured endpoint and connectivity before retrying."))? {
            if chunk.len() > MAX_PEER_REPLY_BYTES.saturating_sub(bytes.len()) { return Err(refused()); }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    };
    tokio::time::timeout(std::time::Duration::from_secs(30), read).await
        .map_err(|_| "The peer did not finish its reply within 30 seconds. The operator should check the configured endpoint and connectivity before retrying.".to_string())?
}

pub async fn read_peer_text(response: reqwest::Response) -> Result<String, String> {
    Ok(String::from_utf8_lossy(&peer_reply_bytes(response).await?).into_owned())
}

pub async fn read_peer_error_text(response: reqwest::Response) -> Result<String, String> {
    String::from_utf8(peer_reply_bytes(response).await?).map_err(|why| format!("The peer reply is not valid UTF-8 text: {why}. The endpoint provider must return UTF-8; the operator should check the configured endpoint."))
}

pub async fn read_peer_json(response: reqwest::Response) -> Result<serde_json::Value, String> {
    serde_json::from_slice(&peer_reply_bytes(response).await?).map_err(|why| format!("The peer reply is not valid JSON: {why}. The endpoint provider must return JSON; the operator should check the configured endpoint."))
}

#[derive(Debug)]
pub(crate) struct PeerTcp {
    stream: std::net::TcpStream,
    until: Option<std::time::Instant>,
    each_write: Option<std::time::Duration>,
}

impl PeerTcp {
    pub(crate) fn within(stream: std::net::TcpStream, until: std::time::Instant) -> Self {
        let each_write = stream.write_timeout().ok().flatten();
        Self { stream, until: Some(until), each_write }
    }
    pub(crate) fn tcp_stream(&self) -> &std::net::TcpStream { &self.stream }
    pub(crate) fn release_peer_deadline(&mut self) -> std::io::Result<()> {
        self.until = None;
        self.stream.set_read_timeout(None)?;
        self.stream.set_write_timeout(self.each_write)
    }
    pub(crate) fn released(mut self) -> std::io::Result<std::net::TcpStream> {
        self.release_peer_deadline()?;
        Ok(self.stream)
    }
    fn time_left(&self) -> std::io::Result<Option<std::time::Duration>> {
        self.until.map(|until| until.checked_duration_since(std::time::Instant::now())
            .filter(|left| !left.is_zero()).ok_or_else(|| std::io::Error::new(std::io::ErrorKind::TimedOut,
            "The peer did not finish its handshake within the deadline. The operator should check the configured endpoint and connectivity before retrying."))).transpose()
    }
}

impl std::os::fd::AsRawFd for PeerTcp {
    fn as_raw_fd(&self) -> std::os::fd::RawFd { std::os::fd::AsRawFd::as_raw_fd(&self.stream) }
}

#[cfg(test)]
thread_local! { static THE_NEXT_PEER_CALLS_ARE_INTERRUPTED: std::cell::Cell<u8> = const { std::cell::Cell::new(0) }; }

fn as_the_peer_answered(call: impl FnOnce() -> std::io::Result<usize>) -> std::io::Result<usize> {
    #[cfg(test)]
    if THE_NEXT_PEER_CALLS_ARE_INTERRUPTED.with(|left| left.get() > 0 && { left.set(left.get() - 1); true }) { return Err(std::io::Error::from(std::io::ErrorKind::Interrupted)); }
    call()
}

impl std::io::Read for PeerTcp {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        loop {
            if let Some(left) = self.time_left()? { self.stream.set_read_timeout(Some(left))?; }
            match as_the_peer_answered(|| std::io::Read::read(&mut self.stream, bytes)) {
                Err(why) if why.kind() == std::io::ErrorKind::Interrupted => continue,
                answered => return answered,
            }
        }
    }
}

impl std::io::Write for PeerTcp {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        loop {
            if let Some(left) = self.time_left()? { self.stream.set_write_timeout(Some(left))?; }
            match as_the_peer_answered(|| std::io::Write::write(&mut self.stream, bytes)) {
                Err(why) if why.kind() == std::io::ErrorKind::Interrupted => continue,
                answered => return answered,
            }
        }
    }
    fn flush(&mut self) -> std::io::Result<()> { std::io::Write::flush(&mut self.stream) }
}

#[derive(Debug)]
pub struct WebSocketInput {
    stream: tungstenite::stream::MaybeTlsStream<PeerTcp>,
    left: usize,
    tail: u32,
    head_done: bool,
}

impl WebSocketInput {
    pub(crate) fn websocket_tcp(&self) -> std::io::Result<&std::net::TcpStream> {
        match &self.stream {
            tungstenite::stream::MaybeTlsStream::Plain(stream) => Ok(stream.tcp_stream()),
            tungstenite::stream::MaybeTlsStream::Rustls(tls) => Ok(tls.get_ref().tcp_stream()),
            _ => Err(std::io::Error::other("The WebSocket transport is of an unexpected kind. The operator should run `resolute doctor` and report this transport failure to the Resolute maintainer.")),
        }
    }
    fn release_websocket_deadline(&mut self) -> std::io::Result<()> {
        match &mut self.stream {
            tungstenite::stream::MaybeTlsStream::Plain(stream) => stream.release_peer_deadline(),
            tungstenite::stream::MaybeTlsStream::Rustls(tls) => tls.get_mut().release_peer_deadline(),
            _ => Err(std::io::Error::other("The WebSocket transport is of an unexpected kind. The operator should run `resolute doctor` and report this transport failure to the Resolute maintainer.")),
        }
    }
}

impl std::io::Read for WebSocketInput {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        if bytes.is_empty() { return Ok(0); }
        if self.head_done { return std::io::Read::read(&mut self.stream, bytes); }
        if self.left == 0 { return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "The WebSocket upgrade head exceeds the 64 KiB byte limit. The endpoint provider must reduce the HTTP upgrade head; the operator should check the configured endpoint.")); }
        let available = bytes.len().min(self.left);
        let read = std::io::Read::read(&mut self.stream, &mut bytes[..available])?;
        self.left -= read;
        for byte in &bytes[..read] {
            self.tail = (self.tail << 8) | *byte as u32;
            if self.tail == u32::from_be_bytes(*b"\r\n\r\n") { self.head_done = true; break; }
        }
        Ok(read)
    }
}

impl std::io::Write for WebSocketInput {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> { std::io::Write::write(&mut self.stream, bytes) }
    fn flush(&mut self) -> std::io::Result<()> { std::io::Write::flush(&mut self.stream) }
}

pub(crate) const AN_ADDRESS_IS_GIVEN_AT_LEAST: std::time::Duration = std::time::Duration::from_secs(3);

pub(crate) fn a_connection_by(addresses: impl IntoIterator<Item = std::net::SocketAddr>, until: std::time::Instant) -> std::io::Result<std::net::TcpStream> {
    a_connection_by_recorded(addresses, until, |_| Ok(()))
}

pub(crate) fn a_connection_by_recorded(addresses: impl IntoIterator<Item = std::net::SocketAddr>, until: std::time::Instant, mut before_connect: impl FnMut(std::net::SocketAddr) -> std::io::Result<()>) -> std::io::Result<std::net::TcpStream> {
    a_connection_through(addresses, until, |address, this_one| {
        before_connect(address)?;
        std::net::TcpStream::connect_timeout(&address, this_one)
    })
}

fn a_connection_through(addresses: impl IntoIterator<Item = std::net::SocketAddr>, until: std::time::Instant, mut connect: impl FnMut(std::net::SocketAddr, std::time::Duration) -> std::io::Result<std::net::TcpStream>) -> std::io::Result<std::net::TcpStream> {
    let addresses: Vec<std::net::SocketAddr> = addresses.into_iter().collect();
    let mut last = None;
    for (tried, address) in addresses.iter().enumerate() {
        let Some(left) = until.checked_duration_since(std::time::Instant::now()).filter(|left| !left.is_zero()) else {
            break;
        };
        let still_to_try = (addresses.len() - tried) as u32;
        let this_one = (left / still_to_try).max(AN_ADDRESS_IS_GIVEN_AT_LEAST).min(left);
        match connect(*address, this_one) {
            Ok(stream) => return Ok(stream),
            Err(why) => last = Some(why),
        }
    }
    Err(match last {
        Some(why) if until > std::time::Instant::now() => why,
        Some(_) => std::io::Error::new(std::io::ErrorKind::TimedOut, "no address of the host took the connection before the deadline"),
        None => std::io::Error::new(std::io::ErrorKind::AddrNotAvailable, "the host name resolved to no address"),
    })
}

#[cfg(test)]
pub(crate) fn a_port_that_drops_every_syn() -> (std::net::TcpListener, std::net::TcpStream, std::net::SocketAddr) {
    use std::os::fd::AsRawFd;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    // SAFETY: the descriptor belongs to the listener, which is alive for this call.
    assert_eq!(unsafe { libc::listen(listener.as_raw_fd(), 0) }, 0, "the listener's backlog could not be narrowed");
    let address = listener.local_addr().unwrap();
    let filling = std::net::TcpStream::connect(address).unwrap();
    let control = std::net::TcpStream::connect_timeout(&address, std::time::Duration::from_millis(300));
    assert!(control.is_err(), "the control failed: a full accept queue on this host still answered a SYN");
    (listener, filling, address)
}

pub type WebSocket = tungstenite::WebSocket<WebSocketInput>;


pub const A_HANDSHAKE_FINISHES_WITHIN: std::time::Duration = std::time::Duration::from_secs(30);

pub fn a_websocket_that_stays_where_it_was_sent<Req: tungstenite::client::IntoClientRequest>(
    request: Req,
) -> tungstenite::Result<(WebSocket, tungstenite::handshake::client::Response)> {
    a_websocket_established_within(request, A_HANDSHAKE_FINISHES_WITHIN)
}

fn a_websocket_established_within<Req: tungstenite::client::IntoClientRequest>(
    request: Req,
    within: std::time::Duration,
) -> tungstenite::Result<(WebSocket, tungstenite::handshake::client::Response)> {
    let not_established = |kind: std::io::ErrorKind, why: &dyn std::fmt::Display| tungstenite::Error::Io(std::io::Error::new(kind, format!(
        "The WebSocket connection could not be established: {why}. The operator must check the configured ws or wss URL, TLS trust and connectivity before retrying."
    )));
    a_websocket_within(request, within).map_err(|why| match why {
        tungstenite::Error::Http(response) => tungstenite::Error::Http(response),
        tungstenite::Error::Io(said) if said.get_ref().is_some() => tungstenite::Error::Io(said),
        tungstenite::Error::Io(raw) => not_established(raw.kind(), &raw),
        why => not_established(std::io::ErrorKind::Other, &why),
    })
}

fn a_websocket_within<Req: tungstenite::client::IntoClientRequest>(
    request: Req,
    within: std::time::Duration,
) -> tungstenite::Result<(WebSocket, tungstenite::handshake::client::Response)> {
    use std::net::ToSocketAddrs;
    let until = std::time::Instant::now() + within;
    let request = request.into_client_request()?;
    let uri = request.uri().clone();
    let tls = match uri.scheme_str() {
        Some("ws") => false,
        Some("wss") => true,
        _ => return Err(tungstenite::Error::Url(tungstenite::error::UrlError::UnsupportedUrlScheme)),
    };
    let host = uri.host().ok_or(tungstenite::Error::Url(tungstenite::error::UrlError::NoHostName))?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let port = uri.port_u16().unwrap_or(if tls { 443 } else { 80 });
    let stream = a_connection_by((host, port).to_socket_addrs()?, until)
        .map_err(|_| tungstenite::Error::Url(tungstenite::error::UrlError::UnableToConnect(uri.to_string())))?;
    check_credential_peer(tls, request.headers().contains_key(tungstenite::http::header::AUTHORIZATION), stream.peer_addr()?.ip())?;
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(within))?;
    stream.set_write_timeout(Some(within))?;
    let stream = PeerTcp::within(stream, until);
    let transport = if tls {
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let config = rustls::ClientConfig::builder_with_provider(rustls::crypto::ring::default_provider().into())
            .with_safe_default_protocol_versions().map_err(|why| tungstenite::Error::Io(std::io::Error::other(why)))?
            .with_root_certificates(roots).with_no_client_auth();
        let name = rustls::pki_types::ServerName::try_from(host.to_string()).map_err(|why| tungstenite::Error::Io(std::io::Error::other(why)))?;
        let connection = rustls::ClientConnection::new(std::sync::Arc::new(config), name).map_err(|why| tungstenite::Error::Io(std::io::Error::other(why)))?;
        tungstenite::stream::MaybeTlsStream::Rustls(rustls::StreamOwned::new(connection, stream))
    } else { tungstenite::stream::MaybeTlsStream::Plain(stream) };
    let input = WebSocketInput { stream: transport, left: 64 * 1024, tail: 0, head_done: false };
    let (mut socket, response) = tungstenite::client::client_with_config(request, input, None).map_err(|failed| match failed {
        tungstenite::HandshakeError::Failure(why) => why,
        tungstenite::HandshakeError::Interrupted(_) => tungstenite::Error::Io(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            format!("{host} took the connection and did not finish the WebSocket handshake within {}s. The operator should check the configured endpoint and connectivity before retrying.", within.as_secs_f32()),
        )),
    })?;
    socket.get_mut().release_websocket_deadline()?;
    Ok((socket, response))
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_that_accepts_and_never_answers_the_upgrade_does_not_hold_the_caller() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let held = std::thread::spawn(move || listener.accept().map(|(stream, _)| {
            let _ = released.recv_timeout(std::time::Duration::from_secs(30));
            drop(stream);
        }));
        let (said, heard) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = said.send(a_websocket_within(format!("ws://{address}/"), std::time::Duration::from_millis(300)).map(|_| ()));
        });
        let answered = heard.recv_timeout(std::time::Duration::from_secs(20));
        let _ = release.send(());
        let _ = held.join();
        assert!(
            matches!(answered, Ok(Err(_))),
            "a server that took the connection and never answered the upgrade held the caller past its deadline: {answered:?}"
        );
    }

    #[test]
    fn the_redirect_range_is_the_three_hundreds() {
        assert!(!is_a_redirect(299));
        assert!(is_a_redirect(300));
        assert!(is_a_redirect(307));
        assert!(is_a_redirect(399));
        assert!(!is_a_redirect(400));
    }

    #[test]
    fn the_notice_says_the_status_and_that_nothing_was_sent() {
        let said = redirect_notice(307);
        assert!(said.contains("307"), "{said}");
        assert!(said.contains("Nothing was sent there"), "{said}");
        assert!(said.contains("address you configured"), "{said}");
    }
}

#[cfg(test)]
pub(crate) fn peer_reply_for_bound(kind: &str, body: String) -> (String, std::thread::JoinHandle<usize>) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let kind = kind.to_string();
    let peer = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
        stream.set_write_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") && head.len() < 16384 {
            let mut byte = [0];
            if stream.read(&mut byte).unwrap_or(0) == 0 { break; }
            head.push(byte[0]);
        }
        assert!(head.ends_with(b"\r\n\r\n"));
        let request=String::from_utf8(head).unwrap();
        let length=request.lines().find_map(|line|line.split_once(':').filter(|(name,_)|name.eq_ignore_ascii_case("content-length")).and_then(|(_,value)|value.trim().parse::<usize>().ok())).unwrap_or(0);
        assert!(length<=1024*1024);let mut received_body=vec![0;length];stream.read_exact(&mut received_body).unwrap();

        let header = format!("HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nConnection: close\r\n\r\n",  );
        let _ = stream.write_all(header.as_bytes());
        let mut sent = 0;
        for chunk in body.as_bytes().chunks(16384) {
            if stream.write_all(chunk).is_err() { break; }
            sent += chunk.len();
        }
        sent
    });
    (format!("http://{address}"), peer)
}

#[cfg(test)]
mod peer_input_bounds {
    use super::*;
    #[test]
    fn a_peer_websocket_head_is_refused_before_it_exceeds_the_byte_limit() {
        use std::io::{Read,Write};
        let started=std::time::Instant::now();
        for large in [false,true] {
            let listener=std::net::TcpListener::bind("127.0.0.1:0").unwrap();let address=listener.local_addr().unwrap();
            let peer=std::thread::spawn(move || {
                let (mut stream,_)=listener.accept().unwrap();stream.set_write_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
                let mut head=Vec::new();while !head.ends_with(b"\r\n\r\n") {let mut byte=[0];stream.read_exact(&mut byte).unwrap();head.push(byte[0]);}
                let request=String::from_utf8(head).unwrap();
                let key=request.lines().find_map(|line|line.split_once(':').filter(|(name,_)|name.eq_ignore_ascii_case("sec-websocket-key")).map(|(_,value)|value.trim())).unwrap();
                let accept=tungstenite::handshake::derive_accept_key(key.as_bytes());
                let value=if large {"x".repeat(1024*1024)} else {"control".to_string()};
                let head=format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\nX-Peer: {value}\r\n\r\n");
                let mut sent=0;for chunk in head.as_bytes().chunks(16384) {if stream.write_all(chunk).is_err(){break;}sent+=chunk.len();}sent
            });
            let answer=a_websocket_that_stays_where_it_was_sent(format!("ws://{address}/"));
            let sent=peer.join().unwrap();
            eprintln!("peer WebSocket upgrade: large={large} bytes_sent={sent} elapsed={:?}",started.elapsed());
            if large {assert!(answer.as_ref().err().is_some_and(|why|why.to_string().contains("byte limit")),"oversized valid upgrade head was accepted: {}",answer.is_ok());}
            else {assert!(answer.is_ok(),"small upgrade control failed: {:?}", answer.as_ref().err());}
        }
    }
}

#[cfg(test)]
pub(crate) fn peer_holds_header_for_bound() -> (String,std::thread::JoinHandle<()>) {
    use std::io::{Read,Write};
    let listener=std::net::TcpListener::bind("127.0.0.1:0").unwrap();let address=listener.local_addr().unwrap();
    let peer=std::thread::spawn(move || {let (mut stream,_)=listener.accept().unwrap();stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();let mut head=Vec::new();while !head.ends_with(b"\r\n\r\n") {let mut byte=[0];stream.read_exact(&mut byte).unwrap();head.push(byte[0]);}std::thread::sleep(std::time::Duration::from_secs(2));let _=stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}");});
    (format!("http://{address}"),peer)
}

#[cfg(test)]
mod peer_tls_deadline {
    use super::*;
    #[test]
    fn a_peer_tls_trickle_cannot_renew_the_handshake_deadline() {
        use std::io::{Read,Write};
        let listener=std::net::TcpListener::bind("127.0.0.1:0").unwrap();let address=listener.local_addr().unwrap();
        const TRICKLE: usize = 200;
        let peer=std::thread::spawn(move || {
            let (mut stream,_)=listener.accept().unwrap();stream.set_read_timeout(Some(std::time::Duration::from_secs(30))).unwrap();
            let mut hello=[0;8192];let heard=stream.read(&mut hello).unwrap_or(0);
            let _=stream.write_all(&[22,3,3,16,0]);
            let mut trickled=0;
            for _ in 0..TRICKLE {if stream.write_all(&[0]).is_err(){break;}trickled+=1;std::thread::sleep(std::time::Duration::from_millis(100));}
            (heard,trickled)
        });
        let (tx,rx)=std::sync::mpsc::channel();let started=std::time::Instant::now();
        let caller=std::thread::spawn(move || {let _=tx.send(a_websocket_within(format!("wss://{address}/"),std::time::Duration::from_secs(3)).map(|_|()));});
        let answer=rx.recv_timeout(std::time::Duration::from_secs(60));let elapsed=started.elapsed();let (heard,trickled)=peer.join().unwrap();caller.join().unwrap();
        eprintln!("peer TLS trickle: completed={} elapsed={elapsed:?} hello={heard} bytes trickled={trickled} of {TRICKLE}",answer.is_ok());
        assert!(heard>0,"the control failed: no TLS hello reached the trickling peer, so the deadline was never tested against a trickle");
        assert!(matches!(answer,Ok(Err(_))),"the TLS handshake against a trickling peer did not fail: {answer:?}");
        assert!(trickled<TRICKLE,"a byte trickle renewed every socket timeout and held the TLS handshake until the peer stopped trickling");
    }
}

pub(crate) fn read_file_within(at: &std::path::Path, most: u64) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(at)?;
    if !file.metadata()?.is_file() { return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "The input is not a regular file.")); }
    let mut bytes = Vec::new();
    file.take(most.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > most { return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, format!("The input exceeds the byte limit of {most} bytes."))); }
    Ok(bytes)
}

pub(crate) fn said_whole(err: &impl std::fmt::Display) -> String {
    let said = err.to_string();
    match said.ends_with('.') {
        true => said,
        false => format!("{said}."),
    }
}

pub(crate) fn read_text_within(at: &std::path::Path, most: u64) -> std::io::Result<String> {
    String::from_utf8(read_file_within(at, most)?).map_err(|why| std::io::Error::new(std::io::ErrorKind::InvalidData, format!("The input is not valid UTF-8: {why}.")))
}

#[cfg(test)]
mod one_deadline_across_addresses {
    #[test]
    fn an_address_that_drops_every_syn_leaves_time_for_the_next_one() {
        let (_listener, _filling, dropping) = super::a_port_that_drops_every_syn();
        let answering = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let deadline = std::time::Duration::from_secs(8);
        let mut enforced = Vec::new();
        let until = std::time::Instant::now() + deadline;
        let reached = super::a_connection_through([dropping, answering.local_addr().unwrap()], until, |address, timeout| {
            enforced.push((address, timeout));
            std::net::TcpStream::connect_timeout(&address, timeout)
        });
        let ended = std::time::Instant::now();
        eprintln!("a dropping address then an answering one, 8 s in all: {:?}, connect timeouts {enforced:?}, ended {:?} before the deadline", reached.as_ref().map(|stream| stream.peer_addr().ok()), until.checked_duration_since(ended));
        assert!(!enforced.is_empty() && enforced[0].1 <= deadline / 2, "the first of two addresses was connected with more than half of one deadline: {enforced:?}");
        if enforced.len() == 1 {
            assert!(ended >= until, "the answering address was skipped while time was left: {reached:?}, connect timeouts {enforced:?}");
            crate::enforcement::stood_down("reaching the answering address after a dropping one", Some(&format!("this host held the first connect past its {:?} timeout, so the deadline ran out before the second address", enforced[0].1)), "this lib gate on a host that is not under load");
        } else {
            assert!(reached.as_ref().is_ok_and(|stream| stream.peer_addr().ok() == answering.local_addr().ok()), "the answering address was tried and not reached: {reached:?}, connect timeouts {enforced:?}");
        }
    }

    #[test]
    fn one_deadline_holds_across_every_address_a_host_resolves_to() {
        let (_listener, _filling, address) = super::a_port_that_drops_every_syn();
        let deadline = std::time::Duration::from_millis(600);
        let mut enforced = Vec::new();
        let reached = super::a_connection_through([address, address, address], std::time::Instant::now() + deadline, |address, timeout| {
            enforced.push(timeout);
            std::net::TcpStream::connect_timeout(&address, timeout)
        });
        eprintln!("three addresses that drop every SYN, one 600 ms deadline: {:?}, connect timeouts {enforced:?}", reached.as_ref().map(|_| ()));
        assert!(reached.is_err(), "the control failed: a port that drops every SYN took the connection");
        assert!(!enforced.is_empty(), "the control failed: no address was tried");
        assert!(enforced.iter().sum::<std::time::Duration>() <= deadline, "the resolved addresses were connected with more than the one deadline between them: {enforced:?}");
    }
}

#[cfg(test)]
mod peer_deadline_release {
    #[test]
    fn a_released_handshake_deadline_gives_writes_back_their_own_timeout() {
        use std::io::Write;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let stream = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (_held, _) = listener.accept().unwrap();
        let each_write = std::time::Duration::from_secs(30);
        stream.set_write_timeout(Some(each_write)).unwrap();
        let mut peer = super::PeerTcp::within(stream, std::time::Instant::now() + std::time::Duration::from_secs(2));
        peer.write_all(b"x").unwrap();
        let during = peer.tcp_stream().write_timeout().unwrap();
        peer.release_peer_deadline().unwrap();
        let after = peer.tcp_stream().write_timeout().unwrap();
        assert!(during.is_some_and(|left| left <= std::time::Duration::from_secs(2)), "the control failed: the handshake deadline did not bound the write ({during:?})");
        assert_eq!(after, Some(each_write), "after the handshake every write keeps only the seconds the handshake had left");
    }
}

#[cfg(test)]
mod error_text_gate {
    #[test]
    fn peer_text_replaces_invalid_bytes_but_provider_errors_refuse_them() {
        use std::io::{Read, Write};
        for (body, strict) in [(b"ordinary error".as_slice(), true), (b"broken \xff error".as_slice(), true), (b"broken \xff error".as_slice(), false)] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let body = body.to_vec();
            let invalid = std::str::from_utf8(&body).is_err();
            let server = std::thread::spawn(move || { let (mut stream, _) = listener.accept().unwrap(); let mut request=[0;4096];let _=stream.read(&mut request);write!(stream, "HTTP/1.1 400 Bad Request\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();stream.write_all(&body).unwrap(); });
            let runtime = tokio::runtime::Runtime::new().unwrap();
            let result = runtime.block_on(async { let response = reqwest::Client::new().get(format!("http://{address}/")).send().await.unwrap();if strict { super::read_peer_error_text(response).await } else { super::read_peer_text(response).await } });
            server.join().unwrap();
            if invalid && strict { assert!(result.is_err_and(|why| why.contains("UTF-8")), "invalid provider error bytes were silently replaced"); }
            else { assert_eq!(result.unwrap(), if invalid { "broken � error" } else { "ordinary error" }); }
        }
    }
}

#[cfg(test)]
mod repair_copy_once_gate {
    #[test]
    fn a_websocket_failure_raised_here_carries_its_repair_sentence_once() {
        use std::io::Read;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(std::time::Duration::from_secs(60))).unwrap();
            let mut head = [0; 4096];
            while stream.read(&mut head).is_ok_and(|read| read > 0) {}
        });
        let failed = super::a_websocket_established_within(format!("ws://{address}/"), std::time::Duration::from_secs(2)).unwrap_err();
        server.join().unwrap();
        let said = failed.to_string();
        assert!(said.contains("did not finish the WebSocket handshake") || said.contains("did not finish its handshake within the deadline"), "the control failed: the silent server was not seen as a stalled handshake: {said}");
        assert_eq!(said.matches("The operator").count(), 1, "a failure this module already explained was explained again at the boundary: {said}");
        assert!(said.matches("IO error").count() <= 1, "{said}");
        let refused = super::a_websocket_established_within(format!("ws://{address}/"), std::time::Duration::from_millis(300)).unwrap_err().to_string();
        assert!(refused.contains("could not be established") && refused.contains("The operator must check"), "a raw connection failure reached the caller with no repair: {refused}");
    }

    #[test]
    fn an_unreadable_text_input_does_not_name_its_path_because_every_caller_does() {
        let dir = crate::storage::scratch::root().join(format!("outbound-text-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("broken.txt");
        std::fs::write(&file, b"broken \xff text").unwrap();
        let said = super::read_text_within(&file, 1024).unwrap_err().to_string();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(said.contains("not valid UTF-8") && !said.to_ascii_lowercase().contains("operator"), "the reader named an actor its callers cannot vouch for: {said}");
        assert!(!said.contains("broken.txt"), "the path is printed twice at every caller: {said}");
    }
}

#[cfg(test)]
mod a_peer_call_a_signal_interrupts {
    #[test]
    fn an_interrupted_read_or_write_is_made_again_within_the_deadline() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let client = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut server, _) = listener.accept().unwrap();
        server.write_all(b"ping").unwrap();
        let mut peer = super::PeerTcp::within(client, std::time::Instant::now() + std::time::Duration::from_secs(10));
        let mut heard = [0u8; 4];
        super::THE_NEXT_PEER_CALLS_ARE_INTERRUPTED.with(|left| left.set(2));
        let read = peer.read(&mut heard);
        assert!(matches!(read, Ok(4)) && &heard == b"ping", "a read a signal interrupted was not made again: {read:?}");
        super::THE_NEXT_PEER_CALLS_ARE_INTERRUPTED.with(|left| left.set(2));
        let wrote = peer.write(b"pong");
        assert!(matches!(wrote, Ok(4)), "a write a signal interrupted was not made again: {wrote:?}");
        let mut back = [0u8; 4];
        server.read_exact(&mut back).unwrap();
        assert_eq!(&back, b"pong", "the control failed: the retried write did not reach the server");
        let mut late = super::PeerTcp::within(server, std::time::Instant::now());
        super::THE_NEXT_PEER_CALLS_ARE_INTERRUPTED.with(|left| left.set(1));
        assert!(late.read(&mut back).is_err_and(|why| why.kind() == std::io::ErrorKind::TimedOut), "an interrupted call past its deadline was retried instead of timing out");
        super::THE_NEXT_PEER_CALLS_ARE_INTERRUPTED.with(|left| left.set(0));
    }
}
