use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpStream};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

pub const CERTIFICATE_FILE: &str = "dashboard-certificate.der";
pub const KEY_FILE: &str = "dashboard-key.der";
pub const VALID_FOR_YEARS: i16 = 10;
pub const MODES: &[&str] = &["auto", "on", "off"];
const MOST_FILE_BYTES: u64 = 64 * 1024;
const MANUAL: &str = "The manual explains this under \"The dashboard over HTTPS\".";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Auto,
    On,
    Off,
}

impl Mode {
    pub fn from_setting(said: &str) -> Option<Mode> {
        match said.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Mode::Auto),
            "on" => Some(Mode::On),
            "off" => Some(Mode::Off),
            _ => None,
        }
    }
}

pub fn speaks_tls(bind: &str, mode: Mode, plain_http_on_the_network: bool) -> Result<bool, String> {
    let on_the_network = !super::dashboard::bind_is_loopback(bind);
    match mode {
        Mode::On => Ok(true),
        Mode::Auto => Ok(on_the_network),
        Mode::Off if !on_the_network || plain_http_on_the_network => Ok(false),
        Mode::Off => Err(format!(
            "refusing to serve the dashboard: `dashboard.tls = \"off\"` with `dashboard.bind = \"{bind}\"` \
             would carry the launch link, the user password and every API key across that \
             network in clear text. The owner fixes this in the configuration: remove `dashboard.tls` \
             (or set it to \"auto\") to serve HTTPS, or, to accept plain HTTP on the network, also set \
             `dashboard.plain_http_on_the_network = true`, then run `resolute daemon restart`. {MANUAL}"
        )),
    }
}

pub fn plain_on_the_network_notice(bind: &str) -> String {
    format!(
        "the dashboard is bound to {bind} and serves plain HTTP there, because \
         `dashboard.tls = \"off\"` and `dashboard.plain_http_on_the_network = true` say to. The \
         launch link, the user password and every API key typed on the page cross that \
         network in clear text. Remove both settings and run `resolute daemon restart` to serve \
         HTTPS instead."
    )
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Names {
    pub addresses: Vec<IpAddr>,
    pub dns: Vec<String>,
    pub kept_when_carried: Vec<IpAddr>,
}

impl Names {
    pub fn for_listener(bind: &str, served_as: &str, detected: &[IpAddr], hostname: Option<&str>) -> Names {
        let mut names = Names {
            addresses: vec![IpAddr::V4(Ipv4Addr::LOCALHOST), IpAddr::V6(Ipv6Addr::LOCALHOST)],
            dns: vec!["localhost".to_string()],
            kept_when_carried: Vec::new(),
        };
        let said = std::iter::once(bind.trim()).chain(served_as.split(',').map(str::trim)).filter(|held| !held.is_empty());
        for held in said {
            match held.trim_start_matches('[').trim_end_matches(']').parse::<IpAddr>() {
                Ok(ip) if ip.is_unspecified() => {}
                Ok(ip) => names.add_address(ip),
                Err(_) => names.add_dns(held),
            }
        }
        for ip in detected {
            names.add_address(*ip);
        }
        if let Some(hostname) = hostname.map(str::trim).filter(|name| !name.is_empty() && !name.eq_ignore_ascii_case("localhost")) {
            names.add_dns(hostname);
            names.add_dns(&format!("{}.local", hostname.trim_end_matches('.')));
        }
        names
    }

    pub fn keeping(mut self, held: &[IpAddr]) -> Names {
        self.kept_when_carried = held.iter().copied().filter(|ip| !ip.is_unspecified()).collect();
        self
    }

    fn with_what_still_holds(&self, certificate: Option<&[u8]>) -> Names {
        let mut names = self.clone();
        let Some(certificate) = certificate else { return names };
        let der = rustls_pki_types::CertificateDer::from(certificate);
        let Ok(parsed) = webpki::EndEntityCert::try_from(&der) else { return names };
        for ip in &self.kept_when_carried {
            let carried = rustls_pki_types::ServerName::try_from(ip.to_string().as_str())
                .is_ok_and(|named| parsed.verify_is_valid_for_subject_name(&named).is_ok());
            if carried {
                names.add_address(*ip);
            }
        }
        names
    }

    fn add_address(&mut self, ip: IpAddr) {
        if !ip.is_unspecified() && !self.addresses.contains(&ip) {
            self.addresses.push(ip);
        }
    }

    fn add_dns(&mut self, name: &str) {
        let name = name.trim().trim_end_matches('.').to_ascii_lowercase();
        if rustls_pki_types::DnsName::try_from(name.as_str()).is_ok() && !self.dns.contains(&name) {
            self.dns.push(name);
        }
    }

    fn every_one(&self) -> Vec<String> {
        self.dns.iter().cloned().chain(self.addresses.iter().map(IpAddr::to_string)).collect()
    }

    fn missing_from(&self, certificate: &webpki::EndEntityCert<'_>) -> Vec<String> {
        self.every_one()
            .into_iter()
            .filter(|name| match rustls_pki_types::ServerName::try_from(name.as_str()) {
                Ok(named) => certificate.verify_is_valid_for_subject_name(&named).is_err(),
                Err(_) => false,
            })
            .collect()
    }
}

pub struct Identity {
    pub certificate: Vec<u8>,
    key: Vec<u8>,
    pub fingerprint: String,
    pub reissued: Option<String>,
}

impl Identity {
    pub fn server_config(&self) -> Result<Arc<rustls::ServerConfig>, String> {
        let certificate = rustls_pki_types::CertificateDer::from(self.certificate.clone());
        let key = rustls_pki_types::PrivateKeyDer::try_from(self.key.clone())
            .map_err(|why| format!("the dashboard's private key is not a DER private key: {why}"))?;
        let config = rustls::ServerConfig::builder_with_provider(rustls::crypto::ring::default_provider().into())
            .with_safe_default_protocol_versions()
            .map_err(|why| format!("the dashboard's TLS protocol versions could not be set: {why}"))?
            .with_no_client_auth()
            .with_single_cert(vec![certificate], key)
            .map_err(|why| format!("the dashboard's certificate and private key do not form a pair: {why}"))?;
        Ok(Arc::new(config))
    }
}

pub fn sha256_fingerprint(certificate: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, certificate)
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

pub fn certificate_path(home: &Path) -> PathBuf {
    home.join(CERTIFICATE_FILE)
}

pub fn key_path(home: &Path) -> PathBuf {
    home.join(KEY_FILE)
}

pub(crate) fn read_bounded(path: &Path, private: bool) -> Result<Option<Vec<u8>>, String> {
    let file = match std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path) {
        Ok(file) => file,
        Err(why) if why.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(why) => return Err(format!("{} cannot be opened: {why}", path.display())),
    };
    let metadata = file.metadata().map_err(|why| format!("{} cannot be inspected: {why}", path.display()))?;
    if !metadata.is_file() {
        return Err(format!("{} is not a regular file", path.display()));
    }
    // SAFETY: geteuid reads the calling process's effective user id and touches no memory.
    let owner = unsafe { libc::geteuid() };
    if private && (metadata.uid() != owner || metadata.mode() & 0o077 != 0) {
        return Err(format!(
            "{} must be owned by the account the daemon runs as and have mode 0600; it has mode {:04o}",
            path.display(),
            metadata.mode() & 0o7777
        ));
    }
    let mut bytes = Vec::new();
    file.take(MOST_FILE_BYTES + 1).read_to_end(&mut bytes).map_err(|why| format!("{} cannot be read: {why}", path.display()))?;
    if bytes.len() as u64 > MOST_FILE_BYTES {
        return Err(format!("{} is larger than a certificate or key can be", path.display()));
    }
    Ok(Some(bytes))
}

pub fn key_file_problem(home: &Path) -> Option<String> {
    read_bounded(&key_path(home), true).err()
}

pub fn fingerprint_on_disk(home: &Path) -> Option<String> {
    read_bounded(&certificate_path(home), false).ok().flatten().map(|bytes| sha256_fingerprint(&bytes))
}

fn still_good(certificate: &[u8], key: &[u8], names: &Names) -> Result<(), String> {
    let der = rustls_pki_types::CertificateDer::from(certificate);
    let parsed = webpki::EndEntityCert::try_from(&der).map_err(|why| format!("the certificate could not be read ({why})"))?;
    let anchor = webpki::anchor_from_trusted_cert(&der).map_err(|why| format!("the certificate could not be read ({why})"))?;
    parsed
        .verify_for_usage(
            &[webpki::ring::ECDSA_P256_SHA256],
            &[anchor],
            &[],
            rustls_pki_types::UnixTime::now(),
            webpki::KeyUsage::server_auth(),
            None,
            None,
        )
        .map_err(|why| format!("the certificate is no longer valid ({why})"))?;
    let missing = names.missing_from(&parsed);
    if !missing.is_empty() {
        return Err(format!("the certificate does not name {}", missing.join(", ")));
    }
    let pair = Identity { certificate: certificate.to_vec(), key: key.to_vec(), fingerprint: String::new(), reissued: None };
    pair.server_config().map(|_| ())
}

fn issue_certificate(names: &Names) -> Result<(Vec<u8>, Vec<u8>), String> {
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)
        .map_err(|why| format!("a key for the dashboard's certificate could not be made: {why}"))?;
    let mut params = rcgen::CertificateParams::new(names.every_one())
        .map_err(|why| format!("the dashboard's certificate could not name this machine: {why}"))?;
    let mut subject = rcgen::DistinguishedName::new();
    subject.push(rcgen::DnType::CommonName, names.dns.iter().find(|name| *name != "localhost").cloned().unwrap_or_else(|| "Resolute dashboard".to_string()));
    subject.push(rcgen::DnType::OrganizationName, "Resolute dashboard on this machine");
    params.distinguished_name = subject;
    let today = jiff::Timestamp::now().to_zoned(jiff::tz::TimeZone::UTC).date();
    let yesterday = today.yesterday().unwrap_or(today);
    params.not_before = rcgen::date_time_ymd(i32::from(yesterday.year()), yesterday.month() as u8, yesterday.day() as u8);
    params.not_after = rcgen::date_time_ymd(i32::from(today.year() + VALID_FOR_YEARS), today.month() as u8, today.day().min(28) as u8);
    let mut serial = [0u8; 16];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut serial)
        .map_err(|_| "no random bytes were available for the dashboard's certificate".to_string())?;
    serial[0] &= 0x7f;
    params.serial_number = Some(rcgen::SerialNumber::from_slice(&serial));
    params.key_usages = vec![rcgen::KeyUsagePurpose::DigitalSignature];
    params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
    let certificate = params
        .self_signed(&key)
        .map_err(|why| format!("the dashboard's certificate could not be signed: {why}"))?;
    Ok((certificate.der().to_vec(), key.serialize_der()))
}

pub fn certificate_for(home: &Path, names: &Names) -> Result<Identity, String> {
    let key_at = key_path(home);
    let certificate_at = certificate_path(home);
    let refused = |why: String| {
        format!(
            "the dashboard's TLS key cannot be used: {why}. The owner fixes it with `chmod 600 {}` \
             (and `chown` to the daemon's account), or removes {} and {} so the daemon makes a new pair \
             at its next start, then runs `resolute daemon restart`. {MANUAL}",
            key_at.display(),
            key_at.display(),
            certificate_at.display()
        )
    };
    let key = read_bounded(&key_at, true).map_err(refused)?;
    let certificate = read_bounded(&certificate_at, false).map_err(|why| format!("the dashboard's certificate cannot be used: {why}. Remove it so the daemon makes a new one at its next start, then run `resolute daemon restart`. {MANUAL}"))?;
    let reason = match (&certificate, &key) {
        (Some(certificate), Some(key)) => match still_good(certificate, key, names) {
            Ok(()) => {
                return Ok(Identity { fingerprint: sha256_fingerprint(certificate), certificate: certificate.clone(), key: key.clone(), reissued: None });
            }
            Err(why) => Some(why),
        },
        (None, None) => None,
        (Some(_), None) => Some("its private key is missing".to_string()),
        (None, Some(_)) => Some("the certificate is missing".to_string()),
    };
    let (certificate, key) = issue_certificate(&names.with_what_still_holds(certificate.as_deref()))?;
    crate::storage::atomic::write_replace(&key_at, &key, crate::storage::perms::Policy::default(), crate::storage::perms::Class::Private)
        .map_err(|why| format!("the dashboard's private key could not be written: {why}"))?;
    crate::storage::atomic::write_replace(&certificate_at, &certificate, crate::storage::perms::Policy::default(), crate::storage::perms::Class::Shareable)
        .map_err(|why| format!("the dashboard's certificate could not be written: {why}"))?;
    let fingerprint = sha256_fingerprint(&certificate);
    let reissued = reason.map(|why| {
        format!(
            "the dashboard made a new certificate because {why}. A browser that accepted the old one \
             warns again the first time it opens the page; compare the fingerprint it shows with \
             SHA-256 {fingerprint} before accepting it."
        )
    });
    Ok(Identity { certificate, key, fingerprint, reissued })
}

pub enum Conn {
    Plain(TcpStream),
    Tls(Box<rustls::StreamOwned<rustls::ServerConnection, TcpStream>>),
}

pub enum Arrived {
    Tls(Conn),
    Plain(TcpStream),
    Gone,
}

pub fn sniff(stream: TcpStream, config: &Arc<rustls::ServerConfig>, deadline: Instant) -> Arrived {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() || stream.set_read_timeout(Some(left)).is_err() {
        return Arrived::Gone;
    }
    let mut first = [0u8; 1];
    match stream.peek(&mut first) {
        Ok(1) if first[0] == 0x16 => {}
        Ok(1) => return Arrived::Plain(stream),
        _ => return Arrived::Gone,
    }
    let Ok(mut tls) = rustls::ServerConnection::new(Arc::clone(config)) else {
        return Arrived::Gone;
    };
    tls.set_buffer_limit(Some(1024 * 1024));
    let mut socket = stream;
    while tls.is_handshaking() {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || socket.set_read_timeout(Some(left)).is_err() || socket.set_write_timeout(Some(left)).is_err() {
            return Arrived::Gone;
        }
        if tls.complete_io(&mut socket).is_err() {
            return Arrived::Gone;
        }
    }
    Arrived::Tls(Conn::Tls(Box::new(rustls::StreamOwned::new(tls, socket))))
}

impl Conn {
    pub fn tcp_socket(&self) -> &TcpStream {
        match self {
            Conn::Plain(stream) => stream,
            Conn::Tls(tls) => tls.get_ref(),
        }
    }

    pub fn is_tls(&self) -> bool {
        matches!(self, Conn::Tls(_))
    }

    pub fn peer_addr(&self) -> io::Result<SocketAddr> {
        self.tcp_socket().peer_addr()
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.tcp_socket().local_addr()
    }

    pub fn finish_writing(&mut self) -> io::Result<()> {
        if let Conn::Tls(tls) = self {
            tls.conn.send_close_notify();
            tls.flush()?;
        }
        self.tcp_socket().shutdown(Shutdown::Write)
    }

    pub fn read_raw(&mut self, into: &mut [u8]) -> io::Result<usize> {
        match self {
            Conn::Plain(stream) => stream.read(into),
            Conn::Tls(tls) => tls.sock.read(into),
        }
    }
}

impl Read for Conn {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        match self {
            Conn::Plain(stream) => stream.read(into),
            Conn::Tls(tls) => tls.read(into),
        }
    }
}

impl Write for Conn {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self {
            Conn::Plain(stream) => stream.write(bytes),
            Conn::Tls(tls) => tls.write(bytes),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Conn::Plain(stream) => stream.flush(),
            Conn::Tls(tls) => tls.flush(),
        }
    }
}
