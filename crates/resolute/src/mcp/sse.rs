use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::sync::mpsc;

use super::remote::{ConnectError, Incoming, Peer};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub host: String,
    pub port: u16,
    pub tls: bool,
    pub path: String,
}

impl Endpoint {
    pub fn parse(url: &str) -> Result<Endpoint, String> {
        let url = &crate::mcp::stdio::endpoint_for_display(url);
        let (scheme, rest) = url.split_once("://").ok_or_else(|| {
            format!("`{url}` has no scheme - it should begin `http://` or `https://`")
        })?;
        let (tls, default_port) = match scheme.to_ascii_lowercase().as_str() {
            "http" => (false, 80),
            "https" => (true, 443),
            other => {
                return Err(format!(
                    "`{other}://` is not a scheme the SSE transport speaks - it is `http` or \
                     `https`"
                ));
            }
        };
        let (authority, path) = match rest.find(['/', '?', '#']) {
            Some(at) => (&rest[..at], rest[at..].to_string()),
            None => (rest, "/".to_string()),
        };
        let authority = authority.rsplit('@').next().unwrap_or(authority);
        if authority.is_empty() {
            return Err(format!("`{url}` names no host"));
        }
        let (host, port) = if let Some(closing) = authority.rfind(']') {
            let host = authority[..=closing].to_string();
            match authority[closing + 1..].strip_prefix(':') {
                Some(port) => (host, port.parse().map_err(|_| bad_port(url, port))?),
                None => (host, default_port),
            }
        } else {
            match authority.rsplit_once(':') {
                Some((host, port)) if !host.is_empty() => (
                    host.to_string(),
                    port.parse().map_err(|_| bad_port(url, port))?,
                ),
                _ => (authority.to_string(), default_port),
            }
        };
        Ok(Endpoint {
            host,
            port,
            tls,
            path,
        })
    }

    fn host_header(&self) -> String {
        let default = if self.tls { 443 } else { 80 };
        if self.port == default {
            self.host.clone()
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    fn at(&self, path: &str) -> Endpoint {
        Endpoint {
            path: path.to_string(),
            ..self.clone()
        }
    }
}

fn bad_port(url: &str, port: &str) -> String {
    format!("`{url}` has port `{port}`, which is not a number between 1 and 65535")
}

enum Socket {
    Plain(crate::security::outbound::PeerTcp),
    Tls(Box<rustls::StreamOwned<rustls::ClientConnection, crate::security::outbound::PeerTcp>>),
}

impl Socket {
    fn raw_fd(&self) -> RawFd {
        match self {
            Socket::Plain(stream) => stream.as_raw_fd(),
            Socket::Tls(tls) => tls.get_ref().as_raw_fd(),
        }
    }

    fn waits_as_long_as_the_stream_lasts(&mut self) -> std::io::Result<()> {
        match self {
            Socket::Plain(stream) => stream.release_peer_deadline(),
            Socket::Tls(tls) => tls.get_mut().release_peer_deadline(),
        }
    }
}

impl Read for Socket {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Socket::Plain(stream) => stream.read(buf),
            Socket::Tls(tls) => tls.read(buf),
        }
    }
}

impl Write for Socket {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Socket::Plain(stream) => stream.write(buf),
            Socket::Tls(tls) => tls.write(buf),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Socket::Plain(stream) => stream.flush(),
            Socket::Tls(tls) => tls.flush(),
        }
    }
}

fn tls_config() -> std::sync::Arc<rustls::ClientConfig> {
    use std::sync::OnceLock;
    static CONFIG: OnceLock<std::sync::Arc<rustls::ClientConfig>> = OnceLock::new();
    std::sync::Arc::clone(CONFIG.get_or_init(|| {
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(
            webpki_roots::TLS_SERVER_ROOTS
                .iter()
                .cloned()
                .map(|anchor| rustls::pki_types::TrustAnchor {
                    subject: anchor.subject,
                    subject_public_key_info: anchor.subject_public_key_info,
                    name_constraints: anchor.name_constraints,
                }),
        );
        let config = rustls::ClientConfig::builder_with_provider(
            rustls::crypto::ring::default_provider().into(),
        )
        .with_safe_default_protocol_versions()
        .expect("ring supports the default protocol versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
        std::sync::Arc::new(config)
    }))
}

const SOCKET_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

fn open(endpoint: &Endpoint) -> Result<Socket, ConnectError> {
    open_by(endpoint, std::time::Instant::now() + SOCKET_TIMEOUT)
}

fn open_by(endpoint: &Endpoint, until: std::time::Instant) -> Result<Socket, ConnectError> {
    use std::net::ToSocketAddrs;
    let host = endpoint.host.trim_matches(['[', ']']);
    let addr = format!("{host}:{}", endpoint.port);
    let stream = (host, endpoint.port)
        .to_socket_addrs()
        .and_then(|addresses| crate::security::outbound::a_connection_by(addresses, until))
        .map_err(|err| ConnectError::Failed(format!("cannot reach {addr}: {err}")))?;
    stream
        .set_read_timeout(Some(SOCKET_TIMEOUT))
        .and_then(|()| stream.set_write_timeout(Some(SOCKET_TIMEOUT)))
        .map_err(|err| ConnectError::Failed(err.to_string()))?;
    let stream = crate::security::outbound::PeerTcp::within(stream, until);
    if !endpoint.tls {
        return Ok(Socket::Plain(stream));
    }
    let name = rustls::pki_types::ServerName::try_from(endpoint.host.clone())
        .map_err(|_| ConnectError::Failed(format!("`{}` is not a valid host name", endpoint.host)))?
        .to_owned();
    let session = rustls::ClientConnection::new(tls_config(), name)
        .map_err(|err| ConnectError::Failed(format!("TLS setup failed: {err}")))?;
    Ok(Socket::Tls(Box::new(rustls::StreamOwned::new(
        session, stream,
    ))))
}

fn request(
    socket: &mut BufReader<Socket>,
    method: &str,
    endpoint: &Endpoint,
    authorization: Option<&str>,
    accept: &str,
    body: Option<&str>,
) -> Result<ResponseHead, ConnectError> {
    if let Socket::Plain(stream) = socket.get_ref() {
        let peer = stream.tcp_stream().peer_addr().map_err(|why| ConnectError::Failed(why.to_string()))?;
        crate::security::outbound::check_credential_peer(false, authorization.is_some(), peer.ip()).map_err(|why| ConnectError::Failed(why.to_string()))?;
    }
    let mut head = format!(
        "{method} {} HTTP/1.1\r\nHost: {}\r\nAccept: {accept}\r\nUser-Agent: resolute/{}\r\n",
        endpoint.path,
        endpoint.host_header(),
        env!("CARGO_PKG_VERSION"),
    );
    if let Some(value) = authorization {
        head.push_str(&format!("Authorization: {value}\r\n"));
    }
    match body {
        Some(body) => head.push_str(&format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )),
        None => head.push_str("\r\n"),
    }
    let out = socket.get_mut();
    out.write_all(head.as_bytes())
        .and_then(|()| out.flush())
        .map_err(|err| ConnectError::Failed(format!("cannot send the request: {err}")))?;
    read_status(socket)
}

#[derive(Debug)]
struct ResponseHead {
    status: u16,
    encodings: Vec<String>,
}

impl ResponseHead {
    fn chunked(&self) -> Result<bool, ConnectError> {
        match self.encodings.as_slice() {
            [] => Ok(false),
            [encoding] if encoding == "chunked" => Ok(true),
            [encoding] if encoding == "identity" => Ok(false),
            _ => Err(ConnectError::Failed("the event stream uses an unsupported Transfer-Encoding".into())),
        }
    }
}

fn read_status(socket: &mut BufReader<Socket>) -> Result<ResponseHead, ConnectError> {
    let mut status_line = String::new();
    bounded_line(socket, &mut status_line, MAX_HEAD_BYTES)
        .map_err(|err| ConnectError::Failed(format!("no response: {err}")))?;
    let code: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .ok_or_else(|| {
            ConnectError::Failed(format!(
                "the server did not answer with HTTP: {}",
                status_line.trim()
            ))
        })?;
    let mut head_left = MAX_HEAD_BYTES;
    let mut encodings = Vec::new();
    loop {
        let mut line = String::new();
        let read = bounded_line(socket, &mut line, head_left)
            .map_err(|err| ConnectError::Failed(format!("truncated response: {err}")))?;
        head_left = head_left.saturating_sub(read as u64);
        if read == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("transfer-encoding") {
                encodings.extend(value.split(',').map(|value| value.trim().to_ascii_lowercase()));
            }
    }
    Ok(ResponseHead { status: code, encodings })
}

const MAX_HEAD_BYTES: u64 = 1024 * 1024;

const QUEUED_EVENTS: usize = 64;

const MAX_EVENT_BYTES: u64 = 16 * 1024 * 1024;

fn bounded_line(socket: &mut impl BufRead, line: &mut String, most: u64) -> std::io::Result<usize> {
    let mut raw = Vec::new();
    let read = socket.by_ref().take(most.max(1)).read_until(b'\n', &mut raw)?;
    if read as u64 >= most.max(1) && !raw.ends_with(b"\n") {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("a line longer than {most} bytes with no end"),
        ));
    }
    line.push_str(&String::from_utf8_lossy(&raw));
    Ok(read)
}

struct ResponseBody<R> {
    inner: R,
    chunked: bool,
    left: u64,
    delimiter: bool,
    finished: bool,
}

impl<R> ResponseBody<R> {
    fn new(inner: R, chunked: bool) -> Self {
        Self { inner, chunked, left: 0, delimiter: false, finished: false }
    }
}

impl<R: BufRead> Read for ResponseBody<R> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        use std::io::{Error, ErrorKind};
        if out.is_empty() || self.finished { return Ok(0); }
        if !self.chunked { return self.inner.read(out); }
        if self.left == 0 {
            if self.delimiter {
                let mut delimiter = [0; 2];
                self.inner.read_exact(&mut delimiter)?;
                if delimiter != *b"\r\n" { return Err(Error::new(ErrorKind::InvalidData, "invalid HTTP chunk delimiter")); }
            }
            let mut line = String::new();
            if bounded_line(&mut self.inner, &mut line, MAX_HEAD_BYTES)? == 0 {
                return Err(Error::new(ErrorKind::UnexpectedEof, "the HTTP chunk header is missing"));
            }
            let size = line.strip_suffix("\r\n").and_then(|line| line.split(';').next()).unwrap_or("").trim();
            if size.is_empty() || !size.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return Err(Error::new(ErrorKind::InvalidData, "invalid HTTP chunk size"));
            }
            self.left = u64::from_str_radix(size, 16).map_err(|_| Error::new(ErrorKind::InvalidData, "HTTP chunk size overflow"))?;
            if self.left == 0 {
                let mut remaining = MAX_HEAD_BYTES;
                loop {
                    let mut trailer = String::new();
                    let read = bounded_line(&mut self.inner, &mut trailer, remaining)?;
                    if read == 0 { return Err(Error::new(ErrorKind::UnexpectedEof, "the HTTP trailers are incomplete")); }
                    remaining = remaining.saturating_sub(read as u64);
                    if trailer == "\r\n" { break; }
                    if remaining == 0 { return Err(Error::new(ErrorKind::InvalidData, "HTTP trailers exceed the byte limit")); }
                }
                self.finished = true;
                return Ok(0);
            }
        }
        let take = self.left.min(out.len() as u64) as usize;
        let read = self.inner.read(&mut out[..take])?;
        if read == 0 { return Err(Error::new(ErrorKind::UnexpectedEof, "the HTTP chunk body is incomplete")); }
        self.left -= read as u64;
        self.delimiter = self.left == 0;
        Ok(read)
    }
}

struct Event {
    name: String,
    data: String,
}

fn next_event(socket: &mut impl BufRead) -> Option<Event> {
    let mut name = String::new();
    let mut data = String::new();
    loop {
        let mut line = String::new();
        if bounded_line(socket, &mut line, MAX_EVENT_BYTES).ok()? == 0 {
            return None;
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            if data.is_empty() && name.is_empty() {
                continue;
            }
            return Some(Event {
                name: if name.is_empty() {
                    "message".to_string()
                } else {
                    name
                },
                data,
            });
        }
        if let Some(rest) = line.strip_prefix("event:") {
            name = rest.trim().to_string();
        } else if let Some(rest) = line.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            if data.len() as u64 + rest.len() as u64 > MAX_EVENT_BYTES {
                return None;
            }
            data.push_str(rest.strip_prefix(' ').unwrap_or(rest));
        }
    }
}

pub struct SsePeer {
    post: Endpoint,
    authorization: Option<String>,
    events: mpsc::Receiver<Incoming>,
    wake: UnixStream,
    stream_fd: RawFd,
}

impl SsePeer {
    pub fn connect(url: &str, authorization: Option<&str>) -> Result<SsePeer, ConnectError> {
        crate::security::outbound::credential_transport_refusal(url, authorization.is_some()).map_err(ConnectError::Failed)?;
        let endpoint = Endpoint::parse(url).map_err(ConnectError::Failed)?;
        let socket = open(&endpoint)?;
        let stream_fd = socket.raw_fd();
        let mut reader = BufReader::new(socket);
        let head = request(
            &mut reader,
            "GET",
            &endpoint,
            authorization,
            "text/event-stream",
            None,
        )?;
        let status = head.status;
        if status == 401 {
            return Err(ConnectError::Unauthorized);
        }
        if status != 200 {
            return Err(ConnectError::Failed(format!(
                "the server answered {status} to the event stream"
            )));
        }

        let mut reader = BufReader::new(ResponseBody::new(reader, head.chunked()?));
        let opening = next_event(&mut reader).ok_or_else(|| {
            ConnectError::Failed(
                "the stream opened and closed without naming where to POST".to_string(),
            )
        })?;
        if opening.name != "endpoint" {
            return Err(ConnectError::Failed(format!(
                "the stream's first event is `{}`, not the `endpoint` event that says where to \
                 POST",
                opening.name
            )));
        }
        let post = endpoint.at(&opening.data);
        reader.get_mut().inner.get_mut().waits_as_long_as_the_stream_lasts().map_err(|err| {
            ConnectError::Failed(format!(
                "the event stream opened and cannot be read for as long as it stays open: {err}"
            ))
        })?;

        let (wake, notify) = UnixStream::pair()
            .map_err(|err| ConnectError::Failed(format!("cannot make a wake pair: {err}")))?;
        let (send, events) = mpsc::sync_channel(QUEUED_EVENTS);
        let mut notify = notify;
        std::thread::Builder::new()
            .name("mcp-sse".to_string())
            .spawn(move || {
                while let Some(event) = next_event(&mut reader) {
                    if event.name != "message" || event.data.trim().is_empty() {
                        continue;
                    }
                    if send.send(Incoming::Message(event.data)).is_err() {
                        return;
                    }
                    if notify.write_all(b"1").is_err() {
                        return;
                    }
                }
                let _ = send.send(Incoming::Ended);
                let _ = notify.write_all(b"1");
            })
            .map_err(|err| ConnectError::Failed(err.to_string()))?;

        Ok(SsePeer {
            post,
            authorization: authorization.map(str::to_string),
            events,
            wake,
            stream_fd,
        })
    }
}

impl Peer for SsePeer {
    fn send(&mut self, message: &str) -> std::io::Result<()> {
        let socket = open(&self.post).map_err(|err| std::io::Error::other(err.to_string()))?;
        let mut reader = BufReader::new(socket);
        let status = request(
            &mut reader,
            "POST",
            &self.post,
            self.authorization.as_deref(),
            "application/json",
            Some(message),
        )
        .map_err(|err| std::io::Error::other(err.to_string()))?.status;
        if !(200..300).contains(&status) {
            return Err(std::io::Error::other(format!(
                "the server answered {status} to a request POSTed to {}",
                self.post.path
            )));
        }
        Ok(())
    }

    fn take(&mut self) -> std::io::Result<Incoming> {
        match self.events.try_recv() {
            Ok(incoming) => {
                let mut byte = [0u8; 1];
                let _ = self.wake.read(&mut byte);
                Ok(incoming)
            }
            Err(mpsc::TryRecvError::Empty) => Ok(Incoming::Idle),
            Err(mpsc::TryRecvError::Disconnected) => Ok(Incoming::Ended),
        }
    }

    fn poll_fd(&self) -> RawFd {
        self.wake.as_raw_fd()
    }

    fn close(&mut self) {
        // SAFETY: `stream_fd` is the event stream's own descriptor, held open by
        // the reader thread for as long as this peer lives.
        unsafe { libc::shutdown(self.stream_fd, libc::SHUT_RDWR) };
        let _ = self.wake.shutdown(std::net::Shutdown::Both);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_url_is_split_into_host_port_tls_and_path() {
        let parsed = Endpoint::parse("https://mcp.example.com/sse").unwrap();
        assert_eq!(parsed.host, "mcp.example.com");
        assert_eq!(parsed.port, 443);
        assert!(parsed.tls);
        assert_eq!(parsed.path, "/sse");

        let plain = Endpoint::parse("http://127.0.0.1:8080/mcp?x=1").unwrap();
        assert_eq!(plain.port, 8080);
        assert!(!plain.tls);
        assert_eq!(plain.path, "/mcp?x=1");

        assert_eq!(Endpoint::parse("http://box.local").unwrap().path, "/");
    }

    #[test]
    fn userinfo_is_not_the_host_and_an_ipv6_literals_colons_are_not_a_port() {
        assert_eq!(
            Endpoint::parse("https://user@host.example/x").unwrap().host,
            "host.example"
        );
        let six = Endpoint::parse("http://[::1]:9000/mcp").unwrap();
        assert_eq!(six.host, "[::1]");
        assert_eq!(six.port, 9000);
        assert_eq!(Endpoint::parse("http://[::1]/mcp").unwrap().port, 80);
    }

    #[test]
    fn an_unknown_scheme_is_refused_rather_than_treated_as_plaintext() {
        let err = Endpoint::parse("ws://host.example/x").unwrap_err();
        assert!(err.contains("http"), "{err}");
        assert!(Endpoint::parse("host.example/x").is_err());
    }

    #[test]
    fn the_host_header_omits_the_schemes_default_port_and_keeps_any_other() {
        assert_eq!(
            Endpoint::parse("https://a.example/x")
                .unwrap()
                .host_header(),
            "a.example"
        );
        assert_eq!(
            Endpoint::parse("https://a.example:8443/x")
                .unwrap()
                .host_header(),
            "a.example:8443"
        );
    }

    fn stream_that_says(then: impl FnOnce(&mut std::net::TcpStream) + Send + 'static) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                head.push(byte[0]);
            }
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n\
                      event: endpoint\ndata: /message?sessionId=1\n\n",
                )
                .unwrap();
            then(&mut stream);
        });
        format!("http://127.0.0.1:{port}/sse")
    }

    fn first_word(peer: &mut SsePeer, within: std::time::Duration) -> Option<Incoming> {
        let deadline = std::time::Instant::now() + within;
        while std::time::Instant::now() < deadline {
            match peer.take().unwrap() {
                Incoming::Idle => std::thread::sleep(std::time::Duration::from_millis(100)),
                said => return Some(said),
            }
        }
        None
    }

    #[test]
    fn an_event_stream_that_stays_quiet_longer_than_the_handshake_may_take_is_not_dropped() {
        let url = stream_that_says(|stream| {
            std::thread::sleep(SOCKET_TIMEOUT + std::time::Duration::from_secs(2));
            let _ = stream.write_all(b"event: message\ndata: {\"late\":true}\n\n");
            std::thread::sleep(std::time::Duration::from_secs(5));
        });
        let mut peer = SsePeer::connect(&url, None).unwrap_or_else(|_| panic!("the stream did not open"));
        match first_word(&mut peer, SOCKET_TIMEOUT + std::time::Duration::from_secs(10)) {
            Some(Incoming::Message(said)) => assert!(said.contains("late"), "{said}"),
            Some(Incoming::Ended) => panic!(
                "the event stream was taken as ended after {}s of quiet, the timeout set for the handshake",
                SOCKET_TIMEOUT.as_secs()
            ),
            other => panic!("nothing arrived: {:?}", other.is_some()),
        }
        peer.close();

        let url = stream_that_says(|stream| {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        });
        let mut control = SsePeer::connect(&url, None).unwrap_or_else(|_| panic!("the control stream did not open"));
        assert!(
            matches!(first_word(&mut control, std::time::Duration::from_secs(10)), Some(Incoming::Ended)),
            "the control failed: a stream the server closed was not taken as ended"
        );
    }

    #[test]
    fn an_event_is_dispatched_on_the_blank_line_and_multiple_data_lines_join() {
        let (mut client, server) = UnixStream::pair().unwrap();
        client
            .write_all(b": a comment\nevent: endpoint\ndata: /message?sessionId=7\n\nevent: message\ndata: {\"a\":\ndata: 1}\n\n")
            .unwrap();
        client.shutdown(std::net::Shutdown::Write).unwrap();
        let mut reader = BufReader::new(Socket::Plain(crate::security::outbound::PeerTcp::within(unsafe {
            use std::os::fd::FromRawFd;
            std::net::TcpStream::from_raw_fd(nix_dup(server.as_raw_fd()))
        }, std::time::Instant::now() + SOCKET_TIMEOUT)));
        let first = next_event(&mut reader).expect("no first event");
        assert_eq!(first.name, "endpoint");
        assert_eq!(first.data, "/message?sessionId=7");
        let second = next_event(&mut reader).expect("no second event");
        assert_eq!(second.name, "message");
        assert_eq!(second.data, "{\"a\":\n1}");
        assert!(next_event(&mut reader).is_none(), "the stream did not end");
        drop(server);
    }

    fn nix_dup(fd: RawFd) -> RawFd {
        // SAFETY: `fd` is a live descriptor owned by the caller for the
        // duration of this call.
        unsafe { libc::dup(fd) }
    }
}

#[cfg(test)]
mod peer_input_bounds {
    use super::*;
    #[test]
    fn a_peer_that_never_names_its_endpoint_cannot_hold_the_handshake() {
        use std::io::{Read,Write};
        let listener=std::net::TcpListener::bind("127.0.0.1:0").unwrap();let address=listener.local_addr().unwrap();
        let stop=std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));let peer_stop=stop.clone();
        let peer=std::thread::spawn(move || {
            let (mut stream,_)=listener.accept().unwrap();stream.set_write_timeout(Some(std::time::Duration::from_secs(2))).unwrap();
            let mut head=Vec::new();while !head.ends_with(b"\r\n\r\n"){let mut byte=[0];stream.read_exact(&mut byte).unwrap();head.push(byte[0]);}
            stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n").unwrap();
            let mut sent=0;while !peer_stop.load(std::sync::atomic::Ordering::SeqCst){if stream.write_all(b":still here\n\n").is_err(){break;}sent+=13;std::thread::sleep(std::time::Duration::from_millis(10));}sent
        });
        let (tx,rx)=std::sync::mpsc::channel();let started=std::time::Instant::now();
        let caller=std::thread::spawn(move || {let result=SsePeer::connect(&format!("http://{address}/"),None).map(|_|());let _=tx.send(result);});
        let answer=rx.recv_timeout(std::time::Duration::from_secs(31));let elapsed=started.elapsed();
        stop.store(true,std::sync::atomic::Ordering::SeqCst);let sent=peer.join().unwrap();caller.join().unwrap();
        eprintln!("peer SSE opening: completed={} bytes_sent={sent} elapsed={elapsed:?}",answer.is_ok());
        assert!(matches!(answer,Ok(Err(_))),"comments without an endpoint event held the initialization past 30 seconds");
    }
}

#[cfg(test)]
mod post_deadline_gate {
    use super::*;
    #[test]
    fn sse_post_status_cannot_outlast_the_absolute_deadline() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = Endpoint::parse(&format!("http://{}/post", listener.local_addr().unwrap())).unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0; 4096];
            let _ = stream.read(&mut buf);


            for byte in b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\n\r\n" {
                std::thread::sleep(std::time::Duration::from_millis(800));
                if stream.write_all(&[*byte]).is_err() { break; }
            }
        });
        let mut reader = BufReader::new(open(&endpoint).unwrap());
        let began = std::time::Instant::now();
        let response = request(&mut reader, "POST", &endpoint, None, "application/json", Some("{}"));
        drop(reader);
        server.join().unwrap();
        eprintln!("SSE POST status elapsed={:?} result={response:?}", began.elapsed());
        assert!(response.is_err(), "a late POST status was accepted");
        assert!(began.elapsed() < std::time::Duration::from_secs(34));
        let control = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = Endpoint::parse(&format!("http://{}/post", control.local_addr().unwrap())).unwrap();
        let server = std::thread::spawn(move || { let (mut stream, _) = control.accept().unwrap(); let mut buf=[0;4096];let _=stream.read(&mut buf);stream.write_all(b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\n\r\n").unwrap(); });
        assert_eq!(request(&mut BufReader::new(open(&endpoint).unwrap()), "POST", &endpoint, None, "application/json", Some("{}" )).unwrap().status, 202);
        server.join().unwrap();
    }

    #[test]
    fn a_server_that_drops_the_syn_cannot_hold_the_connect_past_its_deadline() {
        let (_listener, _filling, address) = crate::security::outbound::a_port_that_drops_every_syn();
        let endpoint = Endpoint { host: "127.0.0.1".into(), port: address.port(), tls: false, path: "/sse".into() };
        let (told, heard) = std::sync::mpsc::channel();
        let started = std::time::Instant::now();
        std::thread::spawn(move || {
            let opened = open_by(&endpoint, std::time::Instant::now() + std::time::Duration::from_millis(600)).map(|_| ()).map_err(|why| why.to_string());
            let _ = told.send((opened, started.elapsed()));
        });
        let answered = heard.recv_timeout(std::time::Duration::from_secs(3));
        eprintln!("sse connect to a port that drops every SYN: {answered:?}");
        let (opened, took) = answered.expect("a server that never answered the SYN held the SSE connect past its deadline");
        assert!(opened.is_err() && took < std::time::Duration::from_millis(1500), "the connect outlived its 600 ms deadline: {opened:?} after {took:?}");
    }
}

#[cfg(test)]
mod response_body_tests {
    use super::*;

    #[test]
    fn chunk_extensions_trailers_and_utf8_splits_are_decoded_as_body_bytes() {
        for (wire, expected) in [
            (b"1;key=value\r\na\r\n2\r\nbc\r\n0\r\nX-End: yes\r\n\r\n".as_slice(), b"abc".as_slice()),
            (b"1\r\n\xc3\r\n1\r\n\xa9\r\n0\r\n\r\n".as_slice(), "é".as_bytes()),
        ] {
            let mut reader = ResponseBody::new(std::io::Cursor::new(wire), true);
            let mut body = Vec::new();
            reader.read_to_end(&mut body).unwrap();
            assert_eq!(body, expected);
        }
    }

    #[test]
    fn malformed_and_incomplete_http_chunks_are_refused() {
        for wire in [
            b"Z\r\n".as_slice(),
            b"10000000000000000\r\n".as_slice(),
            b"1\r\naXX0\r\n\r\n".as_slice(),
            b"2\r\na".as_slice(),
            b"0\r\n".as_slice(),
        ] {
            let mut reader = ResponseBody::new(std::io::Cursor::new(wire), true);
            assert!(reader.read_to_end(&mut Vec::new()).is_err(), "invalid wire was accepted: {wire:?}");
        }
    }
}
