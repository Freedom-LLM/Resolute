mod common;

use std::io::Write;
use std::net::TcpListener;

use common::{FakeProvider, Fixture, Reply, events_of, read_http_request};

fn a_page_that_answers_after(seconds: u64) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a page to fetch");
    let port = listener.local_addr().expect("the served address").port();
    std::thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        let _ = read_http_request(&mut stream);
        std::thread::sleep(std::time::Duration::from_secs(seconds));
        let body = "a page that took its time";
        let _ = stream.write_all(
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        );
    });
    port
}

fn a_turn_fetching_a_page_that_takes(tag: &str, seconds: u64, args: &[&str]) -> (Fixture, std::time::Duration, String) {
    let port = a_page_that_answers_after(seconds);
    let fixture = Fixture::new(tag);
    let provider = FakeProvider::start(vec![
        Reply::tool("WebFetch", &format!("{{\"url\":\"http://127.0.0.1:{port}/page\"}}")),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n[web]\ntimeout_secs = 120\n\n\
         [network]\negress_allowlist = [\"127.0.0.1:{port}\"]\n",
        provider.base_url()
    ));
    let started = std::time::Instant::now();
    let mut argv = vec!["run", "--no-setup"];
    argv.extend_from_slice(args);
    argv.push("read that page");
    let run = fixture.cli(&argv);
    (fixture, started.elapsed(), run.all())
}

fn fetch_result(fixture: &Fixture, said: &str) -> serde_json::Value {
    let events = fixture.events();
    events_of(&events, "tool_result")
        .into_iter()
        .find(|event| event["payload"]["tool"] == "WebFetch")
        .cloned()
        .unwrap_or_else(|| panic!("the fetch recorded no result:\n{said}"))
}

#[test]
fn a_fetch_still_waiting_when_the_turn_time_runs_out_is_given_up_on() {
    let (fixture, took, said) = a_turn_fetching_a_page_that_takes("fetch-turn-time", 30, &["--timeout", "3"]);
    assert!(
        took < std::time::Duration::from_secs(14),
        "a turn given 3 seconds waited {took:?} on a page allowed 120:\n{said}"
    );
    let result = fetch_result(&fixture, &said);
    assert_eq!(result["payload"]["success"], false, "{result}");
    assert!(
        result.to_string().contains("the turn's --timeout or timeout_sec ran out"),
        "the fetch was not given up on for the turn's time, or did not say so: {result}"
    );
}

#[test]
fn control_a_page_that_answers_in_time_is_read() {
    let (fixture, _took, said) = a_turn_fetching_a_page_that_takes("fetch-turn-time-control", 1, &[]);
    let result = fetch_result(&fixture, &said);
    assert_eq!(result["payload"]["success"], true, "the control failed: {result}\n{said}");
}
