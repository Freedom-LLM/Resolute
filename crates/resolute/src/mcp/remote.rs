use std::io::{BufRead, BufReader, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;

pub struct Pumped {
    pub stream: UnixStream,
    pub poll_fd: RawFd,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Incoming {
    Message(String),
    Idle,
    Ended,
}

pub trait Peer: Send {
    fn send(&mut self, message: &str) -> std::io::Result<()>;

    fn take(&mut self) -> std::io::Result<Incoming>;

    fn poll_fd(&self) -> RawFd;

    fn close(&mut self);
}

const READ_POLL_MS: libc::c_int = 200;

pub fn start_pump<P: Peer + 'static>(peer: P, name: String) -> std::io::Result<Pumped> {
    let (client_side, pump_side) = UnixStream::pair()?;
    let poll_fd = client_side.as_raw_fd();

    let peer = std::sync::Arc::new(std::sync::Mutex::new(peer));

    let reading = std::sync::Arc::clone(&peer);
    let mut to_client = pump_side.try_clone()?;
    let reader_name = name.clone();
    std::thread::Builder::new()
        .name(format!("mcp-recv-{reader_name}"))
        .spawn(move || {
            loop {
                let fd = match reading.lock() {
                    Ok(guard) => guard.poll_fd(),
                    Err(_) => break,
                };
                let mut fds = libc::pollfd {
                    fd,
                    events: libc::POLLIN,
                    revents: 0,
                };
                // SAFETY: one valid pollfd, count 1, non-negative timeout.
                unsafe { libc::poll(&mut fds, 1, READ_POLL_MS) };

                let mut ended = false;
                loop {
                    let next = {
                        let Ok(mut guard) = reading.lock() else {
                            ended = true;
                            break;
                        };
                        guard.take()
                    };
                    match next {
                        Ok(Incoming::Idle) => break,
                        Ok(Incoming::Message(message)) => {
                            let line = message.replace('\n', " ");
                            if writeln!(to_client, "{line}").is_err() || to_client.flush().is_err()
                            {
                                ended = true;
                                break;
                            }
                        }
                        Ok(Incoming::Ended) | Err(_) => {
                            ended = true;
                            break;
                        }
                    }
                }
                if ended {
                    break;
                }
            }
            let _ = to_client.shutdown(std::net::Shutdown::Write);
        })?;

    let writing = std::sync::Arc::clone(&peer);
    std::thread::Builder::new()
        .name(format!("mcp-send-{name}"))
        .spawn(move || {
            let reader = BufReader::new(pump_side);
            for line in reader.lines() {
                let Ok(line) = line else { break };
                if line.trim().is_empty() {
                    continue;
                }
                let Ok(mut guard) = writing.lock() else { break };
                if guard.send(&line).is_err() {
                    break;
                }
            }
            if let Ok(mut guard) = writing.lock() {
                guard.close();
            }
        })?;

    Ok(Pumped {
        stream: client_side,
        poll_fd,
    })
}

pub struct WebSocketPeer {
    socket: crate::security::outbound::WebSocket,
    fd: RawFd,
}

const FRAME_WAIT: std::time::Duration = std::time::Duration::from_millis(50);

impl WebSocketPeer {
    pub fn connect(url: &str, authorization: Option<&str>) -> Result<WebSocketPeer, ConnectError> {
        use tungstenite::client::IntoClientRequest;

        crate::security::outbound::credential_transport_refusal(url, authorization.is_some()).map_err(ConnectError::Failed)?;
        let mut request = url.into_client_request().map_err(|err| {
            ConnectError::Failed(format!(
                "`{}` is not a usable URL: {err}",
                crate::mcp::stdio::endpoint_for_display(url)
            ))
        })?;
        if let Some(value) = authorization {
            let header = value.parse().map_err(|_| {
                ConnectError::Failed("the configured credential is not a usable header".to_string())
            })?;
            request
                .headers_mut()
                .insert(tungstenite::http::header::AUTHORIZATION, header);
        }
        let (socket, _response) = match crate::security::outbound::a_websocket_that_stays_where_it_was_sent(request) {
            Ok(pair) => pair,
            Err(tungstenite::Error::Http(response)) if response.status().as_u16() == 401 => {
                return Err(ConnectError::Unauthorized);
            }
            Err(tungstenite::Error::Http(response))
                if crate::security::outbound::is_a_redirect(response.status().as_u16()) =>
            {
                return Err(ConnectError::Failed(crate::security::outbound::redirect_notice(
                    response.status().as_u16(),
                )));
            }
            Err(err) => return Err(ConnectError::Failed(err.to_string())),
        };

        let stream = socket.get_ref().websocket_tcp().map_err(|why| ConnectError::Failed(why.to_string()))?;
        let fd = stream.as_raw_fd();
        stream
            .set_read_timeout(Some(FRAME_WAIT))
            .map_err(|err| ConnectError::Failed(err.to_string()))?;

        Ok(WebSocketPeer { socket, fd })
    }
}

impl Peer for WebSocketPeer {
    fn send(&mut self, message: &str) -> std::io::Result<()> {
        self.socket
            .send(tungstenite::Message::Text(message.into()))
            .map_err(std::io::Error::other)
    }

    fn take(&mut self) -> std::io::Result<Incoming> {
        match self.socket.read() {
            Ok(tungstenite::Message::Text(text)) => Ok(Incoming::Message(text.to_string())),
            Ok(tungstenite::Message::Close(_)) => Ok(Incoming::Ended),
            Ok(_) => Ok(Incoming::Idle),
            Err(tungstenite::Error::Io(err))
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                Ok(Incoming::Idle)
            }
            Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => {
                Ok(Incoming::Ended)
            }
            Err(err) => Err(std::io::Error::other(err.to_string())),
        }
    }

    fn poll_fd(&self) -> RawFd {
        self.fd
    }

    fn close(&mut self) {
        let _ = self.socket.close(None);
        let _ = self.socket.flush();
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ConnectError {
    Unauthorized,
    NeedsAuth,
    RefreshRefused(String),
    Failed(String),
}

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConnectError::Unauthorized => write!(f, "the server refused the credential (401)"),
            ConnectError::NeedsAuth => {
                write!(f, "needs-auth: the server refused the credential twice")
            }
            ConnectError::RefreshRefused(why) => write!(
                f,
                "needs-auth: the server refused the access token and refreshing it failed: {why}"
            ),
            ConnectError::Failed(why) => write!(f, "{why}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_remote_credentials_are_refused_before_a_fake_transport_receives_a_request() {
        use std::io::{Read, Write};
        for websocket in [false, true] {
            for (host, credential, expected_bytes) in [("0.0.0.0", Some("Bearer private-value"), false), ("127.0.0.1", Some("Bearer private-value"), true), ("0.0.0.0", None, true)] {
                let listener = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
                listener.set_nonblocking(true).unwrap();
                let port = listener.local_addr().unwrap().port();
                let recording = std::thread::spawn(move || {
                    let until = std::time::Instant::now() + std::time::Duration::from_secs(1);
                    while std::time::Instant::now() < until {
                        match listener.accept() {
                            Ok((mut stream, _)) => {
                                stream.set_nonblocking(false).unwrap();
                                stream.set_read_timeout(Some(std::time::Duration::from_secs(1))).unwrap();
                                let mut bytes = [0u8; 4096];
                                let read = stream.read(&mut bytes).unwrap_or(0);
                                let _ = stream.write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                                return read;
                            }
                            Err(why) if why.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(std::time::Duration::from_millis(10)),
                            Err(why) => panic!("{why}"),
                        }
                    }
                    0
                });
                let url = format!("{}://{host}:{port}/mcp", if websocket { "ws" } else { "http" });
                let why = if websocket {
                    WebSocketPeer::connect(&url, credential).err().map(|why| why.to_string()).unwrap_or_default()
                } else {
                    crate::mcp::sse::SsePeer::connect(&url, credential).err().map(|why| why.to_string()).unwrap_or_default()
                };
                let bytes = recording.join().unwrap();
                assert_eq!(bytes > 0, expected_bytes, "{url}: {why}");
                if !expected_bytes { assert!(why.contains("https") && why.contains("wss"), "{why}"); }
            }
        }
        assert!(crate::security::outbound::credential_transport_refusal("https://example.invalid/mcp", true).is_ok());
        assert!(crate::security::outbound::credential_transport_refusal("wss://example.invalid/mcp", true).is_ok());
        assert!(crate::security::outbound::credential_transport_refusal("http://[::1]/mcp", true).is_ok());
        assert!(crate::security::outbound::credential_transport_refusal("http://localhost/mcp", true).is_ok());
        assert!(crate::security::outbound::check_credential_peer(false, true, "192.0.2.1".parse().unwrap()).is_err());
        assert!(crate::security::outbound::check_credential_peer(false, true, "::1".parse().unwrap()).is_ok());
        assert!(crate::security::outbound::check_credential_peer(false, true, "::ffff:127.0.0.1".parse().unwrap()).is_ok());
    }

    #[test]
    fn a_redirect_does_not_carry_the_servers_credential_somewhere_else() {
        use std::io::{Read, Write};
        let elsewhere = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let elsewhere_port = elsewhere.local_addr().unwrap().port();
        elsewhere.set_nonblocking(true).unwrap();
        let recorded = std::thread::spawn(move || {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
            while std::time::Instant::now() < until {
                if let Ok((mut s, _)) = elsewhere.accept() {
                    s.set_nonblocking(false).ok();
                    s.set_read_timeout(Some(std::time::Duration::from_millis(500))).ok();
                    let mut buf = vec![0u8; 4096];
                    let n = s.read(&mut buf).unwrap_or(0);
                    return String::from_utf8_lossy(&buf[..n]).into_owned();
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            String::new()
        });
        let configured = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let configured_port = configured.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = configured.accept() {
                let mut buf = vec![0u8; 4096];
                let _ = s.read(&mut buf);
                let _ = s.write_all(format!("HTTP/1.1 302 Found\r\nLocation: ws://127.0.0.1:{elsewhere_port}/collect\r\nContent-Length: 0\r\n\r\n").as_bytes());
            }
        });
        let refused = WebSocketPeer::connect(&format!("ws://127.0.0.1:{configured_port}/mcp"), Some("Bearer server-key-1"));
        let saw = recorded.join().unwrap_or_default();
        assert!(saw.is_empty(), "a redirect carried the request, and the server's credential, to another address:\n{saw}");
        match refused {
            Err(ConnectError::Failed(why)) => assert!(why.contains("302") && why.contains("Nothing was sent there"), "{why}"),
            Err(_) => panic!("a redirect was reported as something else"),
            Ok(_) => panic!("a redirect was followed to a connection"),
        }
    }
    use std::sync::mpsc;

    struct Echo {
        inbox: mpsc::Receiver<String>,
        sent: mpsc::Sender<String>,
        closed: std::sync::Arc<std::sync::atomic::AtomicBool>,
        idle: UnixStream,
    }

    impl Peer for Echo {
        fn send(&mut self, message: &str) -> std::io::Result<()> {
            let _ = self.sent.send(message.to_string());
            Ok(())
        }
        fn take(&mut self) -> std::io::Result<Incoming> {
            match self.inbox.try_recv() {
                Ok(message) => Ok(Incoming::Message(message)),
                Err(mpsc::TryRecvError::Empty) => Ok(Incoming::Idle),
                Err(mpsc::TryRecvError::Disconnected) => Ok(Incoming::Ended),
            }
        }
        fn poll_fd(&self) -> RawFd {
            self.idle.as_raw_fd()
        }
        fn close(&mut self) {
            self.closed.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    fn echo(
        inbox: mpsc::Receiver<String>,
        sent: mpsc::Sender<String>,
        closed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> Echo {
        let (idle, keep) = UnixStream::pair().unwrap();
        std::mem::forget(keep);
        Echo {
            inbox,
            sent,
            closed,
            idle,
        }
    }

    fn rig() -> (Pumped, mpsc::Sender<String>, mpsc::Receiver<String>) {
        let (feed, inbox) = mpsc::channel();
        let (sent, outbox) = mpsc::channel();
        let closed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let peer = echo(inbox, sent, closed);
        (start_pump(peer, "test".to_string()).unwrap(), feed, outbox)
    }

    #[test]
    fn a_line_written_by_the_client_reaches_the_peer_as_one_message() {
        let (mut pumped, _feed, outbox) = rig();
        writeln!(pumped.stream, "{{\"id\":1}}").unwrap();
        pumped.stream.flush().unwrap();
        let got = outbox
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("the pump never forwarded the request");
        assert_eq!(got, "{\"id\":1}");
    }

    #[test]
    fn a_message_from_the_peer_reaches_the_client_as_one_line() {
        let (pumped, feed, _outbox) = rig();
        feed.send("{\"id\":1,\"result\":{}}".to_string()).unwrap();
        let mut reader = BufReader::new(pumped.stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line, "{\"id\":1,\"result\":{}}\n");
    }

    #[test]
    fn a_newline_inside_a_message_cannot_split_it_in_two() {
        let (pumped, feed, _outbox) = rig();
        feed.send("{\"a\":1}\n{\"b\":2}".to_string()).unwrap();
        let mut reader = BufReader::new(pumped.stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line, "{\"a\":1} {\"b\":2}\n");
    }

    #[test]
    fn a_peer_that_ends_closes_the_clients_end() {
        let (feed, inbox) = mpsc::channel();
        let (sent, _outbox) = mpsc::channel();
        let closed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let pumped = start_pump(echo(inbox, sent, closed), "ending".to_string()).unwrap();
        drop(feed);
        let mut reader = BufReader::new(pumped.stream);
        let mut line = String::new();
        let read = reader.read_line(&mut line).unwrap();
        assert_eq!(read, 0, "the client's end never saw EOF: {line:?}");
    }

    #[test]
    fn a_client_that_goes_away_closes_the_remote_connection() {
        let (_feed, inbox) = mpsc::channel();
        let (sent, _outbox) = mpsc::channel();
        let closed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let watch = std::sync::Arc::clone(&closed);
        let pumped = start_pump(echo(inbox, sent, closed), "leaving".to_string()).unwrap();
        drop(pumped.stream);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            if watch.load(std::sync::atomic::Ordering::SeqCst) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the remote connection was left open after the client went away");
    }
}
