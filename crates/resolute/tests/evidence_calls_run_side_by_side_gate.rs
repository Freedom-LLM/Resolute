mod common;

use std::io::Write;
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use common::{FakeProvider, Fixture, Reply, read_http_request};

struct SlowPages {
    port: u16,
    peak: Arc<AtomicUsize>,
    served: Arc<AtomicUsize>,
}

impl SlowPages {
    fn serve(hold: Duration) -> SlowPages {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a page to fetch");
        let port = listener.local_addr().unwrap().port();
        let peak = Arc::new(AtomicUsize::new(0));
        let served = Arc::new(AtomicUsize::new(0));
        let in_flight = Arc::new(AtomicUsize::new(0));
        let (peak_seen, served_count) = (Arc::clone(&peak), Arc::clone(&served));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let (peak, served, in_flight) = (Arc::clone(&peak_seen), Arc::clone(&served_count), Arc::clone(&in_flight));
                std::thread::spawn(move || {
                    let request = read_http_request(&mut stream).unwrap_or_default();
                    let now = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(now, Ordering::SeqCst);
                    std::thread::sleep(hold);
                    in_flight.fetch_sub(1, Ordering::SeqCst);
                    served.fetch_add(1, Ordering::SeqCst);
                    let _ = request;
                    let body = "page body";
                    let _ = stream.write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .as_bytes(),
                    );
                });
            }
        });
        SlowPages { port, peak, served }
    }

    fn url(&self, name: &str) -> String {
        format!("http://127.0.0.1:{}/{name}", self.port)
    }
}

#[test]
fn evidence_calls_in_one_response_run_side_by_side_and_answer_in_the_models_order() {
    let pages = SlowPages::serve(Duration::from_millis(1500));
    let fixture = Fixture::new("side-by-side");
    let fetch = |name: &str| serde_json::json!({ "url": pages.url(name) }).to_string();
    let provider = FakeProvider::start(vec![
        Reply::tools(&[("WebFetch", fetch("first")), ("WebFetch", fetch("second")), ("WebFetch", fetch("third"))]),
        Reply::text("Fetched all three."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"tk-gate-sbs-0001\"\n\n\
         [network]\negress_allowlist = [\"127.0.0.1:{}\"]\n",
        provider.base_url(),
        pages.port,
    ));

    let run = fixture.cli(&["run", "fetch the three pages"]);
    let screen = run.all();
    assert_eq!(
        pages.served.load(Ordering::SeqCst),
        3,
        "the three fetches did not all reach the page, so nothing here was measured:\n{screen}"
    );
    assert!(screen.contains("Fetched all three."), "the turn did not finish:\n{screen}");
    assert!(
        pages.peak.load(Ordering::SeqCst) >= 2,
        "three evidence calls in one response were fetched one at a time (at most {} at once):\n{screen}",
        pages.peak.load(Ordering::SeqCst)
    );

    let sent = provider.requests();
    let answered: Vec<String> = sent[1]["messages"]
        .as_array()
        .expect("the second request carries the conversation")
        .iter()
        .filter(|m| m["role"] == "tool")
        .map(|m| m["tool_call_id"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(
        answered,
        ["call_1", "call_2", "call_3"],
        "the results did not reach the model in the order it asked for them"
    );
}
