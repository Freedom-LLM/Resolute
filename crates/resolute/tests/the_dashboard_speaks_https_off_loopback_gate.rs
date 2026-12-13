#[path = "common/enforcement.rs"]
mod enforcement;

#[path = "common/processes.rs"]
mod processes;

#[path = "common/reads.rs"]
mod reads;

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use resolute::daemon::dashboard::{self, Settings};
use resolute::daemon::dashboard_tls::{self, Mode};
use resolute::daemon::log::DaemonLog;

fn scratch(tag: &str) -> PathBuf {
    let root = resolute::storage::scratch::root().join(format!("dashboard-https-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn log(home: &std::path::Path) -> Arc<DaemonLog> {
    Arc::new(DaemonLog::open(&home.join("daemon.log"), false).expect("a log"))
}

fn an_address_off_loopback() -> Option<Ipv4Addr> {
    resolute::daemon::home_network::the_boxs_own_subnets().into_iter().find_map(|(address, _)| match address {
        IpAddr::V4(v4) if !v4.is_loopback() && !v4.is_link_local() => Some(v4),
        _ => None,
    })
}

fn settings_at(bind: &str, tls: Mode, consent: bool) -> Settings {
    Settings { bind: bind.to_string(), tls, plain_http_on_the_network: consent, ..Settings::default() }
}

#[derive(Debug)]
struct OnlyThisFingerprint(String);

impl rustls::client::danger::ServerCertVerifier for OnlyThisFingerprint {
    fn verify_server_cert(
        &self,
        end_entity: &rustls_pki_types::CertificateDer<'_>,
        _: &[rustls_pki_types::CertificateDer<'_>],
        _: &rustls_pki_types::ServerName<'_>,
        _: &[u8],
        _: rustls_pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        match dashboard_tls::sha256_fingerprint(end_entity.as_ref()) == self.0 {
            true => Ok(rustls::client::danger::ServerCertVerified::assertion()),
            false => Err(rustls::Error::General("the certificate is not the one expected".to_string())),
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls_pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &rustls::crypto::ring::default_provider().signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls_pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &rustls::crypto::ring::default_provider().signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        rustls::crypto::ring::default_provider().signature_verification_algorithms.supported_schemes()
    }
}

fn over_tls(address: Ipv4Addr, port: u16, trusted: &str, raw: &str) -> Result<String, String> {
    let config = rustls::ClientConfig::builder_with_provider(rustls::crypto::ring::default_provider().into())
        .with_safe_default_protocol_versions()
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(OnlyThisFingerprint(trusted.to_string())))
        .with_no_client_auth();
    let name = rustls_pki_types::ServerName::IpAddress(IpAddr::V4(address).into());
    let connection = rustls::ClientConnection::new(Arc::new(config), name).unwrap();
    let socket = TcpStream::connect((address, port)).map_err(|why| why.to_string())?;
    socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    socket.set_write_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut stream = rustls::StreamOwned::new(connection, socket);
    stream.write_all(raw.as_bytes()).map_err(|why| why.to_string())?;
    let mut answer = Vec::new();
    let read = stream.read_to_end(&mut answer);
    if answer.is_empty() {
        return Err(format!("nothing came back over TLS: {read:?}"));
    }
    Ok(String::from_utf8_lossy(&answer).to_string())
}

fn plainly(address: IpAddr, port: u16, raw: &str) -> String {
    let mut stream = TcpStream::connect((address, port)).expect("the dashboard is listening");
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    stream.write_all(raw.as_bytes()).unwrap();
    let mut answer = Vec::new();
    let _ = stream.read_to_end(&mut answer);
    String::from_utf8_lossy(&answer).to_string()
}

struct Listening {
    address: Ipv4Addr,
    port: u16,
    fingerprint: String,
    home: PathBuf,
    _server: dashboard::Server,
}

fn listening_off_loopback(tag: &str) -> Option<Listening> {
    let Some(address) = an_address_off_loopback() else {
        enforcement::stood_down(
            "the dashboard's HTTPS listener on a network address",
            Some("this host has no IPv4 address off loopback to bind"),
            "this gate on a host with a network interface",
        );
        return None;
    };
    let home = scratch(tag);
    let bind = address.to_string();
    let settings = settings_at(&bind, Mode::Auto, false);
    let identity = dashboard::identity_for(&settings, &home, &dashboard::addresses_a_bind_answers_on(&bind), Some("resolute-box"))
        .expect("a certificate is made")
        .expect("a network bind is served over TLS by default");
    let server = dashboard::serve_secured(&settings.reachable(), Some(&identity), Some(0), log(&home), None).expect("the dashboard serves");
    let port = server.port;
    Some(Listening { address, port, fingerprint: identity.fingerprint.clone(), home, _server: server })
}

#[test]
fn a_page_is_served_over_tls_to_a_client_that_trusts_only_the_fingerprint() {
    let Some(at) = listening_off_loopback("page") else { return };
    let host = format!("{}:{}", at.address, at.port);
    let page = over_tls(at.address, at.port, &at.fingerprint, &format!("GET / HTTP/1.1\r\nHost: {host}\r\n\r\n")).expect("the TLS page request completes");
    assert!(page.starts_with("HTTP/1.1 200"), "the page was not served over TLS: {page}");
    assert!(page.contains("<div id=\"root\">") || page.to_ascii_lowercase().contains("<!doctype html"), "the TLS answer is not the page: {page}");
    let said = over_tls(at.address, at.port, &at.fingerprint, &format!("GET /api/certificate HTTP/1.1\r\nHost: {host}\r\n\r\n")).expect("the certificate route answers");
    assert!(said.contains(&at.fingerprint), "the page is not told the fingerprint the browser is shown: {said}");
    assert_eq!(dashboard_tls::fingerprint_on_disk(&at.home).as_deref(), Some(at.fingerprint.as_str()), "the fingerprint on disk is not the one served");

    let wrong = format!("{}{}", if at.fingerprint.starts_with("00") { "11" } else { "00" }, &at.fingerprint[2..]);
    assert!(over_tls(at.address, at.port, &wrong, &format!("GET / HTTP/1.1\r\nHost: {host}\r\n\r\n")).is_err(), "a client expecting another certificate completed a request, so the fingerprint check measured nothing");
}

#[test]
fn a_plain_request_on_the_tls_port_is_sent_to_https_and_carries_no_token() {
    let Some(at) = listening_off_loopback("redirect") else { return };
    let host = format!("{}:{}", at.address, at.port);
    let token = "a-page-token-sent-in-clear";
    let answered = plainly(IpAddr::V4(at.address), at.port, &format!("GET /?t={token} HTTP/1.1\r\nHost: {host}\r\nX-Resolute-Token: {token}\r\n\r\n"));
    assert!(answered.starts_with("HTTP/1.1 307"), "a plain request on the TLS port was not redirected: {answered}");
    assert!(answered.contains(&format!("Location: https://{host}/\r\n")), "the redirect does not name the https address: {answered}");
    assert!(!answered.contains(token), "the redirect carried the token back in clear: {answered}");
    assert!(!answered.contains("<div id=\"root\">"), "the page itself went out in clear: {answered}");

    let foreign = plainly(IpAddr::V4(at.address), at.port, "GET / HTTP/1.1\r\nHost: dashboard.attacker.example\r\n\r\n");
    assert!(foreign.starts_with("HTTP/1.1 403") && !foreign.contains("Location:"), "a plain request naming a host the dashboard does not answer to was redirected there: {foreign}");
}

#[test]
fn over_tls_an_https_origin_is_admitted_and_an_http_one_is_not() {
    let Some(at) = listening_off_loopback("origin") else { return };
    let host = format!("{}:{}", at.address, at.port);
    let ask = |origin: &str| over_tls(at.address, at.port, &at.fingerprint, &format!("POST /api/hello HTTP/1.1\r\nHost: {host}\r\nOrigin: {origin}\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{{}}")).expect("the request completes");
    let secure = ask(&format!("https://{host}"));
    assert!(secure.starts_with("HTTP/1.1 503"), "an https Origin naming this dashboard was refused before the route: {secure}");
    let plain = ask(&format!("http://{host}"));
    assert!(plain.starts_with("HTTP/1.1 403"), "an http Origin was admitted on the TLS listener: {plain}");
}

#[test]
fn a_loopback_page_on_a_tls_listener_stays_plain() {
    let home = scratch("loopback");
    let settings = settings_at("0.0.0.0", Mode::Auto, false);
    let identity = dashboard::identity_for(&settings, &home, &[], Some("resolute-box")).unwrap().expect("a wildcard bind is served over TLS");
    let server = dashboard::serve_secured(&settings.reachable(), Some(&identity), Some(0), log(&home), None).expect("the dashboard serves");
    let answered = plainly(IpAddr::V4(Ipv4Addr::LOCALHOST), server.port, &format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\r\n", server.port));
    assert!(answered.starts_with("HTTP/1.1 200"), "a page on this machine was not served plain: {answered}");
    assert!(server.browser_address().starts_with("http://127.0.0.1:"), "the loopback link is not plain: {}", server.browser_address());
}

#[test]
fn the_key_is_private_and_the_certificate_is_kept_until_a_name_is_missing() {
    let home = scratch("keep");
    let settings = settings_at("192.0.2.10", Mode::Auto, false);
    let first = dashboard::identity_for(&settings, &home, &dashboard::addresses_a_bind_answers_on("192.0.2.10"), Some("resolute-box")).unwrap().unwrap();
    assert!(first.reissued.is_none(), "a first certificate was reported as a reissue");
    let mode = std::fs::metadata(dashboard_tls::key_path(&home)).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "the dashboard's private key is not mode 0600");

    let again = dashboard::identity_for(&settings, &home, &dashboard::addresses_a_bind_answers_on("192.0.2.10"), Some("resolute-box")).unwrap().unwrap();
    assert_eq!(again.fingerprint, first.fingerprint, "a certificate that names everything was reissued, so browsers warn again for nothing");
    assert!(again.reissued.is_none());

    let moved = dashboard::identity_for(&settings, &home, &[IpAddr::V4(Ipv4Addr::new(192, 0, 2, 11))], Some("resolute-box")).unwrap().unwrap();
    assert_ne!(moved.fingerprint, first.fingerprint, "a certificate missing the new address was kept");
    let said = moved.reissued.expect("a reissue says so");
    assert!(said.contains("192.0.2.11") && said.contains("warns again"), "the reissue does not say which name was missing or that browsers warn again: {said}");

    std::fs::set_permissions(dashboard_tls::key_path(&home), std::fs::Permissions::from_mode(0o644)).unwrap();
    let refused = dashboard::identity_for(&settings, &home, &[], Some("resolute-box")).err().expect("a key others can read is refused");
    assert!(refused.contains("chmod 600"), "the refusal does not name the fix: {refused}");
}

#[test]
fn plain_http_on_the_network_needs_the_owners_consent() {
    let home = scratch("consent");
    let refused = dashboard::identity_for(&settings_at("192.0.2.10", Mode::Off, false), &home, &[], None).err().expect("plain HTTP on the network without consent is refused");
    assert!(refused.contains("dashboard.plain_http_on_the_network = true") && refused.contains("resolute daemon restart"), "the refusal does not name the setting that allows it: {refused}");
    assert!(dashboard::identity_for(&settings_at("192.0.2.10", Mode::Off, true), &home, &[], None).unwrap().is_none(), "consent did not allow plain HTTP");
    assert!(dashboard::identity_for(&settings_at("127.0.0.1", Mode::Auto, false), &home, &[], None).unwrap().is_none(), "loopback is served over TLS by default");
    assert!(!dashboard_tls::key_path(&home).exists(), "a key was made for a listener that does not use one");
    assert!(dashboard::identity_for(&settings_at("127.0.0.1", Mode::On, false), &home, &[], None).unwrap().is_some(), "`dashboard.tls = \"on\"` did not serve TLS on loopback");
}

#[test]
fn the_pairing_page_and_settings_show_the_fingerprint() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("the repository root");
    let held = processes::Owned::adopt(
        std::process::Command::new("timeout")
            .args(["--kill-after=2", "120", "node", "dashboard/tests/certificate.cjs"])
            .current_dir(root)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the certificate harness starts"),
    );
    let result = held.output().expect("the certificate harness finishes");
    let said = format!("{}{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
    assert!(result.status.success(), "{said}");
    assert_eq!(said.matches("PASS ").count(), 2, "the harness passed without saying what it measured: {said}");
}

#[test]
fn a_home_bind_speaks_tls_on_the_home_address_and_stays_plain_on_loopback() {
    let Some(address) = an_address_off_loopback() else {
        enforcement::stood_down(
            "the dashboard's HTTPS listener on a home address",
            Some("this host has no IPv4 address off loopback to bind"),
            "this gate on a host with a network interface",
        );
        return;
    };
    let home = scratch("home-bind");
    let settings = settings_at("home", Mode::Auto, false);
    let found = [IpAddr::V4(address)];
    let identity = dashboard::identity_for(&settings, &home, &found, Some("resolute-box"))
        .expect("a certificate is made")
        .expect("a home bind that found an address is served over TLS");
    let names = resolute::daemon::home_address::admitted_names(IpAddr::V4(address), Some("resolute-box"));
    let reachable = settings.reachable().on_the_home_network(IpAddr::V4(address), names);
    let server = dashboard::serve_secured(&reachable, Some(&identity), Some(0), log(&home), None).expect("the dashboard serves");
    let port = server.port;
    let host = format!("{address}:{port}");
    let page = over_tls(address, port, &identity.fingerprint, &format!("GET / HTTP/1.1\r\nHost: {host}\r\n\r\n")).expect("the home address speaks TLS");
    assert!(page.starts_with("HTTP/1.1 200"), "the home address did not serve the page over TLS: {page}");
    let redirected = plainly(IpAddr::V4(address), port, &format!("GET / HTTP/1.1\r\nHost: {host}\r\n\r\n"));
    assert!(redirected.starts_with("HTTP/1.1 307"), "plain HTTP on the home address was not sent to https: {redirected}");
    let here = plainly(IpAddr::V4(Ipv4Addr::LOCALHOST), port, &format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"));
    assert!(here.starts_with("HTTP/1.1 200"), "the loopback listener of a home bind is not plain: {here}");

    let without = dashboard::identity_for(&settings, &scratch("home-unfound"), &[], Some("resolute-box")).expect("no refusal");
    assert!(without.is_none(), "a home bind that found no address makes a certificate for a loopback-only dashboard");
}

#[test]
fn the_scheme_the_link_and_setup_use_is_https_unless_the_owner_consented_to_plain() {
    let home = scratch("scheme");
    let layout = resolute::storage::Layout::at(&home);
    std::fs::write(home.join("config.toml"), "[dashboard]\nbind = \"home\"\n").unwrap();
    assert_eq!(dashboard::dashboard_scheme_and_fingerprint(&layout), ("https", None), "before the first start there is no fingerprint to print");
    let names = dashboard_tls::Names::for_listener("", "", &[IpAddr::V4(Ipv4Addr::new(192, 0, 2, 10))], Some("resolute-box"));
    let made = dashboard_tls::certificate_for(&home, &names).unwrap();
    assert_eq!(dashboard::dashboard_scheme_and_fingerprint(&layout), ("https", Some(made.fingerprint.clone())), "the link does not carry the fingerprint the browser is shown");
    std::fs::write(home.join("config.toml"), "[dashboard]\nbind = \"home\"\ntls = \"off\"\nplain_http_on_the_network = true\n").unwrap();
    assert_eq!(dashboard::dashboard_scheme_and_fingerprint(&layout), ("http", None), "consented plain HTTP is described as HTTPS");
}

fn carries(certificate: &[u8], name: &str) -> bool {
    let der = rustls_pki_types::CertificateDer::from(certificate);
    let parsed = webpki::EndEntityCert::try_from(&der).expect("the certificate parses");
    let named = rustls_pki_types::ServerName::try_from(name).expect("a server name");
    parsed.verify_is_valid_for_subject_name(&named).is_ok()
}

#[test]
fn a_wildcard_bind_is_not_reissued_when_an_ipv6_address_rotates_and_a_reissue_keeps_what_still_holds() {
    use dashboard::OwnAddress;
    let held = |text: &str, passing: bool| OwnAddress { address: text.parse().unwrap(), passing };
    let before = [held("192.0.2.10", false), held("2001:db8::10", false), held("2001:db8::aaaa", true), held("2001:db8::dddd", true)];
    let rotated = [held("192.0.2.10", false), held("2001:db8::10", false), held("2001:db8::bbbb", true)];
    let v4: IpAddr = "192.0.2.10".parse().unwrap();
    let stable: IpAddr = "2001:db8::10".parse().unwrap();

    assert_eq!(dashboard::addresses_a_bind_must_name("0.0.0.0", &before), vec![v4], "an IPv4 wildcard requires more than the IPv4 addresses");
    assert_eq!(dashboard::addresses_a_bind_must_name("192.0.2.10", &before), vec![v4]);
    let both = dashboard::addresses_a_bind_must_name("::", &before);
    assert!(both.contains(&v4) && both.contains(&stable), "an IPv6 wildcard dropped an address it answers on: {both:?}");
    assert!(!both.iter().any(|ip| ip.to_string().ends_with("aaaa") || ip.to_string().ends_with("dddd")), "a temporary or deprecated IPv6 address is required: {both:?}");

    for (tag, bind) in [("rotate-v4", "0.0.0.0"), ("rotate-v6", "::")] {
        let home = scratch(tag);
        let settings = settings_at(bind, Mode::Auto, false);
        let first = dashboard::identity_for(&settings, &home, &dashboard::addresses_a_bind_must_name(bind, &before), Some("resolute-box")).unwrap().unwrap();
        let again = dashboard::identity_for(&settings, &home, &dashboard::addresses_a_bind_must_name(bind, &rotated), Some("resolute-box")).unwrap().unwrap();
        assert_eq!(again.fingerprint, first.fingerprint, "a restart after an IPv6 address rotated reissued the certificate under {bind}: {:?}", again.reissued);
        assert!(again.reissued.is_none());
        let moved = [held("192.0.2.11", false), held("2001:db8::10", false)];
        let reissued = dashboard::identity_for(&settings, &home, &dashboard::addresses_a_bind_must_name(bind, &moved), Some("resolute-box")).unwrap().unwrap();
        assert!(reissued.reissued.is_some_and(|why| why.contains("192.0.2.11")), "a wildcard bind whose IPv4 address moved kept a certificate that does not name it under {bind}");
    }

    let home = scratch("keep-names");
    let old = dashboard_tls::Names::for_listener("0.0.0.0", "", &[v4, "192.0.2.20".parse().unwrap(), "192.0.2.30".parse().unwrap()], Some("resolute-box"));
    let first = dashboard_tls::certificate_for(&home, &old).unwrap();
    let still_here: [IpAddr; 3] = ["192.0.2.11".parse().unwrap(), "192.0.2.20".parse().unwrap(), "192.0.2.40".parse().unwrap()];
    let now = dashboard_tls::Names::for_listener("0.0.0.0", "", &[IpAddr::V4(Ipv4Addr::new(192, 0, 2, 11))], Some("resolute-box")).keeping(&still_here);
    let made = dashboard_tls::certificate_for(&home, &now).unwrap();
    assert_ne!(made.fingerprint, first.fingerprint, "a certificate missing the new address was kept");
    assert!(carries(&made.certificate, "192.0.2.11"), "the reissue does not name the address it was made for");
    assert!(carries(&made.certificate, "192.0.2.20"), "the reissue dropped an address the old certificate named and the machine still holds");
    assert!(!carries(&made.certificate, "192.0.2.30"), "the reissue kept an address the machine no longer holds");
    assert!(!carries(&made.certificate, "192.0.2.40"), "the reissue added an address the old certificate never named");
    assert!(carries(&made.certificate, "resolute-box") && carries(&made.certificate, "localhost"));
    assert!(carries(&first.certificate, "192.0.2.30"), "the fixture's first certificate does not name what the reissue is asked to drop");
}

fn home_address_or_stand_down(what: &str) -> Option<Ipv4Addr> {
    let found = an_address_off_loopback();
    if found.is_none() {
        enforcement::stood_down(what, Some("this host has no IPv4 address off loopback to bind"), "this gate on a host with a network interface");
    }
    found
}

fn serving_home(tag: &str, address: Ipv4Addr, tls: bool) -> (dashboard::Server, Option<String>, PathBuf) {
    let home = scratch(tag);
    let settings = settings_at("home", Mode::Auto, false);
    let identity = tls.then(|| dashboard::identity_for(&settings, &home, &[IpAddr::V4(address)], Some("resolute-box")).unwrap().unwrap());
    let names = resolute::daemon::home_address::admitted_names(IpAddr::V4(address), Some("resolute-box"));
    let reachable = settings.reachable().on_the_home_network(IpAddr::V4(address), names);
    let server = dashboard::serve_secured(&reachable, identity.as_ref(), Some(0), log(&home), None).expect("the dashboard serves");
    (server, identity.map(|identity| identity.fingerprint), home)
}

#[test]
fn the_home_listener_logs_plain_http_only_when_it_serves_plain_http() {
    let Some(address) = home_address_or_stand_down("the home listener's notice about plain HTTP") else { return };
    let (secured, _, home) = serving_home("notice-tls", address, true);
    let written = reads::must_read(&home.join("daemon.log"));
    drop(secured);
    assert!(written.contains("serving HTTPS"), "the control failed: the log does not say the dashboard serves HTTPS: {written}");
    assert!(!written.contains("speaks plain HTTP"), "the daemon log says the home listener speaks plain HTTP while it serves HTTPS: {written}");

    let (plain, _, home) = serving_home("notice-plain", address, false);
    let written = reads::must_read(&home.join("daemon.log"));
    drop(plain);
    assert!(written.contains(&format!("bound to {address}")) && written.contains("speaks plain HTTP"), "a home listener serving plain HTTP no longer says so: {written}");
}

#[test]
fn one_network_source_cannot_take_the_places_the_loopback_page_needs() {
    let Some(address) = home_address_or_stand_down("one network source's share of a listener on every interface") else { return };
    let home = scratch("one-source");
    let settings = settings_at("0.0.0.0", Mode::Off, true);
    let server = dashboard::serve_secured(&settings.reachable(), None, Some(0), log(&home), None).expect("the dashboard serves");
    let port = server.port;
    let held: Vec<TcpStream> = (0..dashboard::MOST_CONNECTIONS).map(|_| TcpStream::connect((address, port)).expect("a connection from the network address")).collect();
    std::thread::sleep(Duration::from_millis(500));
    let mut past_its_share = TcpStream::connect((address, port)).expect("the connection past the address's share is accepted by the kernel");
    past_its_share.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let mut over = String::new();
    let _ = past_its_share.read_to_string(&mut over);
    let here = plainly(IpAddr::V4(Ipv4Addr::LOCALHOST), port, &format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"));
    drop(held);
    assert!(over.starts_with("HTTP/1.1 503") && over.contains("as many dashboard connections as one address may"), "the control failed: one network address was not held to its share, so the cap was never reached for it: {over:?}");
    assert!(here.starts_with("HTTP/1.1 200"), "one network address holding every connection place denied the loopback page: {here:?}");
}

#[test]
fn a_full_home_network_listener_does_not_deny_the_loopback_page() {
    let Some(address) = home_address_or_stand_down("the loopback listener's own connection budget") else { return };
    let (server, _, _home) = serving_home("budget", address, true);
    let port = server.port;
    let mut held = Vec::new();
    for _ in 0..dashboard::MOST_CONNECTIONS {
        let stream = TcpStream::connect((address, port)).expect("a connection to the home address");
        held.push(stream);
    }
    std::thread::sleep(Duration::from_millis(500));
    let mut over = TcpStream::connect((address, port)).expect("the connection past the budget is accepted by the kernel");
    over.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let mut first = [0u8; 1];
    let refused = matches!(over.read(&mut first), Ok(0) | Err(_));
    let here = plainly(IpAddr::V4(Ipv4Addr::LOCALHOST), port, &format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"));
    drop(held);
    assert!(refused, "the control failed: the home listener took a connection past its budget, so the budget was never full");
    assert!(here.starts_with("HTTP/1.1 200"), "the home network filling its connection budget denied the loopback page: {here:?}");
}

#[test]
fn a_device_refused_by_its_transport_on_a_tls_listener_is_not_told_the_listener_has_no_tls() {
    let Some(at) = listening_off_loopback("device-door") else { return };
    let mut stream = TcpStream::connect((at.address, at.port)).expect("the dashboard is listening");
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    stream.write_all(b"POST /device/v1/wake HTTP/1.1\r\nAuthorization: Device not-a-key\r\n").unwrap();
    stream.shutdown(std::net::Shutdown::Write).unwrap();
    let mut answer = Vec::new();
    let _ = stream.read_to_end(&mut answer);
    let answer = String::from_utf8_lossy(&answer).to_string();
    assert!(answer.contains("refused by its transport"), "the control failed: the device door did not refuse the transport: {answer}");
    assert!(!answer.contains("no TLS"), "a listener that speaks TLS told the device it has no TLS: {answer}");
}
