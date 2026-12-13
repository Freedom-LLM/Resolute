#![allow(dead_code)]

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

pub const READ_TIMEOUT: Duration = Duration::from_secs(60);

pub const UNDER_THE_RATE_LIMIT: Duration = Duration::from_millis(130);

pub const WAITING_ON_A_SPAWNED_PLUGIN: Duration = Duration::from_secs(90);

pub fn wait_for_socket(path: &Path, within: Duration) -> UnixStream {
    let deadline = Instant::now() + within;
    loop {
        match UnixStream::connect(path) {
            Ok(stream) => return stream,
            Err(error) => {
                let retryable = matches!(error.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::Interrupted);
                let remaining = deadline.saturating_duration_since(Instant::now());
                assert!(retryable,
                    "{} refused the connection at once: {error}; the socket or directory owner must fix its path or permissions",
                    path.display());
                assert!(!remaining.is_zero(),
                    "nothing listened at {} within {within:?} (last: {error}); the daemon or fixture that should serve it did not start; its owner must inspect its log and repair startup",
                    path.display());
                std::thread::sleep(remaining.min(Duration::from_millis(10)));
            }
        }
    }
}

pub struct Client {
    pub write: UnixStream,
    pub read: BufReader<UnixStream>,
    next_id: u64,
    before_each_call: Option<Duration>,
}

impl Client {
    pub fn connect(path: &Path) -> Client {
        Client::connect_waiting(path, READ_TIMEOUT)
    }

    pub fn connect_waiting(path: &Path, read_timeout: Duration) -> Client {
        let stream = wait_for_socket(path, Duration::from_secs(20));
        stream
            .set_read_timeout(Some(read_timeout))
            .expect("the socket takes a read timeout");
        Client {
            read: BufReader::new(stream.try_clone().expect("the socket clones")),
            write: stream,
            next_id: 1,
            before_each_call: None,
        }
    }

    pub fn connect_waiting_on_a_plugin(path: &Path) -> Client {
        Client::connect_waiting(path, WAITING_ON_A_SPAWNED_PLUGIN)
    }

    pub fn connect_paced(path: &Path) -> Client {
        Client::connect(path).paced(UNDER_THE_RATE_LIMIT)
    }

    pub fn paced(mut self, before_each_call: Duration) -> Client {
        self.before_each_call = Some(before_each_call);
        self
    }

    pub fn send(&mut self, method: &str, params: Value) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.send_frame(&json!({
            "jsonrpc": resolute::mcp::rpc::VERSION,
            "id": id,
            "method": method,
            "params": params,
        }));
        id
    }

    pub fn send_frame(&mut self, frame: &Value) {
        writeln!(self.write, "{frame}").expect("cannot write to the MCP socket");
        self.write.flush().expect("cannot flush the MCP socket");
    }

    pub fn next_frame(&mut self) -> Value {
        let mut line = String::new();
        let read = self
            .read
            .read_line(&mut line)
            .expect("the MCP socket failed");
        assert!(read > 0, "the MCP server closed the connection");
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("not JSON: {line:?} ({e})"))
    }

    pub fn answer_or_closed(&mut self, id: u64) -> Option<Value> {
        loop {
            let mut line = String::new();
            match self.read.read_line(&mut line) {
                Ok(0) | Err(_) => return None,
                Ok(_) => {}
            }
            let frame: Value = serde_json::from_str(&line).ok()?;
            if frame.get("id").and_then(Value::as_u64) == Some(id) {
                return Some(frame);
            }
        }
    }

    pub fn await_id(&mut self, id: u64) -> Value {
        loop {
            let frame = self.next_frame();
            if frame.get("id").and_then(Value::as_u64) == Some(id) {
                return frame;
            }
        }
    }

    pub fn call(&mut self, method: &str, params: Value) -> Value {
        if let Some(pause) = self.before_each_call {
            std::thread::sleep(pause);
        }
        let id = self.send(method, params);
        self.await_id(id)
    }

    pub fn wait_for_notification(&mut self, method: &str, within: Duration) -> Value {
        let previous = self.read.get_ref().read_timeout().expect("the socket reports its read timeout");
        let deadline = Instant::now() + within;
        let result = (|| -> Result<Value, String> {
            let mut line = Vec::new();
            loop {
                let remaining = deadline.checked_duration_since(Instant::now())
                    .filter(|duration| !duration.is_zero())
                    .ok_or_else(|| format!("no `{method}` notification arrived before its deadline"))?;
                self.read.get_ref().set_read_timeout(Some(remaining)).map_err(|error| error.to_string())?;
                let count = {
                    let available = self.read.fill_buf().map_err(|error| format!("no `{method}` notification arrived before its deadline: {error}"))?;
                    if available.is_empty() { return Err("the MCP server closed the connection".into()); }
                    let count = available.iter().position(|byte| *byte == b'\n').map_or(available.len(), |at| at + 1);
                    line.extend_from_slice(&available[..count]);
                    count
                };
                self.read.consume(count);
                if Instant::now() >= deadline {
                    return Err(format!("no `{method}` notification arrived before its deadline"));
                }
                if line.last() == Some(&b'\n') {
                    let frame: Value = serde_json::from_slice(&line).map_err(|error| format!("not JSON: {error}"))?;
                    if frame.get("method").and_then(Value::as_str) == Some(method) { return Ok(frame); }
                    line.clear();
                }
            }
        })();
        self.read.get_ref().set_read_timeout(previous).expect("the socket restores its read timeout");
        result.unwrap_or_else(|reason| panic!("{reason}"))
    }

    pub fn authenticate(&mut self, token: &str, name: &str) -> Value {
        self.call(
            "initialize",
            json!({"token": token, "clientInfo": {"name": name}}),
        )
    }
}
