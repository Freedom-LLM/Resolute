mod common;
#[path = "common/reads.rs"]
mod reads;

use std::io::Write;
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::{FakeProvider, Fixture, Reply, events_of, read_http_request};

const CONFIGURED_KEY: &str = "configured-credential-q7w3e9r1";

struct Page {
    port: u16,
    reached: Arc<AtomicUsize>,
}

impl Page {
    fn answering(response: impl Fn(&str) -> Vec<u8> + Send + 'static) -> Page {
        let listener = TcpListener::bind("0.0.0.0:0").expect("a page to fetch");
        let port = listener.local_addr().expect("the served address").port();
        let reached = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&reached);
        std::thread::spawn(move || {
            for _ in 0..4 {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let asked = read_http_request(&mut stream).unwrap_or_default();
                if asked.starts_with("GET /") {
                    counted.fetch_add(1, Ordering::SeqCst);
                }
                let _ = stream.write_all(&response(&asked));
                let _ = stream.flush();
            }
        });
        Page { port, reached }
    }
}

fn plain(status: &str, headers: &str, body: &[u8]) -> Vec<u8> {
    let mut out = format!(
        "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    out.extend_from_slice(body);
    out
}

fn fetched(tag: &str, url: &str, allowed: &str) -> serde_json::Value {
    let fixture = Fixture::new(tag);
    let provider = FakeProvider::start(vec![
        Reply::tool("WebFetch", &serde_json::json!({"url": url}).to_string()),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"{CONFIGURED_KEY}\"\n\n[network]\negress_allowlist = [\"{allowed}\"]\n",
        provider.base_url()
    ));
    let run = fixture.cli(&["run", "read that page"]);
    assert!(run.all().contains("Done."), "the turn did not finish: {}", run.all());
    let events = fixture.events();
    events_of(&events, "tool_result")
        .first()
        .map(|result| result["payload"].clone())
        .unwrap_or_else(|| panic!("the fetch never answered, so nothing is measured: {events:#?}"))
}

fn local_name() -> String {
    let named = reads::absent_or_read(std::path::Path::new("/etc/hostname")).trim().to_string();
    let loops_back = |name: &str| {
        use std::net::ToSocketAddrs;
        !name.is_empty()
            && (name, 80).to_socket_addrs().is_ok_and(|mut found| found.any(|address| address.ip().is_loopback()))
    };
    for name in [named.as_str(), "ip6-localhost", "ip6-loopback"] {
        if loops_back(name) {
            return name.to_string();
        }
    }
    panic!("no name on this host other than `localhost` resolves to a loopback address, so this gate has nothing to measure with");
}

#[test]
fn the_control_a_page_at_an_address_the_operator_named_is_fetched() {
    let page = Page::answering(|_| plain("200 OK", "Content-Type: text/plain\r\n", b"the page"));
    let result = fetched("web-control", &format!("http://127.0.0.1:{}/", page.port), &format!("127.0.0.1:{}", page.port));
    assert_eq!(result["success"], true, "the control failed: {result:#}");
    assert!(result.to_string().contains("the page"), "the control failed: {result:#}");
}

#[test]
fn a_redirect_says_where_the_page_went() {
    let page = Page::answering(|_| plain("301 Moved Permanently", "Location: https://elsewhere.example/moved\r\n", b""));
    let result = fetched("web-redirect", &format!("http://127.0.0.1:{}/", page.port), &format!("127.0.0.1:{}", page.port));
    assert!(
        result.to_string().contains("https://elsewhere.example/moved"),
        "the page answered with a redirect and the result does not say where it went: {result:#}"
    );
}

#[test]
fn a_configured_credential_in_a_url_does_not_leave_the_machine() {
    let page = Page::answering(|_| plain("200 OK", "Content-Type: text/plain\r\n", b"the page"));
    let result = fetched(
        "web-secret",
        &format!("http://127.0.0.1:{}/?key={CONFIGURED_KEY}", page.port),
        &format!("127.0.0.1:{}", page.port),
    );
    assert_eq!(page.reached.load(Ordering::SeqCst), 0, "a URL holding a configured credential reached the host: {result:#}");
    assert_eq!(result["success"], false, "{result:#}");
}

#[test]
fn a_name_that_resolves_to_this_machine_is_not_reached_through_it() {
    let page = Page::answering(|_| plain("200 OK", "Content-Type: text/plain\r\n", b"inside"));
    let name = local_name();
    let result = fetched("web-private", &format!("http://{name}:{}/", page.port), &format!("{name}:{}", page.port));
    assert_eq!(
        page.reached.load(Ordering::SeqCst),
        0,
        "an allowed name that resolves to a loopback address was reached through it: {result:#}"
    );
    assert!(result.to_string().contains(&format!("{}", page.port)), "the refusal does not name what it refused: {result:#}");
}

#[test]
fn an_encoded_body_nobody_asked_for_is_not_shown_as_text() {
    let page = Page::answering(|_| plain("200 OK", "Content-Type: text/html\r\nContent-Encoding: gzip\r\n", &[0x1f, 0x8b, 0x08, 0, 0, 0, 0, 0, 0, 3, 0xcb, 0x48, 0xcd]));
    let result = fetched("web-gzip", &format!("http://127.0.0.1:{}/", page.port), &format!("127.0.0.1:{}", page.port));
    let content = result["result"]["content"].as_str().unwrap_or_default().to_string();
    assert!(
        content.contains("gzip") && !content.contains('\u{fffd}'),
        "a gzip body came back as text the model would read as the page: {content:?}"
    );
}

#[test]
fn a_relative_redirect_names_the_address_it_means() {
    let page = Page::answering(|_| plain("302 Found", "Location: /login?next=%2F\r\n", b""));
    let result = fetched("web-relative", &format!("http://127.0.0.1:{}/start", page.port), &format!("127.0.0.1:{}", page.port));
    assert!(
        result.to_string().contains(&format!("http://127.0.0.1:{}/login?next=%2F", page.port)),
        "a relative redirect was passed on as `/login`, an address nobody can fetch: {result:#}"
    );
}
