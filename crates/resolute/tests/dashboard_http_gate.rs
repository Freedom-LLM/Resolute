#[path = "common/processes.rs"]
mod processes;

#[path = "common/dashboard_password.rs"]
mod dashboard_password;

#[path = "common/reads.rs"]
mod reads;

#[path = "common/call_text.rs"]
mod call_text;

#[path = "common/source.rs"]
mod source;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;

use resolute::daemon::dashboard::{self, LOOPBACK, PREFERRED_PORT};
use resolute::daemon::log::DaemonLog;

fn log_path() -> std::path::PathBuf {
    processes::scratch_until_thread_exit(resolute::storage::scratch::root()
        .join(format!("dashboard-gate-{}-{:?}", std::process::id(), std::thread::current().id())))
        .join("daemon.log")
}

fn log() -> Arc<DaemonLog> {
    Arc::new(DaemonLog::open(&log_path(), false).expect("a log"))
}

const ANSWER_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

fn request(port: u16, raw: &str) -> String {
    let mut stream = TcpStream::connect((LOOPBACK, port)).expect("the dashboard is listening");
    stream
        .set_read_timeout(Some(ANSWER_DEADLINE))
        .expect("a deadline on the read");
    stream.write_all(raw.as_bytes()).expect("write");
    stream.flush().ok();
    let mut out = Vec::new();
    stream.read_to_end(&mut out).ok();
    String::from_utf8_lossy(&out).to_string()
}

fn status(response: &str) -> String {
    response.lines().next().unwrap_or_default().to_string()
}

static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct Running {
    server: dashboard::Server,
    _only: std::sync::MutexGuard<'static, ()>,
}

impl std::ops::Deref for Running {
    type Target = dashboard::Server;
    fn deref(&self) -> &dashboard::Server {
        &self.server
    }
}

fn only() -> std::sync::MutexGuard<'static, ()> {
    ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn server() -> Running {
    serving(only())
}

fn serving(only: std::sync::MutexGuard<'static, ()>) -> Running {
    Running {
        server: dashboard::serve(LOOPBACK, Some(0), log(), None).expect("the dashboard serves"),
        _only: only,
    }
}

#[test]
fn a_loopback_host_is_served_the_page() {
    let s = server();
    let response = request(
        s.port,
        &format!(
            "GET / HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
            s.port
        ),
    );
    assert!(
        status(&response).contains("200 OK"),
        "got {}",
        status(&response)
    );
    assert!(response.contains("<!doctype html") || response.contains("<!DOCTYPE html"));
}

#[test]
fn the_name_localhost_is_served_too() {
    let s = server();
    let response = request(
        s.port,
        &format!(
            "GET /index.html HTTP/1.1\r\nHost: localhost:{}\r\nConnection: close\r\n\r\n",
            s.port
        ),
    );
    assert!(
        status(&response).contains("200 OK"),
        "got {}",
        status(&response)
    );
}

#[test]
fn a_rebinding_host_is_refused() {
    let s = server();
    let response = request(
        s.port,
        "GET / HTTP/1.1\r\nHost: dashboard.attacker.example\r\nConnection: close\r\n\r\n",
    );
    assert!(
        status(&response).contains("403"),
        "a name the attacker controls resolved to loopback and was served: {}",
        status(&response)
    );
}

#[test]
fn a_refused_host_is_told_why_and_how_to_reach_the_dashboard() {
    let s = server();
    let response = request(
        s.port,
        "GET / HTTP/1.1\r\nHost: desk.tailnet.example\r\nConnection: close\r\n\r\n",
    );
    assert!(status(&response).contains("403"), "the control failed: a name not served was admitted: {response}");
    assert!(
        response.contains("dashboard.served_as") && response.contains("resolute dashboard"),
        "a page opened by a name the dashboard does not answer to is refused without saying why or how to reach it: {response}"
    );
    assert!(!response.contains("desk.tailnet.example"), "the refusal echoes the Host it was sent: {response}");
}

#[test]
fn a_request_with_no_host_at_all_is_refused() {
    let s = server();
    let response = request(s.port, "GET / HTTP/1.0\r\nConnection: close\r\n\r\n");
    assert!(
        status(&response).contains("403"),
        "got {}",
        status(&response)
    );
}

#[test]
fn a_cross_origin_websocket_upgrade_is_refused() {
    let s = server();
    let response = request(
        s.port,
        &format!(
            "GET / HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nUpgrade: websocket\r\n\
             Origin: https://attacker.example\r\nConnection: close\r\n\r\n",
            s.port
        ),
    );
    assert!(
        status(&response).contains("403"),
        "the same-origin policy does not cover websockets, so this is the server's \
         job and it did not do it: {}",
        status(&response)
    );
}

#[test]
fn a_websocket_upgrade_with_no_origin_is_refused() {
    let s = server();
    let response = request(
        s.port,
        &format!(
            "GET / HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nUpgrade: websocket\r\nConnection: close\r\n\r\n",
            s.port
        ),
    );
    assert!(
        status(&response).contains("403"),
        "got {}",
        status(&response)
    );
}

#[test]
fn a_cross_origin_plain_request_is_refused() {
    let s = server();
    let response = request(
        s.port,
        &format!(
            "GET / HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: https://attacker.example\r\n\
             Connection: close\r\n\r\n",
            s.port
        ),
    );
    assert!(
        status(&response).contains("403"),
        "got {}",
        status(&response)
    );
}

#[test]
fn a_tls_front_on_this_machine_is_told_to_reach_the_dashboard_by_its_served_as_name() {
    let s = server();
    let asked = |origin: &str| {
        request(
            s.port,
            &format!(
                "POST /api/hello HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: {origin}\r\n\
                 Content-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}",
                port = s.port
            ),
        )
    };
    let direct = asked(&format!("http://127.0.0.1:{}", s.port));
    assert!(
        !direct.contains("needs an Origin header"),
        "the control failed: the dashboard's own origin was refused for its Origin: {direct}"
    );
    let fronted = asked(&format!("https://127.0.0.1:{}", s.port));
    assert!(status(&fronted).contains("403"), "a loopback https Origin was admitted: {fronted}");
    assert!(
        fronted.contains("dashboard.served_as"),
        "a page behind a TLS front on this machine is refused without being told to reach the dashboard by its served_as name, so it is sent back to the plain http address: {fronted}"
    );
}

#[test]
fn a_write_method_is_refused() {
    let s = server();
    let response = request(
        s.port,
        &format!(
            "POST / HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            s.port
        ),
    );
    assert!(
        status(&response).contains("405"),
        "got {}",
        status(&response)
    );
}

#[test]
fn a_refused_method_is_told_the_methods_its_path_answers() {
    let s = server();
    let ask = |line: &str| request(s.port, &format!("{line} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", s.port));
    let page = ask("GET /");
    assert!(status(&page).contains("200"), "the control failed: the page itself was not served: {}", status(&page));
    for (line, allowed) in [("POST /", "GET, HEAD"), ("PUT /api/call", "POST"), ("GET /api/hello", "POST"), ("PUT /api/stream", "GET")] {
        let refused = ask(line);
        assert!(status(&refused).contains("405"), "{line} was not refused as a method: {}", status(&refused));
        assert!(
            refused.lines().any(|header| header.trim_end().eq_ignore_ascii_case(&format!("Allow: {allowed}"))),
            "{line} was refused 405 without naming what the path answers (Allow: {allowed}):\n{refused}"
        );
    }
}

#[test]
fn an_unknown_path_is_not_found_rather_than_served_something_else() {
    let s = server();
    let response = request(
        s.port,
        &format!(
            "GET /../../etc/passwd HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
            s.port
        ),
    );
    assert!(
        status(&response).contains("404"),
        "got {}",
        status(&response)
    );
}

#[test]
fn every_embedded_asset_is_reachable_and_not_empty() {
    let s = server();
    for asset in dashboard::ASSETS {
        let response = request(
            s.port,
            &format!(
                "GET {} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
                asset.path, s.port
            ),
        );
        assert!(
            status(&response).contains("200 OK"),
            "{} is embedded and the server will not serve it: {}",
            asset.path,
            status(&response)
        );
        assert!(
            !asset.bytes.is_empty(),
            "{} is embedded as zero bytes",
            asset.path
        );
    }
}

#[test]
fn the_font_license_ships_with_the_font() {
    let font = dashboard::ASSETS
        .iter()
        .find(|asset| asset.path.ends_with(".woff2"))
        .expect("the font is embedded");
    let license = dashboard::asset_for("/OFL.txt").expect("the license is embedded");
    assert!(!font.bytes.is_empty());
    let text = String::from_utf8_lossy(license.bytes);
    assert!(
        text.contains("SIL OPEN FONT LICENSE"),
        "the file served beside the font is not the license it is served under"
    );
    assert!(
        text.contains("Copyright"),
        "the license is reproduced without the copyright line it requires"
    );
}

#[test]
fn the_shipped_dashboard_serves_loopback_and_an_operator_has_to_say_otherwise() {
    assert_eq!(
        dashboard::Settings::default().bind,
        LOOPBACK,
        "a build nobody has configured puts the dashboard on a network interface"
    );
    assert_eq!(dashboard::settings_from(None).bind, LOOPBACK);
    assert_eq!(
        dashboard::Reachable::default(),
        dashboard::Reachable::at(LOOPBACK, ""),
        "what the server admits with nothing configured is not what it admits when \
         loopback is configured, so the two disagree about the shipped default"
    );

    for held in ["127.0.0.1", "::1", "localhost", " 127.0.0.1 "] {
        assert!(
            dashboard::bind_is_loopback(held),
            "{held} is loopback and reads as an address on the wire"
        );
        assert_eq!(
            dashboard::on_the_wire(held),
            None,
            "{held} never leaves this machine and the operator is warned about it"
        );
    }
    for exposed in ["0.0.0.0", "192.168.1.10", "::", "example.com"] {
        assert!(!dashboard::bind_is_loopback(exposed));
        let notice = dashboard::on_the_wire(exposed)
            .unwrap_or_else(|| panic!("{exposed} is on the wire and nothing says so"));
        assert!(
            notice.contains(exposed) && notice.contains("clear text"),
            "the notice does not say which address is exposed or what crosses the \
             network in the open: {notice}"
        );
        assert!(
            notice.contains(LOOPBACK),
            "the notice does not say what to set to take it back off the wire: {notice}"
        );
    }
}

#[test]
fn a_name_that_stays_on_this_machine_is_served_and_one_that_does_not_is_refused() {
    let _only = only();
    let served = dashboard::serve("localhost", Some(0), log(), None)
        .unwrap_or_else(|err| panic!("a name that resolves to loopback was refused: {err}"));
    assert!(
        served.port > 0,
        "the listener bound and reports no port, so nothing here shows it is serving"
    );
    drop(served);

    let loopback: std::net::IpAddr = "127.0.0.1".parse().expect("an address");
    let interface: std::net::IpAddr = "192.0.2.10".parse().expect("an address");

    let refusal = dashboard::bound_where_it_said("127.0.0.1", interface)
        .expect_err("an address configured to stay here that reached an interface");
    assert!(
        refusal.contains("192.0.2.10") && refusal.contains("clear text"),
        "the refusal does not name where it landed or what would cross the network: \
         {refusal}"
    );
    assert!(
        refusal.contains("dashboard.bind"),
        "the refusal does not name the setting an operator would change: {refusal}"
    );
    assert!(
        dashboard::bound_where_it_said("desk.example", loopback).is_ok(),
        "a name that resolves to an address which stays on this machine is refused, \
         and it is safer than what was configured, not more exposed"
    );
    assert!(
        dashboard::bound_where_it_said("0.0.0.0", interface).is_ok(),
        "an address an operator configured deliberately is refused once it binds"
    );
    assert!(
        dashboard::bound_where_it_said("localhost", loopback).is_ok(),
        "the shipped default is refused, so nothing serves at all"
    );

    let source = reads::must_read(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/daemon/dashboard.rs"),
    );
    let serving = source
        .split_once("pub fn serve_secured(")
        .map(|(_, tail)| tail.split_once("\n}").map(|(body, _)| body).unwrap_or(tail))
        .expect("one function starts the listener");
    assert!(
        serving.contains("bound_where_it_said(bind, bound.ip())"),
        "the listener never asks whether it landed where the configuration said, so \
         the rule above is held against nothing that runs"
    );
}

#[test]
fn a_configured_address_is_admitted_and_a_name_an_attacker_controls_is_not() {
    let loopback = dashboard::Reachable::default();
    assert!(loopback.admits_host("127.0.0.1:1776"));
    assert!(!loopback.admits_host("192.168.1.10:1776"));
    assert!(
        !loopback.admits_host("dashboard.attacker.example"),
        "a shipped build admits a name the attacker controls"
    );

    let on_an_interface = dashboard::Reachable::at("192.168.1.10", "");
    assert!(on_an_interface.admits_host("192.168.1.10:1776"));
    assert!(
        on_an_interface.admits_host("localhost:1776"),
        "the machine serving the page cannot reach it over its own loopback"
    );
    assert!(
        !on_an_interface.admits_host("dashboard.attacker.example"),
        "a name that resolves to the configured address drives the dashboard"
    );
    assert!(
        !on_an_interface.admits_host("192.168.1.11:1776"),
        "an address nobody configured is admitted"
    );
    assert!(
        !on_an_interface.admits_host("192.168.1.100:1776"),
        "an address the configured one is a prefix of is admitted, so a neighbor on \
         the same network is served whatever was configured"
    );

    let by_its_name = dashboard::Reachable::at("desk.example", "");
    assert!(by_its_name.admits_host("desk.example:1776"));
    assert!(
        !by_its_name.admits_host("desk.example.attacker.example"),
        "a name the configured one is a prefix of is admitted, so any subdomain an \
         attacker registers drives the dashboard"
    );

    let everywhere = dashboard::Reachable::at("0.0.0.0", "");
    assert!(
        !everywhere.admits_host("203.0.113.4:1776"),
        "a wildcard bind must not authorize an unlisted address literal"
    );
    assert!(
        !everywhere.admits_host("dashboard.attacker.example"),
        "a rebinding attack needs a NAME, because a name is the only thing DNS can \
         move, and this admits one"
    );

    let by_name = dashboard::Reachable::at("0.0.0.0", "desk.example, other.example");
    assert!(by_name.admits_host("desk.example:1776"));
    assert!(by_name.admits_host("OTHER.EXAMPLE"));
    assert!(
        !by_name.admits_host("desk.example.attacker.example"),
        "a name that merely starts with a configured one is admitted"
    );

    assert!(on_an_interface.admits_origin("http://192.168.1.10:1776"));
    assert!(!on_an_interface.admits_origin("https://attacker.example"));
    assert!(!on_an_interface.admits_origin("null"));
    assert!(
        !on_an_interface.admits_origin("http://192.168.1.10:1776/path"),
        "an origin carrying a path is admitted, and an origin has no path"
    );
}

#[test]
fn a_request_is_decided_against_the_address_the_daemon_was_configured_to_serve() {
    let everywhere = dashboard::Reachable::at("0.0.0.0", "203.0.113.4");
    assert!(
        matches!(
            dashboard::decide_for(
                &everywhere,
                "GET",
                "/",
                Some("203.0.113.4:1776"),
                None,
                false
            ),
            dashboard::Verdict::Serve(_)
        ),
        "a page reached at the address an operator configured is refused"
    );
    assert!(
        matches!(
            dashboard::decide_for(
                &everywhere,
                "GET",
                "/",
                Some("dashboard.attacker.example"),
                None,
                false
            ),
            dashboard::Verdict::RefusedHost
        ),
        "a rule that names no interface admits any name at all"
    );
    assert!(
        matches!(
            dashboard::decide("GET", "/", Some("203.0.113.4:1776"), None, false),
            dashboard::Verdict::RefusedHost
        ),
        "the shipped default admits an address nobody configured"
    );
}

#[test]
fn the_daemon_log_and_the_command_print_the_same_address() {
    let s = server();
    let live = dashboard::serving_at().expect("serving");
    assert_eq!(
        s.browser_address(),
        live.serving_url(),
        "the address written to the daemon log and the address the command \
         prints are computed two ways and disagree"
    );
}

#[test]
fn an_ipv6_address_is_bracketed_so_the_printed_url_can_be_opened() {
    assert_eq!(dashboard::as_url_authority("::1"), "[::1]");
    assert_eq!(dashboard::as_url_authority("127.0.0.1"), "127.0.0.1");
    assert_eq!(dashboard::as_url_authority("localhost"), "localhost");
    let live = dashboard::Live {
        bind: "::1".to_string(),
        port: 1776,
        how: dashboard::Bound::Preferred,
        launch: Some("abcdef".to_string()),
        home: None,
        fingerprint: None,
        reissued: None,
    };
    let secured = dashboard::Live { bind: "fd00::20".to_string(), fingerprint: Some("AB:CD".to_string()), ..live.clone() };
    assert_eq!(secured.serving_url(), "https://[fd00::20]:1776/", "a listener speaking HTTPS on a network address prints a plain link");
    let on_this_machine = dashboard::Live { fingerprint: Some("AB:CD".to_string()), ..live.clone() };
    assert_eq!(on_this_machine.serving_url(), "http://[::1]:1776/", "a loopback link to a listener that stays plain on loopback is printed as https");
    assert_eq!(
        live.serving_url(),
        "http://[::1]:1776/",
        "an unbracketed v6 authority is not a URL any browser can open"
    );
    assert_eq!(
        live.launch_url(),
        "http://[::1]:1776/#t=abcdef",
        "the address the operator opens loses its bracketing or its token"
    );
}

#[test]
fn a_first_start_takes_the_earliest_free_port_of_its_list_and_ascends_past_one() {
    let _only = only();
    let unprompted = dashboard::ports_to_try(None);
    let free: Vec<u16> = unprompted
        .iter()
        .copied()
        .filter(|port| std::net::TcpListener::bind((LOOPBACK, *port)).is_ok())
        .collect();
    assert!(
        !free.is_empty(),
        "none of {unprompted:?} is free, so nothing here can measure which of them a \
         first start reaches"
    );
    let (plain, _) = dashboard::bind_ascending(LOOPBACK, None).expect("it binds somewhere");
    let took = plain.local_addr().unwrap().port();
    let earliest = free[0];
    assert_eq!(
        took, earliest,
        "asked with nothing remembered, which is what a first start asks, it landed on \
         {took} rather than {earliest}, the earliest of {unprompted:?} that was free a \
         moment before: either it does not read its list from the head on a first \
         start, or something outside this test took {earliest} first, or an entry ahead \
         of {earliest} in that list refused this test a moment ago and binds now"
    );
    drop(plain);

    let holder = std::net::TcpListener::bind((LOOPBACK, 0)).expect("a port to hold");
    let held = holder.local_addr().unwrap().port();
    let refused = dashboard::bind_ascending(LOOPBACK, Some(held)).expect_err("a configured busy port must not be replaced");
    assert!(refused.contains(&held.to_string()) && refused.contains("dashboard.port"), "{refused}");
    let (listener, _) = dashboard::bind_ascending(LOOPBACK, None).expect("an unconfigured bind may search");
    let first = listener.local_addr().unwrap().port();
    let (deeper, _) = dashboard::bind_ascending(LOOPBACK, None).expect("an unconfigured bind may search past a held port");
    assert_ne!(first, deeper.local_addr().unwrap().port());
}

#[test]
fn a_binder_whose_whole_list_is_held_still_answers_from_outside_it() {
    let _only = only();
    let offered = dashboard::ports_to_try(None);
    let mut held = Vec::with_capacity(offered.len());
    let mut refused_this_test: Vec<(u16, std::io::Error)> = Vec::new();
    for port in &offered {
        match std::net::TcpListener::bind((LOOPBACK, *port)) {
            Ok(listener) => held.push(listener),
            Err(err) => refused_this_test.push((*port, err)),
        }
    }

    let (elsewhere, _) = dashboard::bind_ascending(LOOPBACK, None).unwrap_or_else(|err| {
        panic!(
            "every one of {offered:?} is unavailable: this test holds {} of them and \
             {refused_this_test:?} refused this test's own bind. What it falls \
             through to refused as well: {err}. Either what it falls through to asks \
             for one fixed port rather than one of the kernel's choosing, or this \
             machine has no port left to give it",
            held.len()
        )
    });
    let landed = elsewhere.local_addr().unwrap().port();
    assert!(
        !offered.contains(&landed),
        "with every one of {offered:?} unavailable a moment before, it answered \
         {landed}, one of them. {}",
        match refused_this_test.iter().find(|(port, _)| *port == landed) {
            Some((_, why)) => format!(
                "{landed} refused this test's own bind a moment ago with {why} and \
                 binds now, so that list was not exhausted by the time the bind \
                 reached it"
            ),
            None => format!(
                "This test holds {landed} itself, so the bind answered with a port that \
                 is not free, and it is not reaching past its own list when that list \
                 is exhausted"
            ),
        }
    );

    let (alongside, _) = dashboard::bind_ascending(LOOPBACK, None).unwrap_or_else(|err| {
        panic!(
            "with every one of {offered:?} unavailable and {landed} held as well, the \
             bind refused a second port: {err}. Either what it falls through to asks \
             for one fixed port rather than one of the kernel's choosing, or this \
             machine has no second port to give it"
        )
    });
    drop(alongside);
    drop(held);
}

#[test]
fn a_binder_that_can_reach_no_port_says_which_ones_it_asked_for() {
    let _only = only();
    let unreachable = "192.0.2.1";
    assert!(
        std::net::TcpListener::bind((unreachable, 0)).is_err(),
        "{unreachable} is bindable on this machine, so nothing here reaches the refusal"
    );

    for remembered in [None, Some(1024), Some(9999), Some(PREFERRED_PORT)] {
        let refused = dashboard::bind_ascending(unreachable, remembered)
            .expect_err("it bound an address this machine does not have");
        let mut must_name = vec![unreachable.to_string()];
        match remembered {
            Some(port) => must_name.extend([port.to_string(), "dashboard.port".to_string()]),
            None => must_name.extend([PREFERRED_PORT.to_string(), dashboard::LAST_ASCENDING_PORT.to_string()]),
        }
        for named in &must_name {
            assert!(
                refused.contains(named),
                "asked with {remembered:?} the refusal does not say {named}, so an \
                 operator is not told which address and which ports it asked for, and \
                 the remembered port, when there is one, is what a bookmark points at: \
                 {refused}"
            );
        }
        let twice = format!("on {PREFERRED_PORT}, on {PREFERRED_PORT}");
        assert!(
            !refused.contains(&twice),
            "asked with {remembered:?} the refusal names {PREFERRED_PORT} twice over, \
             so it reads as two attempts where there was one: {refused}"
        );
    }
}

#[test]
fn a_remembered_port_that_is_free_is_the_one_the_binder_takes() {
    let _only = only();
    let scouted = std::net::TcpListener::bind((LOOPBACK, 0)).expect("a port of this test's own");
    let remembered = scouted.local_addr().unwrap().port();
    let offered = dashboard::ports_to_try(None);
    assert!(
        !offered.contains(&remembered),
        "the port this test obtained, {remembered}, is one the binder would reach \
         without being told, so landing on it proves nothing: {offered:?}"
    );
    drop(scouted);

    let (listener, how) =
        dashboard::bind_ascending(LOOPBACK, Some(remembered)).expect("it binds somewhere");
    let landed = listener.local_addr().unwrap().port();
    assert_eq!(
        how,
        dashboard::Bound::Remembered,
        "the recorded port was free and the bind does not report it as the recorded one"
    );
    assert_eq!(
        landed, remembered,
        "the binder landed on {landed} rather than the remembered {remembered}, which \
         is what it must try first: every other port it would try is one it reaches \
         only after that one. Either it does not read its list from the head, or \
         something outside this test took {remembered} first"
    );
}

#[test]
fn the_walk_binds_the_address_it_is_given_and_not_another() {
    let _only = only();
    let mut measured = Vec::new();
    for address in [LOOPBACK, "127.0.0.2", "::1"] {
        let Ok(scouted) = std::net::TcpListener::bind((address, 0)) else {
            continue;
        };
        let port = scouted.local_addr().unwrap().port();
        drop(scouted);
        let Some(listener) = dashboard::bind_first_free(address, &[port]) else {
            panic!(
                "the walk bound nothing on {address} out of a list holding only {port}: \
                 either it does not bind the address it is given, or something outside \
                 this test took {port} after this test released it"
            );
        };
        let bound = listener.local_addr().unwrap();
        assert_eq!(
            bound.ip().to_string(),
            address,
            "the walk was given {address} and bound {} instead, so the address an \
             operator configures is not the address it is served on",
            bound.ip()
        );
        drop(listener);

        let listed = dashboard::ports_to_try(None);
        let mut withheld = Vec::with_capacity(listed.len());
        let mut refused_here: Vec<(u16, std::io::Error)> = Vec::new();
        for port in &listed {
            match std::net::TcpListener::bind((address, *port)) {
                Ok(listener) => withheld.push(listener),
                Err(err) => refused_here.push((*port, err)),
            }
        }
        let anywhere = dashboard::bind_any_port(address)
            .unwrap_or_else(|err| panic!("{address} binds and the fallback refused it: {err}"));
        let bound = anywhere.local_addr().unwrap();
        assert_eq!(
            bound.ip().to_string(),
            address,
            "the fallback was given {address} and bound {} instead, so the address an \
             operator configures is not the address it is served on when the ports it \
             offers are all taken",
            bound.ip()
        );
        let alongside = dashboard::bind_any_port(address).unwrap_or_else(|err| {
            panic!(
                "{address} binds and the fallback refused a second port while the first \
                 was held: {err}. Either it is asking for one fixed port rather than \
                 one of the kernel's choosing, or this machine has no second port to \
                 give it"
            )
        });
        drop(alongside);
        let chosen = anywhere.local_addr().unwrap().port();
        assert!(
            !listed.contains(&chosen),
            "it returned {chosen}, which is one of {listed:?}, the ports the ascending \
             bind offers before it reaches the fallback, so it is not asking for a port \
             of the kernel's choosing. This test holds {} of those on {address}, and \
             {refused_here:?} refused this test's own bind, so none of them was free \
             for the kernel to give",
            withheld.len()
        );
        drop(withheld);
        drop(anywhere);

        let (ascended, _) = dashboard::bind_ascending(address, Some(port)).unwrap_or_else(|err| {
            panic!("{address} binds and the ascending bind refused it: {err}")
        });
        let bound = ascended.local_addr().unwrap();
        assert_eq!(
            bound.ip().to_string(),
            address,
            "the ascending bind was given {address} and bound {} instead, so the address \
             an operator configures is not the address it is served on",
            bound.ip()
        );
        measured.push(address);
    }
    assert!(
        measured.len() >= 2,
        "{measured:?} is all this machine gave a port on, so nothing here shows the \
         address is read rather than fixed: there is no second loopback to compare \
         against"
    );
}

#[test]
fn a_remembered_port_is_tried_first_then_the_preferred_one_then_upwards() {
    let plain = dashboard::ports_to_try(None);
    assert_eq!(
        plain.first().copied(),
        Some(PREFERRED_PORT),
        "the binder tries {:?} before the port this project asks for",
        plain.first()
    );
    assert_eq!(plain.last().copied(), Some(dashboard::LAST_ASCENDING_PORT));
    assert!(
        plain.windows(2).all(|pair| pair[0] < pair[1]),
        "the ports are not tried in ascending order, so an operator whose \
         preferred port is busy cannot predict where the dashboard appears: {plain:?}"
    );

    let inside = PREFERRED_PORT + 3;
    let again = dashboard::ports_to_try(Some(inside));
    assert_eq!(
        again.first().copied(),
        Some(inside),
        "the port the operator was served on last time is not tried first, so the \
         address moves under a bookmark every time something else takes {PREFERRED_PORT}"
    );
    assert_eq!(again.get(1).copied(), Some(PREFERRED_PORT));
    assert_eq!(
        again.iter().filter(|port| **port == inside).count(),
        1,
        "a remembered port inside the ascending range is tried twice: {again:?}"
    );
    assert_eq!(again.len(), plain.len());
    assert_eq!(
        plain.len(),
        (dashboard::LAST_ASCENDING_PORT - PREFERRED_PORT + 1) as usize,
        "the ascending run offers {} ports where {} span {PREFERRED_PORT} to {}: \
         {plain:?}",
        plain.len(),
        dashboard::LAST_ASCENDING_PORT - PREFERRED_PORT + 1,
        dashboard::LAST_ASCENDING_PORT
    );

    let outside = dashboard::ports_to_try(Some(9999));
    assert_eq!(outside.first().copied(), Some(9999));
    assert_eq!(
        outside.len(),
        plain.len() + 1,
        "a remembered port outside the range replaced one inside it: {outside:?}"
    );
}

#[test]
fn the_walk_takes_the_first_port_of_its_list_that_is_free() {
    let _only = only();
    let own = || std::net::TcpListener::bind((LOOPBACK, 0)).expect("a port of this test's own");
    let mut opened = [own(), own(), own()];
    opened.sort_by_key(|held| std::cmp::Reverse(held.local_addr().unwrap().port()));
    let [ahead, first, second] = opened;
    let offered = [
        ahead.local_addr().unwrap().port(),
        first.local_addr().unwrap().port(),
        second.local_addr().unwrap().port(),
    ];
    let took = |what: &str, offered: &[u16; 3]| -> std::net::TcpListener {
        match dashboard::bind_first_free(LOOPBACK, offered) {
            Some(listener) => listener,
            None => panic!(
                "the walk bound none of {offered:?} with {what}: either it gave up before \
                 the end of the list it was given, or something outside this test took \
                 every port it had released"
            ),
        }
    };
    let landed = |listener: &std::net::TcpListener| listener.local_addr().unwrap().port();

    if let Some(anyway) = dashboard::bind_first_free(LOOPBACK, &offered) {
        panic!(
            "with every one of {offered:?} held by this test the walk bound {}, so \
             either it does not stop at the end of the list it is given, or it bound a \
             port this test is still holding",
            landed(&anyway)
        );
    }

    drop(first);
    drop(second);
    let past_one = took("the first of the three held", &offered);
    assert_eq!(
        landed(&past_one),
        offered[1],
        "the walk landed on {} rather than {}, which is the earliest of \
         them it could have: either it does not read that list in order, or something \
         outside this test took {} first",
        landed(&past_one),
        offered[1],
        offered[1]
    );

    let past_two = took("the first two of the three held", &offered);
    let only_free = offered[2];
    let reached = landed(&past_two);
    assert_eq!(
        reached, only_free,
        "the walk landed on {reached} rather than {only_free}, the only entry of \
         {offered:?} this test left free: it bound a port it was not given, because \
         this test holds the other two and anything outside it taking {only_free} \
         would have left the walk nothing to bind at all"
    );

    drop(ahead);
    drop(past_one);
    drop(past_two);
    let from_the_top = took("none of the three held", &offered);
    assert_eq!(
        landed(&from_the_top),
        offered[0],
        "the walk landed on {} rather than {}, which is the first entry \
         and free: either it passes over the head of the list, or something outside \
         this test took {} first",
        landed(&from_the_top),
        offered[0],
        offered[0]
    );
}

#[test]
fn host_and_origin_agree_on_what_loopback_means() {
    for good in [
        "127.0.0.1",
        "127.0.0.1:1776",
        "localhost",
        "localhost:1776",
        "[::1]",
        "[::1]:1776",
        "127.5.5.5",
    ] {
        assert!(
            dashboard::Reachable::default().admits_host(good),
            "{good} is loopback and was refused"
        );
    }
    for bad in [
        "attacker.example",
        "attacker.example:1776",
        "10.0.0.1",
        "0.0.0.0",
        "",
        "127.0.0.1.attacker.example",
    ] {
        assert!(
            !dashboard::Reachable::default().admits_host(bad),
            "{bad} is not loopback and was admitted"
        );
    }
    for good in [
        "http://127.0.0.1:1776",
        "http://localhost",
        "https://[::1]:1776",
    ] {
        assert!(
            dashboard::Reachable::default().admits_origin(good),
            "{good} is loopback and was refused"
        );
    }
    for bad in [
        "https://attacker.example",
        "null",
        "",
        "http://127.0.0.1.attacker.example",
        "http://localhost/path",
    ] {
        assert!(
            !dashboard::Reachable::default().admits_origin(bad),
            "{bad} is not loopback and was admitted"
        );
    }
}

#[test]
fn the_bundled_font_is_named_in_the_third_party_notices() {
    let notices = include_str!("../THIRD-PARTY-LICENSES");
    assert!(
        notices.contains("Cinzel"),
        "the binary carries a font the notices do not mention"
    );
    assert!(
        notices.contains("Copyright 2020 The Cinzel Project Authors"),
        "the font's license requires its copyright line reproduced, and it is absent"
    );
    assert!(
        notices.contains("SIL OPEN FONT LICENSE"),
        "the font's license text is not reproduced in the notices"
    );
}

#[test]
fn the_rpm_declares_the_font_license_alongside_the_projects_own() {
    let spec = include_str!("../packaging/build-rpm.sh");
    let line = spec
        .lines()
        .find(|line| line.starts_with("License:"))
        .expect("the rpm declares a license");
    assert!(
        line.contains("AGPL-3.0-only"),
        "the package does not declare AGPL-3.0-only, which is the project's own license: {line}"
    );
    assert!(
        line.contains("OFL-1.1"),
        "the package embeds an OFL font and declares only its own license: {line}"
    );
}

#[test]
fn the_live_address_names_the_bound_port_and_stops_naming_it_on_shutdown() {
    let only = only();
    let holder = std::net::TcpListener::bind((LOOPBACK, PREFERRED_PORT));
    let port = {
        let s = serving(only);
        let live = dashboard::serving_at().expect("an address is published while serving");
        assert_eq!(
            live.serving_url(),
            format!("http://{}:{}/", live.bind, live.port),
            "the published address is not built from the published bind and port"
        );
        assert_eq!(
            live.port, s.port,
            "the published port is not the port the listener actually bound. An \
             operator whose preferred port was busy would be sent to a port \
             nothing is listening on, which is the whole reason this is \
             published rather than read from config"
        );
        assert_eq!(live.serving_url(), s.browser_address());
        s.port
    };
    let after = dashboard::serving_at();
    assert!(
        !after.is_some_and(|live| live.port == port),
        "the address still names port {port} after that server shut down, so the \
         command would send an operator to a closed door"
    );
    drop(holder);
}

#[test]
fn an_absent_header_cannot_be_imitated_by_a_caller() {
    let absent = dashboard::for_the_log(None);
    let imitation = dashboard::for_the_log(Some("<no header>"));
    assert_ne!(
        absent, imitation,
        "a caller who sends this value produces the same log line as sending \
         nothing, so the log cannot tell the two apart"
    );
    for forgery in ["absent", "none", "<no header>", ""] {
        assert_ne!(
            dashboard::for_the_log(Some(forgery)),
            absent,
            "the value {forgery:?} imitates the absent marker"
        );
    }
}

#[test]
fn a_long_header_cannot_fill_the_log_with_one_request() {
    let huge = "a".repeat(8000);
    let line = dashboard::for_the_log(Some(&huge));
    assert!(
        line.len() < 400,
        "one refused request put {} characters into a single log line",
        line.len()
    );
    assert!(
        line.contains("more byte"),
        "the line was truncated without saying so: {line}"
    );
}

#[test]
fn truncation_never_splits_a_character() {
    let wide = format!("a{}", "é".repeat(400));
    let line = dashboard::for_the_log(Some(&wide));
    assert!(line.contains("more byte"), "{line}");
    assert!(!line.is_empty());
}

#[test]
fn a_server_lets_go_of_its_port_on_every_loopback_this_machine_has() {
    let _only = only();
    let mut measured = Vec::new();
    for address in [LOOPBACK, "::1"] {
        if std::net::TcpListener::bind((address, 0)).is_err() {
            continue;
        }
        let port = {
            let server = dashboard::serve(address, Some(0), log(), None).unwrap_or_else(|err| {
                panic!("{address} binds and the dashboard refused it: {err}")
            });
            server.port
        };
        let mut freed = false;
        for _ in 0..100 {
            if std::net::TcpListener::bind((address, port)).is_ok() {
                freed = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(
            freed,
            "the listener on {address}:{port} is still held two seconds after the server \
             was dropped, so the thread accepting on it never woke"
        );
        measured.push(address);
    }
    assert!(
        !measured.is_empty(),
        "no loopback address on this machine could be bound, so nothing here was measured"
    );
    if measured.contains(&"::1") {
        let mut separate = false;
        for _ in 0..20 {
            let held = std::net::TcpListener::bind(("::1", 0)).expect("a v6 loopback listener");
            let port = held.local_addr().unwrap().port();
            let Ok(open) = std::net::TcpStream::connect((LOOPBACK, port)) else {
                separate = true;
                break;
            };
            held.set_nonblocking(true).expect("a listener that can be asked");
            let until = std::time::Instant::now() + std::time::Duration::from_millis(200);
            let mut arrived = false;
            while std::time::Instant::now() < until {
                match held.accept() {
                    Ok(_) => {
                        arrived = true;
                        break;
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
            drop(open);
            assert!(
                !arrived,
                "a connection to {LOOPBACK}:{port} was accepted by a listener bound only \
                 on ::1, so waking the accept loop through a fixed v4 address would work \
                 by accident and this measures nothing"
            );
        }
        assert!(
            separate,
            "every port tried was already held on {LOOPBACK} by something else on this \
             machine, so whether the two loopback families are separate was not measured"
        );
    }
}

fn copyright_claims(text: &str) -> Vec<String> {
    const MARKER: &str = "Copyright";
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find(MARKER) {
        let tail = &rest[at..];
        let mut run = String::new();
        for ch in tail.chars().take(70) {
            if matches!(ch, '"' | '\'' | '`' | '\\') || ch.is_control() {
                break;
            }
            run.push(ch);
        }
        let claim = run.trim_end_matches([' ', '.', ',', ';']).to_string();
        let marks_a_claim = claim[MARKER.len()..]
            .split_whitespace()
            .next()
            .is_some_and(|next| {
                next.starts_with(|c: char| c.is_ascii_digit())
                    || next.eq_ignore_ascii_case("(c)")
                    || next.starts_with('\u{a9}')
            });
        if marks_a_claim {
            out.push(claim);
        }
        rest = &tail[MARKER.len()..];
    }
    out.sort();
    out.dedup();
    out
}

#[test]
fn every_copyright_an_embedded_asset_carries_is_reproduced_in_the_notices() {
    let notices = include_str!("../THIRD-PARTY-LICENSES");
    let mut carrying: Vec<&str> = Vec::new();
    for asset in dashboard::ASSETS {
        let text = String::from_utf8_lossy(asset.bytes);
        for claim in copyright_claims(&text) {
            carrying.push(asset.path);
            assert!(
                notices.contains(&claim),
                "{} is compiled into the binary and carries `{claim}`, and the \
                 third-party notices the packages install do not reproduce it. \
                 Whoever holds that copyright requires their notice to travel \
                 with anything that ships their code. Add it to BUNDLED_ASSETS \
                 in ops/gen_third_party_licenses.py and regenerate.",
                asset.path
            );
        }
    }
    carrying.sort();
    carrying.dedup();
    assert!(
        carrying.iter().any(|path| path.ends_with(".js")),
        "no javascript the binary embeds carries a copyright claim this read, and \
         the bundle is built from somebody else's runtime. The two license texts \
         beside it carry claims of their own, so a count alone stays green while \
         the bundle goes unread. Found in: {carrying:?}"
    );
    assert!(
        carrying.len() >= 2,
        "claims were found in only {} embedded asset. This says the loop reached \
         some bytes; it is not a measure of how much of the binary is accounted \
         for, and it cannot see a dependency that carries no claim at all. \
         Found in: {carrying:?}",
        carrying.len()
    );
}

#[test]
fn a_claim_is_read_out_of_minified_text_with_no_line_to_end_it() {
    let minified = format!(
        "a=1,b={:?},c=2",
        "Copyright (c) Somebody, Inc. and affiliates."
    );
    assert_eq!(
        copyright_claims(&minified),
        vec!["Copyright (c) Somebody, Inc. and affiliates".to_string()],
        "a claim inside one long minified line is not read out of it, which is the \
         only shape a bundled claim ever has"
    );
    for not_a_claim in [
        "the word Copyright on its own",
        "the Copyright Holder(s) of the Font Software",
        "Copyright and related rights are described below",
    ] {
        assert!(
            copyright_claims(not_a_claim).is_empty(),
            "`{not_a_claim}` is read as a copyright claim, so the gate would demand \
             the notices reproduce a sentence nobody owns"
        );
    }
    for claim in [
        "Copyright 2020 The Cinzel Project Authors",
        "Copyright \u{a9} 2024 Somebody",
    ] {
        assert_eq!(
            copyright_claims(claim).len(),
            1,
            "`{claim}` is a copyright claim and is not read as one"
        );
    }
}

#[test]
fn the_two_servers_answer_an_absent_origin_differently_and_the_token_is_why() {
    assert!(
        resolute::mcp::net::origin_allowed(&[], None),
        "the MCP server refuses a request carrying no Origin, which is every client \
         that is not a browser: a command line, a bridge, a script"
    );
    assert!(
        resolute::mcp::net::origin_allowed(&["https://app.example.com".to_string()], None),
        "configuring an allowlist turned the absent case into a refusal, so setting \
         one locks out every non-browser client"
    );

    assert!(
        matches!(
            dashboard::decide("GET", "/", Some("127.0.0.1:1776"), None, true,),
            dashboard::Verdict::RefusedOrigin
        ),
        "the dashboard admits a websocket upgrade carrying no Origin"
    );

    let layout = resolute::storage::Layout::at(origin_home());
    let registry = resolute::daemon::registry::Registry::new(
        layout.root().to_path_buf(),
        resolute::daemon::perm::Broker::new(),
    );
    let provider = std::sync::Arc::new(resolute::mcp::provider::Provider::new(
        registry,
        layout,
        resolute::mcp::provider::Settings::default(),
    ));
    for reachable in resolute::mcp::TRANSPORTS
        .iter()
        .filter(|transport| **transport != resolute::mcp::Transport::Stdio)
    {
        let client = provider.connect(*reachable);
        let answered = provider.handle(
            &client,
            &resolute::mcp::rpc::Request {
                id: Some(serde_json::json!(1)),
                method: "tools/list".to_string(),
                params: serde_json::Map::new(),
            },
        );
        let answered = answered.expect("a reply");
        let frame = answered.value();
        assert!(
            frame["error"]["message"]
                .as_str()
                .is_some_and(|said| said.contains("Not authenticated")),
            "a client reaching the MCP server over `{}` without presenting a token was \
             answered rather than refused. The absent Origin above is admitted because \
             this refusal stands behind it; without it the Origin check is that \
             transport's only check on the request itself and has to refuse an absent \
             header the way the dashboard does. It answered with `{}`.",
            reachable.as_str(),
            frame
                .get("error")
                .and_then(|error| error.get("message"))
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| "a result rather than an error".to_string())
        );
        assert_eq!(
            answered.error_code(),
            Some(resolute::mcp::rpc::code::UNAUTHORIZED),
            "`{}` refused in words a reader recognizes and under a code a client does \
             not, so a caller keying on the code is not told it must authenticate",
            reachable.as_str()
        );
        provider.disconnect(&client);
    }
}

fn repository_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate sits two directories below the repository root")
        .to_path_buf()
}

fn files_under(dir: &std::path::Path, root: &std::path::Path, out: &mut Vec<String>) {
    for entry in reads::absent_or_list(dir) {
        let path = entry.path();
        if path.is_dir() {
            files_under(&path, root, out);
            continue;
        }
        if let Ok(rel) = path.strip_prefix(root) {
            out.push(format!("/{}", rel.to_string_lossy().replace('\\', "/")));
        }
    }
}

#[test]
fn the_table_of_embedded_assets_and_the_bundle_on_disk_name_the_same_files() {
    let bundle = repository_root().join("crates/resolute/assets/dashboard");
    let mut on_disk = Vec::new();
    files_under(&bundle, &bundle, &mut on_disk);
    on_disk.sort();
    assert!(
        !on_disk.is_empty(),
        "{} holds no files, so this comparison measures nothing",
        bundle.display()
    );

    let mut served: Vec<String> = dashboard::ASSETS
        .iter()
        .map(|asset| match asset.path {
            "/" => "/index.html".to_string(),
            other => other.to_string(),
        })
        .collect();
    served.sort();
    served.dedup();

    for file in &on_disk {
        assert!(
            served.contains(file),
            "the bundle carries {file} and no entry of the embedded table serves it, so \
             the build produced a file the binary cannot hand to a browser. Every file \
             the dashboard build writes is either served or is not built."
        );
    }
    for path in &served {
        assert!(
            on_disk.contains(path),
            "the embedded table serves {path} and the bundle on disk has no such file"
        );
    }
}

#[test]
fn every_asset_the_page_asks_for_is_one_the_server_answers() {
    let page = dashboard::asset_for("/").expect("the page is embedded");
    let html = String::from_utf8_lossy(page.bytes).to_string();

    let mut asked = Vec::new();
    for attribute in ["src=\"", "href=\""] {
        let mut rest = html.as_str();
        while let Some(at) = rest.find(attribute) {
            let tail = &rest[at + attribute.len()..];
            let Some(end) = tail.find('"') else { break };
            asked.push(tail[..end].to_string());
            rest = &tail[end..];
        }
    }
    assert!(
        asked.iter().any(|url| url.ends_with(".js")),
        "the page names no script, so the read found nothing and this proves nothing: {asked:?}"
    );
    assert!(
        asked.iter().any(|url| url.ends_with(".css")),
        "the page names no stylesheet: {asked:?}"
    );

    for url in asked.iter().filter(|url| !url.starts_with("data:")) {
        let path = url.strip_prefix('.').unwrap_or(url);
        assert!(
            dashboard::asset_for(path).is_some(),
            "the page asks the server for `{url}` and the embedded table has no entry \
             for it, so the browser is served a page whose own assets answer 404. The \
             build renamed a file and the table was not rebuilt with it."
        );
    }
}

#[test]
fn the_source_the_embedded_bundle_is_built_from_travels_with_it() {
    let root = repository_root();
    for required in [
        "dashboard/package.json",
        "dashboard/package-lock.json",
        "dashboard/index.html",
        "dashboard/src/main.tsx",
        "dashboard/vite.config.ts",
    ] {
        assert!(
            !reads::absent_or_read(&root.join(required)).is_empty(),
            "{required} is not in the repository, or is empty. The binary embeds a \
             compiled bundle, so whoever receives the binary is owed the source it \
             was compiled from."
        );
    }

    let release = reads::must_read(&root.join("crates/resolute/ops/build-release.sh"));
    assert!(
        release.contains("build-dashboard.sh"),
        "the release build does not run the dashboard build, so a release could embed \
         a bundle no committed source produces"
    );
    assert!(
        !reads::absent_or_read(&root.join("crates/resolute/ops/build-dashboard.sh")).is_empty(),
        "the release script calls a dashboard build that is not in the repository"
    );
}

fn a_surface() -> (Arc<resolute::daemon::browser::Surface>, String) {
    a_surface_holding(resolute::daemon::browser::UNREACHED_GRACE)
}

fn a_surface_holding(grace: std::time::Duration) -> (Arc<resolute::daemon::browser::Surface>, String) {
    let home = resolute::storage::scratch::root().join(format!(
        "dashboard-api-{}-{:?}-{}",
        std::process::id(),
        std::thread::current().id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&home).expect("a home for the surface");
    processes::scratch_until_thread_exit(home.clone());
    let layout = resolute::storage::Layout::at(&home);
    let registry = resolute::daemon::registry::Registry::new(
        layout.root().to_path_buf(),
        resolute::daemon::perm::Broker::new(),
    );
    let mcp = Arc::new(resolute::mcp::listen::Control::new(
        registry.clone(),
        resolute::storage::Layout::at(&home),
        resolute::mcp::provider::Settings::default(),
        resolute::storage::perms::Policy::default(),
    ));
    let stores = Arc::new(resolute::storage::stores::Roots::under_home(&layout));
    stores.ensure().expect("the stores");
    let launch = resolute::daemon::browser::mint().expect("a launch token");
    let surface = Arc::new(resolute::daemon::browser::Surface {
        registry,
        mcp,
        stores,
        policy: resolute::storage::perms::Policy::default(),
        access: std::sync::Arc::new(resolute::daemon::browser::Access::new(
            launch.clone(),
            grace,
        )),
    });
    (surface, launch)
}

struct Answering {
    server: dashboard::Server,
    launch: String,
    surface: Arc<resolute::daemon::browser::Surface>,
    _only: std::sync::MutexGuard<'static, ()>,
}

fn answering() -> Answering {
    answering_holding(resolute::daemon::browser::UNREACHED_GRACE)
}

fn answering_holding(grace: std::time::Duration) -> Answering {
    let only = only();
    let (surface, launch) = a_surface_holding(grace);
    let server = dashboard::serve(LOOPBACK, Some(0), log(), Some(Arc::clone(&surface)))
        .expect("the dashboard serves");
    Answering {
        server,
        launch,
        surface,
        _only: only,
    }
}

fn post(port: u16, path: &str, token: Option<&str>, body: &str) -> String {
    let mut raw = format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\n",
        body.len()
    );
    if let Some(token) = token {
        raw.push_str(&format!("X-Resolute-Token: {token}\r\n"));
    }
    raw.push_str("Connection: close\r\n\r\n");
    raw.push_str(body);
    let answer = request(port, &raw);
    if path == "/api/hello" && status(&answer).contains("200") {
        let address = format!("127.0.0.1:{port}");
        dashboard_password::unlock(&address,&address,&json_of(&answer));
    }
    answer
}

fn body_of(response: &str) -> String {
    match response.split_once("\r\n\r\n") {
        Some((_, body)) => body.to_string(),
        None => String::new(),
    }
}

fn json_of(response: &str) -> serde_json::Value {
    serde_json::from_str(&body_of(response)).unwrap_or_else(|err| {
        panic!("the daemon answered something that is not JSON: {err}\n{response}")
    })
}

fn a_token(live: &Answering) -> String {
    let answered = post(
        live.server.port,
        "/api/hello",
        None,
        &serde_json::json!({ "launch": live.launch }).to_string(),
    );
    assert!(
        status(&answered).contains("200"),
        "the launch token was refused: {answered}"
    );
    json_of(&answered)["token"]
        .as_str()
        .expect("a token")
        .to_string()
}

#[test]
fn the_session_token_is_a_bearer_any_caller_the_server_answers_may_reuse() {
    let live = answering();
    let token = a_token(&live);

    for attempt in 1..=3 {
        let raw = format!(
            "POST /api/call HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://localhost:{port}\r\nX-Resolute-Token: {token}\r\n\
             Content-Type: application/json\r\nContent-Length: 18\r\nConnection: close\r\n\r\n\
             {{\"type\":\"version\"}}",
            port = live.server.port
        );
        let answered = request(live.server.port, &raw);
        assert!(
            status(&answered).contains("200"),
            "attempt {attempt} with the same token was refused. The token is a bearer \
             any caller that can reach this server may present, for as long as the page \
             keeps using it, with an accepted Origin header. Binding it to one caller \
             would refuse the second tab and every request a page makes after the \
             first: {answered}"
        );
    }

    let elsewhere = format!(
        "POST /api/call HTTP/1.1\r\nHost: example.com:{}\r\nX-Resolute-Token: {token}\r\n\
         Content-Type: application/json\r\nContent-Length: 18\r\nConnection: close\r\n\r\n\
         {{\"type\":\"version\"}}",
        live.server.port
    );
    let refused = request(live.server.port, &elsewhere);
    assert!(
        status(&refused).contains("403"),
        "a request naming a host this server does not answer to was not refused, so the \
         reuse above is bounded by nothing: the address the server answers on is what \
         decides who may present the token: {refused}"
    );
}

#[test]
fn a_page_with_no_token_reaches_no_operator_data() {
    let live = answering();
    for (path, method) in [
        ("/api/call", "POST"),
        ("/api/stream", "GET"),
        ("/api/bye", "POST"),
    ] {
        let raw = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://localhost:{port}\r\nContent-Length: 0\r\n\
             Connection: close\r\n\r\n",
            port = live.server.port
        );
        let answered = request(live.server.port, &raw);
        assert!(
            status(&answered).contains("401"),
            "{path} answered a request carrying no token: {answered}"
        );
        assert!(
            body_of(&answered).contains("resolute dashboard"),
            "{path} refused without naming the command that prints a fresh link: {answered}"
        );
    }
}

#[test]
fn an_answer_sent_before_the_request_body_was_read_still_reaches_the_page() {
    let live = answering();
    let body = "x".repeat(4096);
    for path in ["/api/call", "/api/bye"] {
        let raw = format!(
            "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://localhost:{port}\r\nContent-Length: {length}\r\n\
             Connection: close\r\n\r\n{body}",
            port = live.server.port,
            length = body.len()
        );
        let mut stream = TcpStream::connect((LOOPBACK, live.server.port)).expect("the dashboard is listening");
        stream.set_read_timeout(Some(ANSWER_DEADLINE)).expect("a deadline on the read");
        stream.write_all(raw.as_bytes()).expect("write");
        std::thread::sleep(std::time::Duration::from_millis(300));
        let mut out = Vec::new();
        let read = stream.read_to_end(&mut out);
        let answered = String::from_utf8_lossy(&out);
        assert!(
            read.is_ok() && status(&answered).contains("401"),
            "{path} closed with the request body unread, so the connection was reset and the \
             page lost the answer: {read:?} {answered}"
        );
    }
}

#[test]
fn a_launch_token_that_is_not_the_one_the_daemon_minted_is_refused() {
    let live = answering();
    for wrong in [
        String::new(),
        "0".repeat(64),
        live.launch.clone() + "0",
        live.launch[1..].to_string(),
    ] {
        let answered = post(
            live.server.port,
            "/api/hello",
            None,
            &serde_json::json!({ "launch": wrong }).to_string(),
        );
        assert!(
            status(&answered).contains("403"),
            "a launch token the daemon never minted was exchanged: {answered}"
        );
    }
    let after = post(
        live.server.port,
        "/api/hello",
        None,
        &serde_json::json!({ "launch": live.launch }).to_string(),
    );
    assert!(
        status(&after).contains("200"),
        "the daemon refused the launch token it minted, after refusing tokens it did \
         not. Every refusal kept a connection, and enough of them shut the operator \
         out of their own dashboard: {after}"
    );
}

#[test]
fn a_refused_exchange_costs_the_operator_none_of_the_pages_they_may_open() {
    let live = answering();
    let wrong = "0".repeat(64);
    for _ in 0..(resolute::daemon::browser::MOST_BROWSERS * 2) {
        let answered = post(
            live.server.port,
            "/api/hello",
            None,
            &serde_json::json!({ "launch": wrong }).to_string(),
        );
        assert!(status(&answered).contains("403"), "{answered}");
    }
    let mine = post(
        live.server.port,
        "/api/hello",
        None,
        &serde_json::json!({ "launch": live.launch }).to_string(),
    );
    assert!(
        status(&mine).contains("200"),
        "guessing at the launch token filled every page the daemon will hold, so a \
         caller who cannot authenticate can lock out the operator who can: {mine}"
    );
}

#[test]
fn the_launch_token_is_exchanged_for_one_that_reaches_the_daemon() {
    let live = answering();
    let token = a_token(&live);
    assert_ne!(
        token, live.launch,
        "the daemon handed back the launch token itself, so the fragment in the address \
         bar and the credential this page holds are the same secret"
    );

    let answered = post(
        live.server.port,
        "/api/call",
        Some(&token),
        &serde_json::json!({ "type": "list", "all": true }).to_string(),
    );
    assert!(
        status(&answered).contains("200"),
        "a token the daemon minted did not reach it: {answered}"
    );
    let messages = json_of(&answered)["messages"].clone();
    assert!(
        messages[0]["type"] == "reply",
        "the daemon answered a session listing with something else: {messages}"
    );
    assert!(
        messages[0]["data"]["sessions"].is_array(),
        "the reply carries no session list: {messages}"
    );
}

#[test]
fn a_token_from_one_daemon_is_not_a_token_for_another() {
    let live = answering();
    let token = a_token(&live);
    let mine = post(
        live.server.port,
        "/api/call",
        Some(&token),
        &serde_json::json!({ "type": "list", "all": true }).to_string(),
    );
    assert!(status(&mine).contains("200"), "{mine}");

    let (other, launch) = a_surface();
    let theirs = other
        .access
        .exchange_launch_token(&launch, String::new())
        .expect("the other daemon mints one");
    assert!(
        other.access.find(&theirs).is_some(),
        "the other daemon does not admit its own token, so it holds no connection and \
         refusing mine below would prove nothing"
    );
    assert!(
        other.access.find(&token).is_none(),
        "a token minted by one daemon is admitted by another"
    );
    assert!(
        live.surface.access.find(&theirs).is_none(),
        "a token minted by the other daemon is admitted by this one"
    );
}

#[test]
fn a_cross_origin_page_cannot_reach_the_api_and_cannot_ask_to() {
    let live = answering();
    let token = a_token(&live);

    let raw = format!(
        "POST /api/call HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: https://example.com\r\n\
         X-Resolute-Token: {token}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}",
        live.server.port
    );
    let answered = request(live.server.port, &raw);
    assert!(
        status(&answered).contains("403"),
        "a page on another origin reached the api with a token it should not have: {answered}"
    );

    let preflight = format!(
        "OPTIONS /api/call HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\
         Access-Control-Request-Method: POST\r\n\
         Access-Control-Request-Headers: x-resolute-token\r\nConnection: close\r\n\r\n",
        live.server.port
    );
    let asked = request(live.server.port, &preflight);
    assert!(
        status(&asked).contains("405"),
        "the daemon answered a cross-origin preflight, so a page on another origin can \
         ask permission to send the token header: {asked}"
    );
    assert!(
        !asked.to_ascii_lowercase().contains("access-control-allow"),
        "the daemon returned a CORS allowance: {asked}"
    );
}

#[test]
fn a_rebinding_host_reaches_no_api_route_either() {
    let live = answering();
    let token = a_token(&live);
    let raw = format!(
        "POST /api/call HTTP/1.1\r\nHost: attacker.example\r\n\
         X-Resolute-Token: {token}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}",
    );
    let answered = request(live.server.port, &raw);
    assert!(
        status(&answered).contains("403"),
        "a request whose Host is a name that resolved to loopback reached the api: {answered}"
    );
}

#[test]
fn the_launch_token_is_in_what_the_command_prints_and_not_in_the_bare_address() {
    let live = answering();
    let serving = dashboard::serving_at().expect("the live address");
    assert!(
        !serving.serving_url().contains(&live.launch),
        "the address the daemon writes to its log carries the launch token, so the \
         token is readable by anything that can read the log"
    );
    let printed = serving.launch_url();
    let token = printed.split_once("#t=").map(|(_, token)| token.to_string()).unwrap_or_default();
    assert!(
        !token.is_empty() && !serving.serving_url().contains(&token),
        "the address the operator's own command prints carries no launch token, so \
         opening it cannot authorize the page: {printed}"
    );
    let answered = post(
        live.server.port,
        "/api/hello",
        None,
        &serde_json::json!({ "launch": token }).to_string(),
    );
    assert!(
        status(&answered).contains("200"),
        "the launch address the command printed did not authorize a page: {answered}"
    );
    assert!(
        serving.launch_url().starts_with(&serving.serving_url()),
        "the launch address is not the serving address with the token on the end: {}",
        serving.launch_url()
    );
    assert!(
        serving.launch_url().contains('#'),
        "the token is not in a fragment, so it is sent to the server on every request \
         and lands in anything that logs a request line: {}",
        serving.launch_url()
    );
}

#[test]
fn a_second_stream_on_one_token_is_refused_rather_than_splitting_the_messages() {
    let live = answering();
    let token = a_token(&live);
    let browser = live
        .surface
        .access
        .find(&token)
        .expect("the browser the token names");
    assert!(browser.claim_the_stream(), "the first reader was refused");

    let raw = format!(
        "GET /api/stream HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\
         X-Resolute-Token: {token}\r\nConnection: close\r\n\r\n",
        live.server.port
    );
    let answered = request(live.server.port, &raw);
    assert!(
        status(&answered).contains("409"),
        "a second stream on one token was opened, so two readers would each take half \
         the messages the daemon sends: {answered}"
    );
    browser.release_the_stream();
}

#[test]
fn a_daemon_that_owns_no_sessions_says_so_rather_than_answering_with_nothing() {
    let _only = only();
    let server = dashboard::serve(LOOPBACK, Some(0), log(), None).expect("the dashboard serves");
    let answered = post(server.port, "/api/hello", None, "{\"launch\":\"x\"}");
    assert!(
        status(&answered).contains("503"),
        "a dashboard with nothing behind it answered as though it had something: {answered}"
    );
    assert!(
        body_of(&answered).contains("resolute daemon start"),
        "the refusal does not name what an operator does about it: {answered}"
    );
}

#[test]
fn every_route_the_page_calls_is_a_route_the_server_declares() {
    let bundle = repository_root().join("crates/resolute/assets/dashboard/assets/index.js");
    let script = reads::must_read(&bundle);
    let declared: Vec<&str> = dashboard::ROUTES
        .iter()
        .map(|route| route.as_str())
        .collect();

    let mut asked: Vec<String> = Vec::new();
    let mut rest = script.as_str();
    while let Some(at) = rest.find("\"/api/") {
        let tail = &rest[at + 1..];
        let Some(end) = tail.find('"') else { break };
        asked.push(tail[..end].split('?').next().unwrap_or_default().to_string());
        rest = &tail[end..];
    }
    assert!(
        !asked.is_empty(),
        "the compiled page names no route at all, so it cannot be reaching the daemon \
         and this comparison measures nothing"
    );
    for route in &asked {
        assert!(
            declared.contains(&route.as_str()),
            "the page calls `{route}` and the server declares no such route, so that \
             click answers 404. The server declares {declared:?}"
        );
    }
    for route in &declared {
        assert!(
            asked.iter().any(|named| named == route),
            "the server declares `{route}` and nothing in the page ever calls it"
        );
    }
}

#[test]
fn a_page_that_falls_behind_is_cut_off_rather_than_queued_without_a_bound() {
    let outbox = resolute::daemon::browser::Outbox::default();
    for _ in 0..(resolute::daemon::browser::OUTBOX_LIMIT + 50) {
        outbox.push("{\"type\":\"state\"}\n".to_string());
    }
    let said = outbox
        .take_line(std::time::Duration::from_millis(0))
        .expect("the reader is told something");
    assert!(
        said.contains("behind"),
        "the reader is cut off without being told why: {said}"
    );
    assert!(
        outbox
            .take_line(std::time::Duration::from_millis(0))
            .is_none(),
        "the queue grew past its own limit and stayed open, so a page that stopped \
         reading would grow the daemon's memory for as long as it stayed open"
    );
}

#[test]
fn an_answer_goes_to_the_caller_and_everything_else_goes_to_the_stream() {
    let live = answering();
    let token = a_token(&live);
    let browser = live
        .surface
        .access
        .find(&token)
        .expect("the browser the token names");

    let answered = live
        .surface
        .handle_one_message(&browser, "{\"type\":\"list\",\"all\":true}");
    let messages = answered["messages"]
        .as_array()
        .expect("the messages the call answered with");
    assert_eq!(
        messages.len(),
        1,
        "a session listing answered with {} message(s): {answered}",
        messages.len()
    );
    assert_eq!(messages[0]["type"], "reply");
    let queued = browser
        .outbox()
        .take_line(std::time::Duration::from_millis(0))
        .expect("an open stream answers a quiet moment rather than ending");
    assert!(
        queued.is_empty(),
        "the reply to a call was ALSO queued for the stream, so the page receives it \
         twice and acts on it twice: {queued}"
    );

    let sink: Arc<dyn resolute::daemon::registry::Sink> =
        Arc::clone(&browser.sink) as Arc<dyn resolute::daemon::registry::Sink>;
    sink.send(&resolute::daemon::protocol::ServerMessage::State {
        session_id: "s-probe".to_string(),
        state: "running".to_string(),
    });
    let carried = browser
        .outbox()
        .take_line(std::time::Duration::from_millis(0))
        .expect("the state change reached the stream");
    assert!(
        carried.contains("s-probe"),
        "a session's state change did not reach the stream: {carried}"
    );

    let second = live
        .surface
        .handle_one_message(&browser, "{\"type\":\"list\",\"all\":true}");
    let after = second["messages"]
        .as_array()
        .expect("the messages the second call answered with");
    assert_eq!(
        after.len(),
        1,
        "an unsolicited message was folded into the answer to the next call the page \
         happened to make: {second}"
    );
    assert!(
        !second.to_string().contains("s-probe"),
        "a session's own traffic was handed back as the answer to a listing: {second}"
    );
}

#[test]
fn the_sink_a_session_keeps_is_the_one_the_page_reads() {
    let live = answering();
    let token = a_token(&live);
    let browser = live
        .surface
        .access
        .find(&token)
        .expect("the browser the token names");

    let held: Arc<dyn resolute::daemon::registry::Sink> =
        Arc::clone(&browser.sink) as Arc<dyn resolute::daemon::registry::Sink>;
    live.surface
        .handle_one_message(&browser, "{\"type\":\"list\",\"all\":true}");

    held.send(&resolute::daemon::protocol::ServerMessage::Output {
        session_id: "s-probe".to_string(),
        bytes: b"printed".to_vec(),
    });
    let carried = browser
        .outbox()
        .take_line(std::time::Duration::from_millis(0))
        .expect("output written after the call still reaches the page");
    assert!(
        carried.contains("output"),
        "the sink a session was handed stopped reaching the page once the call that \
         registered it returned, so everything the session printed afterwards went \
         nowhere: {carried}"
    );
}

#[test]
fn the_pages_one_daemon_holds_at_once_have_a_ceiling_that_says_so() {
    let live = answering_holding(std::time::Duration::from_secs(3600));
    let mut minted = Vec::new();
    for _ in 0..resolute::daemon::browser::MOST_BROWSERS {
        let answered = post(
            live.server.port,
            "/api/hello",
            None,
            &serde_json::json!({ "launch": live.surface.access.launch_token() }).to_string(),
        );
        assert!(
            status(&answered).contains("200"),
            "the daemon refused page {} of the {} it says it holds: {answered}",
            minted.len() + 1,
            resolute::daemon::browser::MOST_BROWSERS
        );
        minted.push(json_of(&answered)["token"].as_str().unwrap().to_string());
    }

    let over = post(
        live.server.port,
        "/api/hello",
        None,
        &serde_json::json!({ "launch": live.surface.access.launch_token() }).to_string(),
    );
    assert!(
        status(&over).contains("403"),
        "the daemon kept minting connections past the ceiling it declares, so a page \
         reopened often enough grows its memory for as long as it runs: {over}"
    );
    assert!(
        body_of(&over).contains("closing one clears a place"),
        "the refusal does not say what an operator does about it: {over}"
    );
    assert!(
        body_of(&over).contains("waiting a moment"),
        "the refusal tells an operator to act when the daemon clears this on its own, \
         so a page refused for a moment is shut out by its own copy: {over}"
    );
    assert_eq!(
        json_of(&over)["again"], serde_json::json!(true),
        "the daemon refuses a page for a reason that clears on its own and does not \
         say so, so the page cannot tell it from a launch link that will never work \
         again: {over}"
    );

    for token in &minted {
        assert!(
            live.surface.access.find(token).is_some(),
            "a page the daemon admitted was dropped to make room for one it refused"
        );
    }
}

const KEPT_WHERE_ANOTHER_PORT_READS_IT: &[&str] = &[
    "localStorage",
    "sessionStorage",
    "document.cookie",
    "indexedDB",
];

fn front_end_sources() -> Vec<(String, String)> {
    let root = repository_root().join("dashboard/src");
    let mut named = Vec::new();
    files_under(&root, &root, &mut named);
    let mut out = Vec::new();
    for rel in named {
        if !rel.ends_with(".ts") && !rel.ends_with(".tsx") {
            continue;
        }
        let path = root.join(rel.trim_start_matches('/'));
        out.push((rel, reads::must_read(&path)));
    }
    assert!(
        out.len() > 20,
        "the walk read {} front-end source file(s), so a token kept in the wrong \
         place would go unread",
        out.len()
    );
    out
}

const A_PAIRED_DEVICE_KEEPS_ITS_SECRET: (&str, &str, &str) = (
    "/deviceSecret.ts",
    "localStorage",
    "a paired device keeps the secret it signs in with, and nothing else, in storage \
     kept apart by origin, port included; the daemon refuses to pair a page on a \
     loopback address by a code, and a page it pairs through a printed link keeps a \
     sign-in key and never this secret, so no other service on this host shares that origin",
);

const A_PAIRED_DEVICE_KEEPS_ITS_SIGN_IN_KEY: (&str, &str, &str) = (
    "/deviceSecret.ts",
    "indexedDB",
    "in a secure context a paired device keeps its sign-in key as a non-extractable \
     WebCrypto key, which the browser signs with and never hands out, and only its \
     public half beside it",
);

const THE_KEY_SHELF: (&str, &str, &str) = (
    "/keyShelf.ts",
    "indexedDB",
    "the shelf opens the browser's key store for the module above and holds \
     nothing of its own",
);

const KEPT_BY_A_PAIRED_DEVICE: &[(&str, &str, &str)] = &[A_PAIRED_DEVICE_KEEPS_ITS_SECRET, A_PAIRED_DEVICE_KEEPS_ITS_SIGN_IN_KEY, THE_KEY_SHELF];

fn holds_the_token_elsewhere(files: &[(String, String)]) -> Vec<String> {
    let mut out = Vec::new();
    for (rel, source) in files {
        for held in KEPT_WHERE_ANOTHER_PORT_READS_IT {
            if KEPT_BY_A_PAIRED_DEVICE.iter().any(|(excused, kept, _)| rel.ends_with(excused) && held == kept && !source.contains("token")) {
                continue;
            }
            if source.contains(held) {
                out.push(format!("{rel}: {held}"));
            }
        }
    }
    out
}

#[test]
fn control_the_device_secret_is_excused_only_in_its_module_and_only_while_it_holds_no_token() {
    let (excused, kept, why) = A_PAIRED_DEVICE_KEEPS_ITS_SECRET;
    assert!(!why.is_empty());
    let found = holds_the_token_elsewhere(&[
        (excused.to_string(), format!("{kept} and the token")),
        ("/daemon.ts".to_string(), kept.to_string()),
        (excused.to_string(), kept.to_string()),
    ]);
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(KEPT_BY_A_PAIRED_DEVICE.iter().all(|(_, _, why)| !why.is_empty()));
}

#[test]
fn the_token_this_page_holds_is_reachable_from_nothing_but_this_page() {
    let found = holds_the_token_elsewhere(&front_end_sources());
    assert!(
        found.is_empty(),
        "a browser treats a loopback address as a secure context and keeps no cookie \
         or storage apart by port, so anything put there is handed to every other \
         service on this host and to any script that ever runs in this page. The \
         token lives in a module binding and travels in a header:\n  {}",
        found.join("\n  ")
    );

    let daemon =
        reads::must_read(&repository_root().join("crates/resolute/src/daemon/dashboard.rs"));
    let browser =
        reads::must_read(&repository_root().join("crates/resolute/src/daemon/browser.rs"));
    let front = reads::must_read(&repository_root().join("dashboard/src/daemon.ts"));
    if let Err(gap) = the_token_travels_in_its_own_header(&daemon, &browser, &front) {
        panic!("{gap}");
    }
}

fn the_token_travels_in_its_own_header(daemon: &str, browser: &str, front: &str) -> Result<(), String> {
    let daemon = call_text::as_live_tokens(&source::strip_test_blocks(daemon)).to_lowercase();
    let browser = source::strip_test_blocks(browser);
    if daemon.contains("set-cookie") || daemon.contains("set_cookie") {
        return Err("the server sets a cookie, and a cookie set on this port is presented to \
             every other port on this host"
            .to_string());
    }
    if !call_text::live_code_says(&browser, "pub const TOKEN_HEADER: &str = \"X-Resolute-Token\";")
        || !call_text::live_code_says(&daemon, "browser::token_header")
    {
        return Err("the token the page presents does not travel in a header of its own that \
             the server reads, so what carries it is whatever the transport carries by default"
            .to_string());
    }
    if !call_text::live_code_says(front, "let token: string | null = null") {
        return Err("the token is not held in a module binding this page alone can read".to_string());
    }
    Ok(())
}

#[test]
fn a_header_named_only_in_a_comment_or_a_cookie_set_by_constant_is_seen() {
    let daemon = "fn authorized(name: &str) -> bool {\n    name.eq_ignore_ascii_case(super::browser::TOKEN_HEADER)\n}\n";
    let browser = "pub const TOKEN_HEADER: &str = \"X-Resolute-Token\";\n";
    let front = "const TOKEN_HEADER = 'X-Resolute-Token'\nlet token: string | null = null\n";
    assert_eq!(the_token_travels_in_its_own_header(daemon, browser, front), Ok(()));

    let by_constant = format!("{daemon}fn reply(r: &mut Response) {{ r.headers_mut().insert(header::SET_COOKIE, v); }}\n");
    assert!(!by_constant.to_lowercase().contains("set-cookie"));
    assert!(the_token_travels_in_its_own_header(&by_constant, browser, front).is_err());

    let commented = "// pub const TOKEN_HEADER: &str = \"X-Resolute-Token\";\npub const TOKEN_HEADER: &str = \"Authorization\";\n";
    assert!(commented.contains("X-Resolute-Token"));
    assert!(the_token_travels_in_its_own_header(daemon, commented, front).is_err());

    let unread = "fn authorized(_name: &str) -> bool {\n    true\n}\n";
    assert!(the_token_travels_in_its_own_header(unread, browser, front).is_err());

    let held_elsewhere = "// let token: string | null = null\nlocalStorage.setItem('t', t)\n";
    assert!(held_elsewhere.contains("let token: string | null = null"));
    assert!(the_token_travels_in_its_own_header(daemon, browser, held_elsewhere).is_err());

    let explained = format!("// this server never sends Set-Cookie\n{daemon}");
    assert_eq!(the_token_travels_in_its_own_header(&explained, browser, front), Ok(()));
}

#[test]
fn control_the_walk_sees_a_token_put_where_another_port_could_read_it() {
    for held in KEPT_WHERE_ANOTHER_PORT_READS_IT {
        let planted = vec![(
            "/probe.ts".to_string(),
            format!("export function keep(t: string) {{ {held}.setItem('t', t) }}\n"),
        )];
        assert!(
            !holds_the_token_elsewhere(&planted).is_empty(),
            "the walk reads a token put in `{held}` as one that is not, so the check \
             above passes for everything"
        );
    }
    let clean = vec![(
        "/probe.ts".to_string(),
        "let token: string | null = null\n".to_string(),
    )];
    assert!(
        holds_the_token_elsewhere(&clean).is_empty(),
        "the walk reports a module binding, so what it reports cannot be acted on"
    );
}

#[test]
fn a_framing_this_daemon_does_not_read_is_refused_rather_than_read_as_empty() {
    let s = server();
    let response = request(
        s.port,
        &format!(
            "POST /api/hello HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\
             Transfer-Encoding: chunked\r\nConnection: close\r\n\r\n5\r\nhello\r\n0\r\n\r\n",
            s.port
        ),
    );
    assert!(
        status(&response).contains("400"),
        "a request whose end this daemon cannot find was taken as a request \
         with no body: {}",
        status(&response)
    );
    assert!(
        response.contains("Transfer-Encoding"),
        "the refusal does not name the framing it will not read, so an \
         operator cannot tell it from a rejected body: {response}"
    );
}

#[test]
fn a_request_whose_end_can_be_read_two_ways_is_refused() {
    let s = server();
    let response = request(
        s.port,
        &format!(
            "POST /api/hello HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\
             Content-Length: 5\r\nContent-Length: 16\r\nConnection: close\r\n\r\nhello12345678901",
            s.port
        ),
    );
    assert!(
        status(&response).contains("400"),
        "two lengths were taken as one: {}",
        status(&response)
    );
    assert!(
        response.contains("more than one"),
        "the refusal does not say what was ambiguous: {response}"
    );
}

#[test]
fn a_length_that_is_not_a_number_is_refused_rather_than_read_as_empty() {
    let s = server();
    let response = request(
        s.port,
        &format!(
            "POST /api/hello HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\
             Content-Length: five\r\nConnection: close\r\n\r\nhello",
            s.port
        ),
    );
    assert!(
        status(&response).contains("400"),
        "a length that is not a number was taken as an empty body: {}",
        status(&response)
    );
    assert!(
        response.contains("not a number"),
        "the refusal does not say what was wrong with the length: {response}"
    );
}

#[test]
fn control_one_length_and_no_transfer_encoding_reaches_the_route() {
    let s = server();
    let response = request(
        s.port,
        &format!(
            "POST /api/hello HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://localhost:{port}\r\n\
             Content-Length: 5\r\nConnection: close\r\n\r\nhello",
            port = s.port
        ),
    );
    assert!(
        !status(&response).contains("400"),
        "an ordinary framing is being refused, so the two gates above would \
         pass over any request at all: {}",
        status(&response)
    );
}

#[test]
fn a_request_the_daemon_cannot_read_is_answered_rather_than_dropped_in_silence() {
    let s = server();
    let response = request(
        s.port,
        &format!("GET / HTTP/9.9\r\nHost: 127.0.0.1:{}\r\n\r\n", s.port),
    );
    assert!(
        status(&response).contains("400"),
        "the connection was closed with nothing on the wire, so a caller \
         cannot tell a refusal from a daemon that is not there: {}",
        status(&response)
    );
}

#[test]
fn an_authority_that_cannot_be_read_is_refused_rather_than_taken_whole() {
    for (given, expected) in [
        ("127.0.0.1:1776", Some("127.0.0.1")),
        ("dashboard.example", Some("dashboard.example")),
        ("[::1]:1776", Some("::1")),
        ("[::1]", Some("::1")),
        ("[2001:db8::1]:1776", Some("2001:db8::1")),
        ("", None),
        ("a:b:c", None),
        ("127.0.0.1:port", None),
        ("127.0.0.1:99999", None),
        ("127.0.0.1:", None),
        ("[not-an-address]:1776", None),
        ("[::1]:", None),
        ("[::1]:99999", None),
        ("127.0.0.1:1776 ", None),
        (" 127.0.0.1:1776", None),
        ("127.0.0.1:1776,dashboard.attacker.example", None),
        ("127.0.0.1:1776\tdashboard.attacker.example", None),
    ] {
        assert_eq!(
            dashboard::authority_name(given),
            expected,
            "the authority `{given}` was read as {:?} rather than {expected:?}, and \
             whatever it is read as is what the reachability decision is made against",
            dashboard::authority_name(given)
        );
    }
}

#[test]
fn a_request_carrying_two_authorities_is_refused_rather_than_decided_on_one() {
    let s = server();
    for second in ["dashboard.attacker.example", &format!("127.0.0.1:{}", s.port)] {
        let response = request(
            s.port,
            &format!(
                "GET / HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nHost: {second}\r\nConnection: close\r\n\r\n",
                s.port
            ),
        );
        assert!(
            status(&response).contains("400"),
            "a request naming two authorities was answered {} rather than refused, so \
             which one the daemon decided against is whichever the parser kept",
            status(&response)
        );
    }
    let ordinary = request(
        s.port,
        &format!(
            "GET / HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
            s.port
        ),
    );
    assert!(
        status(&ordinary).contains("200"),
        "one authority is being refused, so the refusal above measures nothing: {}",
        status(&ordinary)
    );
}

#[test]
fn a_request_that_arrives_slowly_enough_is_still_bound_by_one_deadline() {
    let s = server();
    let mut stream = TcpStream::connect((LOOPBACK, s.port)).expect("the dashboard is listening");
    stream
        .write_all(format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n", s.port).as_bytes())
        .expect("write the request line");
    stream.flush().ok();

    let gap = dashboard::REQUEST_DEADLINE / 5;
    let filler = b"X-Padding: keeping-the-head-open\r\n";
    let started = std::time::Instant::now();
    let mut sent = 0usize;
    let mut refused = false;
    for _ in 0..12 {
        std::thread::sleep(gap);
        if stream.write_all(filler).is_err() || stream.flush().is_err() {
            refused = true;
            break;
        }
        sent += 1;
    }
    let waited = started.elapsed();

    assert!(
        refused,
        "a head arriving in pieces below the read timeout was taken for \
         {sent} pieces over {waited:?}, so one caller holds a thread for as \
         long as it keeps sending"
    );
    assert!(
        waited < dashboard::REQUEST_DEADLINE * 3,
        "the whole request was not bound by one deadline: it was held \
         {waited:?} against a deadline of {:?}",
        dashboard::REQUEST_DEADLINE
    );

    stream.set_read_timeout(Some(ANSWER_DEADLINE)).ok();
    let mut said = Vec::new();
    stream.read_to_end(&mut said).ok();
    let said = String::from_utf8_lossy(&said).to_string();
    assert!(
        status(&said).contains("400"),
        "the deadline passed on a head that had begun to arrive and the caller \
         was given nothing, so a request that ran out of time cannot be told \
         from a daemon that is not there: {said:?}"
    );
}

#[test]
fn control_a_caller_that_says_nothing_and_goes_away_is_not_a_refusal() {
    let s = server();
    let before = reads::absent_or_read(&log_path());
    let stream = TcpStream::connect((LOOPBACK, s.port)).expect("the dashboard is listening");
    drop(stream);
    std::thread::sleep(std::time::Duration::from_millis(300));
    let after = reads::absent_or_read(&log_path());

    assert_eq!(
        after.matches("could not read off the wire").count(),
        before.matches("could not read off the wire").count(),
        "a browser opening a connection it does not use is written up as a \
         refused request, so the line means nothing when a real one arrives"
    );
}

#[test]
fn the_page_says_it_may_not_be_framed_and_loads_only_from_its_own_origin() {
    let live = answering();
    let answered = request(
        live.server.port,
        &format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n", live.server.port),
    );
    assert!(status(&answered).contains("200"), "{answered}");
    let head = answered.split("\r\n\r\n").next().unwrap_or_default();
    assert!(
        head.contains("Content-Security-Policy:") && head.contains("frame-ancestors 'none'") && head.contains("script-src 'self'"),
        "the page carries no content-security policy that refuses framing and foreign scripts:\n{head}"
    );
    assert!(head.contains("X-Frame-Options: DENY"), "the page carries no X-Frame-Options for browsers that ignore frame-ancestors:\n{head}");
}

#[test]
fn a_connection_that_sends_nothing_is_closed_after_the_first_bytes_deadline() {
    let live = answering();
    let port = live.server.port;
    let mut idle = TcpStream::connect((LOOPBACK, port)).expect("an idle connection");
    idle.set_read_timeout(Some(dashboard::FIRST_BYTES_DEADLINE * 3)).unwrap();
    let begun = std::time::Instant::now();
    let mut first = [0u8; 1];
    let read = idle.read(&mut first);
    let took = begun.elapsed();
    let prompt = request(port, &format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"));
    assert!(status(&prompt).contains("200"), "the control failed: a connection that sent its head at once was not answered:\n{prompt}");
    assert!(matches!(read, Ok(0)) && took < dashboard::FIRST_BYTES_DEADLINE + std::time::Duration::from_secs(2), "a connection that sent nothing kept its place past the first-bytes deadline ({took:?}, {read:?})");
}

#[test]
fn a_full_house_of_idle_connections_is_turned_away_at_once_and_clears() {
    let live = answering();
    let port = live.server.port;
    let idle: Vec<TcpStream> = (0..dashboard::MOST_CONNECTIONS)
        .map(|_| TcpStream::connect((LOOPBACK, port)).expect("an idle connection"))
        .collect();
    std::thread::sleep(std::time::Duration::from_millis(500));
    let begun = std::time::Instant::now();
    let turned = request(port, &format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"));
    let took = begun.elapsed();
    assert!(
        status(&turned).contains("503") && turned.contains("\"again\":true") && took < std::time::Duration::from_secs(2),
        "with {} idle connections held open, another was not turned away at once ({took:?}), so connections take the daemon's threads without limit:\n{turned}",
        dashboard::MOST_CONNECTIONS
    );
    drop(idle);
    let mut served = String::new();
    for _ in 0..40 {
        served = request(port, &format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"));
        if status(&served).contains("200") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    assert!(status(&served).contains("200"), "the dashboard did not serve again once the idle connections closed:\n{served}");
}

#[test]
fn every_asset_is_revalidated_after_an_update_for_get_and_head() {
    let s = server();
    for asset in dashboard::ASSETS {
        for method in ["GET", "HEAD"] {
            let response = request(s.port, &format!("{method} {} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n", asset.path, s.port));
            assert!(status(&response).contains("200 OK"), "{method} {}: {}", asset.path, status(&response));
            let header = response.split("\r\n\r\n").next().expect("a header");
            assert!(header.lines().any(|line| line.eq_ignore_ascii_case("Cache-Control: no-cache")), "{method} {} can reuse an old script without checking the daemon: {header}", asset.path);
        }
    }
}

#[test]
fn every_post_api_route_requires_an_origin() {
    let mut admitted = Vec::new();
    for path in dashboard::ROUTES.iter().filter(|route| route.method() == "POST").map(|route| route.as_str()).chain(["/api/unknown", "/api/call?view=compact"]) {
        for origin in [None, Some(""), Some("null"), Some("https://attacker.example")] {
            if !matches!(dashboard::decide("POST", path, Some("127.0.0.1:1776"), origin, false), dashboard::Verdict::RefusedOrigin) {
                admitted.push((path, origin));
            }
        }
    }
    assert!(admitted.is_empty(), "state-changing requests admitted without an accepted Origin: {admitted:?}");
}

#[test]
fn origin_refusals_tell_the_caller_to_open_the_dashboard() {
    let live = answering();
    let token = a_token(&live);
    let mut wrong = Vec::new();
    for (method, path, upgrade) in [("POST", "/api/call", ""), ("GET", "/", "Upgrade: websocket\r\n")] {
        for origin in ["", "Origin: https://attacker.example\r\n"] {
            let body = r#"{"type":"version"}"#;
            let raw = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n{origin}{upgrade}X-Resolute-Token: {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", live.server.port, body.len());
            let response = request(live.server.port, &raw);
            let error = serde_json::from_str::<serde_json::Value>(&body_of(&response)).ok().and_then(|value| value["error"].as_str().map(str::to_string));
            if !status(&response).contains("403") || error.as_deref() != Some("Refused: this request needs an Origin header naming this dashboard. Open the dashboard at the address printed by the daemon and retry from that page; an HTTP client must send the dashboard's scheme, host and port in the Origin header, without a path or fragment.") {
                wrong.push((method, origin, response));
            }
        }
    }
    assert!(wrong.is_empty(), "a missing or foreign Origin did not receive an actionable refusal: {wrong:?}");
}

#[test]
fn same_origin_posts_and_read_only_gets_keep_their_routes() {
    for route in dashboard::ROUTES.iter().copied().filter(|route| route.method() == "POST") {
        assert!(matches!(dashboard::decide("POST", route.as_str(), Some("127.0.0.1:1776"), Some("http://127.0.0.1:1776"), false), dashboard::Verdict::Answer(found) if found == route), "{}", route.as_str());
    }
    for origin in [None, Some("http://127.0.0.1:1776")] {
        assert!(matches!(dashboard::decide("GET", "/", Some("127.0.0.1:1776"), origin, false), dashboard::Verdict::Serve(_)));
        assert!(matches!(dashboard::decide("GET", "/api/stream", Some("127.0.0.1:1776"), origin, false), dashboard::Verdict::Answer(dashboard::Route::Stream)));
    }
    let live = answering();
    let token = a_token(&live);
    let body = r#"{"type":"version"}"#;
    let raw = format!("POST /api/call HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: http://127.0.0.1:{}\r\nX-Resolute-Token: {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", live.server.port, live.server.port, body.len());
    let response = request(live.server.port, &raw);
    assert!(status(&response).contains("200"), "same-origin page call stopped working: {response}");
    let own = format!("Origin: http://localhost:{}\r\n", live.server.port);
    for (origin, expected) in [("", "200"), (own.as_str(), "200"), ("Origin: http://localhost\r\n", "403"), ("Origin: https://attacker.example\r\n", "403")] {
        let raw = format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n{origin}Connection: close\r\n\r\n", live.server.port);
        let response = request(live.server.port, &raw);
        assert!(status(&response).contains(expected), "GET admission changed: {response}");
        if expected == "403" {
            assert!(body_of(&response).is_empty(), "the ordinary GET refusal changed: {response}");
        }
    }
}

fn origin_home() -> std::path::PathBuf {
    processes::scratch_until_thread_exit(resolute::storage::scratch::root().join(format!(
        "dashboard-origin-{}-{:?}", std::process::id(), std::thread::current().id()
    )))
}

#[test]
fn the_origin_fixture_is_removed_when_its_thread_finishes() {
    let root = std::thread::spawn(|| {
        let root = origin_home();
        the_two_servers_answer_an_absent_origin_differently_and_the_token_is_why();
        assert!(root.join("daemon.log").is_file(), "the origin fixture must create its log");
        root
    }).join().expect("the origin fixture finishes");
    let removed = !root.exists();
    let _ = std::fs::remove_dir_all(&root);
    assert!(removed, "the origin fixture owner must remove {} after its test thread exits", root.display());
}
