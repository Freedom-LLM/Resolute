use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use resolute::mcp::stdio::Server;

const OFFERED: u64 = 512 * 1024 * 1024;

const TAKEN_AT_MOST: u64 = 96 * 1024 * 1024;

fn head_of(stream: &mut TcpStream) -> String {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
        head.push(byte[0]);
    }
    String::from_utf8_lossy(&head).into_owned()
}

fn serve(listener: TcpListener, sent: Arc<AtomicU64>, flood: &'static str) {
    for incoming in listener.incoming() {
        let Ok(mut stream) = incoming else { return };
        let sent = Arc::clone(&sent);
        std::thread::spawn(move || {
            let head = head_of(&mut stream);
            if head.starts_with("POST") {
                let _ = stream.write_all(b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\n\r\n");
                return;
            }
            let opening = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n\
                           event: endpoint\ndata: /post\n\n";
            let _ = stream.write_all(opening.as_bytes());
            let chunk = flood.repeat(65536 / flood.len());
            while sent.load(Ordering::SeqCst) < OFFERED {
                if stream.write_all(chunk.as_bytes()).is_err() {
                    return;
                }
                sent.fetch_add(chunk.len() as u64, Ordering::SeqCst);
            }
        });
    }
}

fn client_against(flood: &'static str) -> (u64, Duration) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("a port");
    let port = listener.local_addr().unwrap().port();
    let sent = Arc::new(AtomicU64::new(0));
    {
        let sent = Arc::clone(&sent);
        std::thread::spawn(move || serve(listener, sent, flood));
    }
    let started = Instant::now();
    let url = format!("http://127.0.0.1:{port}/sse");
    let (done, heard) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let connected = Server::connect_sse("hostile", &url, None, None);
        let _ = done.send(connected.is_err());
    });
    let _ = heard.recv_timeout(Duration::from_secs(60));
    std::thread::sleep(Duration::from_millis(500));
    let taken = sent.load(Ordering::SeqCst);
    assert!(taken > 0, "the client never opened the stream, so nothing here was bounded");
    (taken, started.elapsed())
}

#[test]
fn a_data_line_that_never_ends_is_not_read_without_a_bound() {
    let (taken, took) = client_against("data: xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx");
    assert!(
        taken <= TAKEN_AT_MOST,
        "the client read {} MiB of one unfinished line in {took:?} and was still reading",
        taken / (1024 * 1024)
    );
}

#[test]
fn an_event_that_gains_data_lines_forever_is_not_read_without_a_bound() {
    let (taken, took) = client_against("data: xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\n");
    assert!(
        taken <= TAKEN_AT_MOST,
        "the client read {} MiB of one unfinished event in {took:?} and was still reading",
        taken / (1024 * 1024)
    );
}
