use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use super::admission::MANUAL;

pub(super) fn configuration(certificate: &Path, identity: &Path) -> Result<Arc<rustls::ServerConfig>, String> {
    fn encryption_file_bytes(path: &Path, private: bool) -> Result<Vec<u8>, String> {
        let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)
            .map_err(|why| format!("The MCP encryption file {} cannot be read: {why}. {MANUAL}", path.display()))?;
        let metadata = file.metadata().map_err(|why| format!("The MCP encryption file cannot be inspected: {why}. {MANUAL}"))?;
        // SAFETY: geteuid reads the current account without accessing borrowed storage.
        let owner = unsafe { libc::geteuid() };
        if !metadata.is_file() || private && (metadata.uid() != owner || metadata.mode() & 0o077 != 0) {
            return Err(format!("The MCP encryption identity must be a regular file owned by the daemon account with mode 0600; the certificate must be a regular file. {MANUAL}"));
        }
        let mut bytes = Vec::new();
        file.take(1024 * 1024 + 1).read_to_end(&mut bytes).map_err(|why| format!("The MCP encryption file cannot be read: {why}. {MANUAL}"))?;
        if bytes.len() > 1024 * 1024 { return Err(format!("The MCP encryption file exceeds 1 MiB. {MANUAL}")); }
        Ok(bytes)
    }
    let certificate = rustls_pki_types::CertificateDer::from(encryption_file_bytes(certificate, false)?);
    let key = rustls_pki_types::PrivateKeyDer::try_from(encryption_file_bytes(identity, true)?)
        .map_err(|why| format!("The MCP encryption identity is not a DER private key: {why}. {MANUAL}"))?;
    let config = rustls::ServerConfig::builder_with_provider(rustls::crypto::ring::default_provider().into())
        .with_safe_default_protocol_versions().map_err(|why| format!("The MCP encryption protocol cannot be configured: {why}. {MANUAL}"))?
        .with_no_client_auth().with_single_cert(vec![certificate], key)
        .map_err(|why| format!("The MCP encryption certificate and identity do not form a usable pair: {why}. {MANUAL}"))?;
    Ok(Arc::new(config))
}

pub(super) struct Wire {
    stream: TcpStream,
    tls: Option<Arc<Mutex<rustls::ServerConnection>>>,
    until: Option<Instant>,
    each_write: Option<Duration>,
}

impl Wire {
    pub(super) fn accept(stream: TcpStream, until: Instant, config: Option<Arc<rustls::ServerConfig>>, allow_plain: bool) -> Result<Self, String> {
        let mut wire = Self { each_write: stream.write_timeout().ok().flatten(), stream, tls: None, until: Some(until) };
        wire.read_deadline().map_err(|why| format!("The MCP transport setup expired: {why}. {MANUAL}"))?;
        let mut first = [0u8; 1];
        let read = wire.stream.peek(&mut first).map_err(|why| format!("The MCP transport setup did not start: {why}. {MANUAL}"))?;
        if read == 0 { return Err(format!("The MCP peer closed before its transport setup. {MANUAL}")); }
        if first[0] != 22 {
            if allow_plain { return Ok(wire); }
            let message = format!("Plain MCP connections are switched off. The owner must configure encryption or deliberately confirm the plain-connection warning. {MANUAL}");
            if wire.stream.set_write_timeout(Some(Duration::from_secs(2))).is_ok() {
                let response = format!("HTTP/1.1 403 Forbidden\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{message}", message.len());
                let _ = wire.stream.write_all(response.as_bytes());
            }
            return Err(message);
        }
        let config = config.ok_or_else(|| format!("This MCP listener has no encryption certificate and identity. {MANUAL}"))?;
        let mut tls = rustls::ServerConnection::new(config).map_err(|why| format!("The MCP encrypted connection could not start: {why}. {MANUAL}"))?;
        tls.set_buffer_limit(Some(1024 * 1024));
        while tls.is_handshaking() {
            tls.complete_io(&mut wire).map_err(|why| format!("The MCP encryption handshake failed: {why}. {MANUAL}"))?;
        }
        wire.tls = Some(Arc::new(Mutex::new(tls)));
        Ok(wire)
    }
    pub(super) fn channel_binding(&self) -> Result<Option<String>, String> {
        self.tls.as_ref().map(|tls| {
            tls.lock().unwrap_or_else(|why| why.into_inner()).export_keying_material([0u8; 32], b"EXPORTER-Resolute-MCP-device-proof", None)
                .map(|bytes| bytes.iter().map(|byte| format!("{byte:02x}")).collect())
                .map_err(|why| format!("The MCP TLS session cannot supply its device-proof binding: {why}. Reconnect after repairing the encryption configuration. {MANUAL}"))
        }).transpose()
    }
    pub(super) fn encrypted(&self) -> bool { self.tls.is_some() }
    pub(super) fn peer_addr(&self) -> io::Result<SocketAddr> { self.stream.peer_addr() }
    pub(super) fn tcp_stream(&self) -> &TcpStream { &self.stream }
    pub(super) fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> { self.stream.set_read_timeout(timeout) }
    pub(super) fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> { self.stream.set_write_timeout(timeout) }
    pub(super) fn shutdown(&self, how: Shutdown) -> io::Result<()> { self.stream.shutdown(how) }
    pub(super) fn release_peer_deadline(&mut self) -> io::Result<()> {
        self.until = None;
        self.stream.set_read_timeout(None)?;
        self.stream.set_write_timeout(self.each_write)
    }
    pub(super) fn try_clone(&self) -> io::Result<Self> {
        Ok(Self { stream: self.stream.try_clone()?, tls: self.tls.clone(), until: self.until, each_write: self.each_write })
    }
    fn setup_time_left(&self) -> io::Result<Option<Duration>> {
        self.until.map(|until| until.checked_duration_since(Instant::now()).filter(|left| !left.is_zero())
            .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, format!("The MCP transport setup deadline expired. {MANUAL}")))).transpose()
    }
    fn read_deadline(&self) -> io::Result<()> {
        if let Some(left) = self.setup_time_left()? { self.stream.set_read_timeout(Some(left))?; }
        Ok(())
    }
    fn write_deadline(&self) -> io::Result<()> {
        if let Some(left) = self.setup_time_left()? { self.stream.set_write_timeout(Some(left))?; }
        Ok(())
    }
}

impl Read for Wire {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if bytes.is_empty() { return Ok(0); }
        let Some(tls) = &self.tls else { self.read_deadline()?; return self.stream.read(bytes); };
        loop {
            {
                let mut tls = tls.lock().unwrap_or_else(|why| why.into_inner());
                match tls.reader().read(bytes) {
                    Err(why) if why.kind() == io::ErrorKind::WouldBlock => {},
                    other => return other,
                }
            }
            self.read_deadline()?;
            let mut peek = [0u8; 1];
            if self.stream.peek(&mut peek)? == 0 { return Err(io::Error::new(io::ErrorKind::UnexpectedEof, format!("The MCP encrypted peer ended without closing its encrypted session. {MANUAL}"))); }
            let mut tls = tls.lock().unwrap_or_else(|why| why.into_inner());
            tls.read_tls(&mut self.stream)?;
            tls.process_new_packets().map_err(|why| io::Error::new(io::ErrorKind::InvalidData, format!("The MCP encrypted peer sent an invalid record: {why}. {MANUAL}")))?;
            while tls.wants_write() { self.write_deadline()?; tls.write_tls(&mut self.stream)?; }
        }
    }
}

impl Write for Wire {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.write_deadline()?;
        let Some(tls) = &self.tls else { return self.stream.write(bytes); };
        let mut tls = tls.lock().unwrap_or_else(|why| why.into_inner());
        let written = tls.writer().write(bytes)?;
        while tls.wants_write() { self.write_deadline()?; tls.write_tls(&mut self.stream)?; }
        Ok(written)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.write_deadline()?;
        if let Some(tls) = &self.tls {
            let mut tls = tls.lock().unwrap_or_else(|why| why.into_inner());
            while tls.wants_write() { self.write_deadline()?; tls.write_tls(&mut self.stream)?; }
        }
        self.stream.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::{Wire, configuration};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Identity(PathBuf);

impl Identity {
    fn new() -> Self {
        let root = crate::storage::scratch::root().join(format!("mcp-encryption-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        for args in [
            vec!["req", "-x509", "-newkey", "ed25519", "-noenc", "-keyout", "identity.pem", "-out", "certificate.pem", "-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost", "-addext", "basicConstraints=critical,CA:FALSE", "-addext", "extendedKeyUsage=serverAuth", "-days", "1"],
            vec!["x509", "-in", "certificate.pem", "-outform", "DER", "-out", "certificate.der"],
            vec!["pkcs8", "-topk8", "-nocrypt", "-in", "identity.pem", "-outform", "DER", "-out", "identity.der"],
        ] {
            let output = Command::new("openssl").args(args).current_dir(&root).stdin(Stdio::null()).output().unwrap();
            assert!(output.status.success(), "certificate fixture failed: {}", String::from_utf8_lossy(&output.stderr));
        }
        std::fs::set_permissions(root.join("identity.der"), std::fs::Permissions::from_mode(0o600)).unwrap();
        Self(root)
    }
    fn server(&self) -> Arc<rustls::ServerConfig> {
        configuration(&self.0.join("certificate.der"), &self.0.join("identity.der")).unwrap()
    }
    fn client(&self, port: u16) -> rustls::StreamOwned<rustls::ClientConnection, TcpStream> {
        let mut roots = rustls::RootCertStore::empty();
        roots.add(rustls_pki_types::CertificateDer::from(std::fs::read(self.0.join("certificate.der")).unwrap())).unwrap();
        let config = rustls::ClientConfig::builder_with_provider(rustls::crypto::ring::default_provider().into()).with_safe_default_protocol_versions().unwrap().with_root_certificates(roots).with_no_client_auth();
        let connection = rustls::ClientConnection::new(Arc::new(config), rustls_pki_types::ServerName::try_from("localhost").unwrap()).unwrap();
        let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        stream.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
        rustls::StreamOwned::new(connection, stream)
    }
}

impl Drop for Identity {
    fn drop(&mut self) { std::fs::remove_dir_all(&self.0).unwrap(); }
}

#[test]
fn an_encrypted_connection_and_its_cloned_writer_keep_the_same_cipher_state() {
    let identity = Identity::new();
    let config = identity.server();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut stream = Wire::accept(stream, Instant::now() + Duration::from_secs(5), Some(config), false).unwrap();
        assert!(stream.encrypted());
        stream.release_peer_deadline().unwrap();
        let mut bytes = [0u8; 5];
        stream.read_exact(&mut bytes).unwrap();
        assert_eq!(&bytes, b"hello");
        let mut writer = stream.try_clone().unwrap();
        writer.write_all(b"world").unwrap();
        writer.flush().unwrap();
    });
    let mut client = identity.client(port);
    client.write_all(b"hello").unwrap();
    client.flush().unwrap();
    let mut answer = [0u8; 5];
    client.read_exact(&mut answer).unwrap();
    assert_eq!(&answer, b"world");
    server.join().unwrap();
}

#[test]
fn an_idle_encrypted_reader_cannot_hold_the_writer_behind_its_read_timeout() {
    let identity = Identity::new();
    let config = identity.server();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut stream = Wire::accept(stream, Instant::now() + Duration::from_secs(5), Some(config), false).unwrap();
        stream.release_peer_deadline().unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
        let mut writer = stream.try_clone().unwrap();
        let writing = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            writer.write_all(b"ready").unwrap();
            writer.flush().unwrap();
        });
        let mut answer = [0u8; 1];
        stream.read_exact(&mut answer).unwrap();
        assert_eq!(&answer, b"q");
        writing.join().unwrap();
    });
    let mut client = identity.client(port);
    client.conn.complete_io(&mut client.sock).unwrap();
    let mut bytes = [0u8; 5];
    client.read_exact(&mut bytes).unwrap();
    assert_eq!(&bytes, b"ready");
    client.write_all(b"q").unwrap();
    client.flush().unwrap();
    server.join().unwrap();
}

#[test]
fn a_plain_connection_needs_explicit_transport_consent() {
    for consent in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            Wire::accept(stream, Instant::now() + Duration::from_secs(3), None, consent)
        });
        let mut client = TcpStream::connect(("127.0.0.1", port)).unwrap();
        client.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
        let accepted = server.join().unwrap();
        assert_eq!(accepted.is_ok(), consent);
        if let Ok(accepted) = accepted { assert!(!accepted.encrypted()); }
    }
}

#[test]
fn an_encryption_identity_readable_by_another_account_is_refused() {
    let identity = Identity::new();
    std::fs::set_permissions(identity.0.join("identity.der"), std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(configuration(&identity.0.join("certificate.der"), &identity.0.join("identity.der")).is_err());
}

#[test]
fn trickled_encryption_records_cannot_renew_the_setup_deadline() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let identity = Identity::new();
    let config = identity.server();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (accepted, _) = listener.accept().unwrap();
    client.write_all(&[22, 3, 3, 0, 100]).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let done = Arc::clone(&stop);
    let trickle = std::thread::spawn(move || {
        for _ in 0..100 {
            if done.load(Ordering::SeqCst) || client.write_all(&[0]).is_err() { break; }
            std::thread::sleep(Duration::from_millis(50));
        }
    });
    let started = Instant::now();
    let result = Wire::accept(accepted, started + Duration::from_millis(600), Some(config), false);
    let held = started.elapsed();
    stop.store(true, Ordering::SeqCst);
    trickle.join().unwrap();
    assert!(result.is_err());
    assert!(held >= Duration::from_millis(400), "the fixture did not reach the setup deadline: {held:?}");
    assert!(held < Duration::from_millis(1500), "a trickled encryption record renewed the deadline: {held:?}");
}

}
