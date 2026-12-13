mod common;

use std::io::Write;
use std::net::TcpListener;

use common::{FakeProvider, Fixture, Reply, events_of, read_http_request};

struct Page {
    port: u16,
}

impl Page {
    fn serve(body: &'static str) -> Page {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a page to fetch");
        let port = listener.local_addr().expect("the served address").port();
        std::thread::spawn(move || {
            for _ in 0..2 {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let _ = read_http_request(&mut stream);
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        Page { port }
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}/page", self.port)
    }

    fn address(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }
}

fn a_turn_that_fetches(page: &Page) -> Vec<Reply> {
    vec![
        Reply::tool("WebFetch", &format!("{{\"url\":\"{}\"}}", page.url())),
        Reply::text("Done."),
    ]
}

fn config(provider: &FakeProvider, network: &str) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n{network}",
        provider.base_url()
    )
}

fn only_result(fixture: &Fixture) -> serde_json::Value {
    let events = fixture.events();
    let results = events_of(&events, "tool_result");
    assert_eq!(results.len(), 1, "expected one tool result: {results:#?}");
    results[0]["payload"].clone()
}

#[test]
fn a_destination_the_operator_never_named_is_refused_and_told_what_would_permit_it() {
    let page = Page::serve("a page an agent went looking for");
    let fixture = Fixture::new("fetchunnamed");
    let provider = FakeProvider::start(a_turn_that_fetches(&page));
    fixture.write_config(&config(&provider, ""));

    let run = fixture.cli(&["run", "read that page"]);
    assert!(run.all().contains("Done."), "the turn did not finish: {}", run.all());

    let payload = only_result(&fixture);
    assert_eq!(
        payload["success"].as_bool(),
        Some(false),
        "a fetch to a host no configuration names succeeded: {payload:#?}"
    );
    let refusal = payload["error"].as_str().unwrap_or_default();
    assert!(
        refusal.contains(&page.address()),
        "the refusal does not name the host and port it turned down: {refusal}"
    );
    assert!(
        refusal.contains("egress_allowlist"),
        "the refusal does not name the key that would permit it: {refusal}"
    );
    assert!(
        refusal.contains("WebSearch"),
        "the refusal does not say that a search still reaches the provider the \
         operator configured, so it reads as though the tool were switched off: {refusal}"
    );
}

#[test]
fn control_a_destination_the_operator_named_is_reached() {
    let page = Page::serve("a page an agent went looking for");
    let fixture = Fixture::new("fetchnamed");
    let provider = FakeProvider::start(a_turn_that_fetches(&page));
    fixture.write_config(&config(
        &provider,
        &format!(
            "\n[network]\negress_allowlist = [\"{}\"]\n",
            page.address()
        ),
    ));

    let run = fixture.cli(&["run", "read that page"]);
    assert!(run.all().contains("Done."), "the turn did not finish: {}", run.all());

    let payload = only_result(&fixture);
    assert_eq!(
        payload["success"].as_bool(),
        Some(true),
        "a fetch to a host the operator named was refused, so the refusal above \
         is not about the list at all: {payload:#?}"
    );
}

#[test]
fn control_a_host_the_operator_named_does_not_admit_a_different_one() {
    let page = Page::serve("a page an agent went looking for");
    let fixture = Fixture::new("fetchotherhost");
    let provider = FakeProvider::start(a_turn_that_fetches(&page));
    fixture.write_config(&config(
        &provider,
        "\n[network]\negress_allowlist = [\"documentation.example:443\"]\n",
    ));

    let run = fixture.cli(&["run", "read that page"]);
    assert!(run.all().contains("Done."), "the turn did not finish: {}", run.all());

    let payload = only_result(&fixture);
    assert_eq!(
        payload["success"].as_bool(),
        Some(false),
        "a list that names one host admitted another: {payload:#?}"
    );
    let refusal = payload["error"].as_str().unwrap_or_default();
    assert!(
        refusal.contains(&page.address()),
        "the refusal does not name the host it turned down: {refusal}"
    );
}
