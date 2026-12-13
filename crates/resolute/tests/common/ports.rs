#![allow(dead_code)]

use std::net::TcpListener;

pub struct Held {
    listeners: Vec<TcpListener>,
    ports: Vec<u16>,
}

impl Held {
    pub fn take(how_many: usize) -> Held {
        let mut listeners = Vec::with_capacity(how_many);
        let mut ports = Vec::with_capacity(how_many);
        for _ in 0..how_many {
            let listener = TcpListener::bind(("127.0.0.1", 0)).expect("a port to hold");
            let port = listener
                .local_addr()
                .expect("a bound listener with an address")
                .port();
            ports.push(port);
            listeners.push(listener);
        }
        Held { listeners, ports }
    }

    pub fn ports(&self) -> &[u16] {
        &self.ports
    }

    pub fn port(&self) -> u16 {
        assert_eq!(
            self.ports.len(),
            1,
            "this reservation holds {} ports, so there is no one port to ask it for",
            self.ports.len()
        );
        self.ports[0]
    }

    pub fn release(&mut self) {
        self.listeners.clear();
    }

    pub fn held(&self) -> usize {
        self.listeners.len()
    }
}

pub fn names_port(line: &str, port: u16) -> bool {
    let at = format!("127.0.0.1:{port}");
    line.match_indices(&at)
        .any(|(from, _)| !line[from + at.len()..].starts_with(|c: char| c.is_ascii_digit()))
}

pub fn read_noise(noise: &std::path::Path) -> Result<String, String> {
    match std::fs::read_to_string(noise) {
        Ok(said) => Ok(said),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(err) => Err(format!(
            "the capture file at {} cannot be read: {err}",
            noise.display()
        )),
    }
}

pub fn announced_on(noise: &std::path::Path, port: u16) -> Result<bool, String> {
    Ok(read_noise(noise)?
        .lines()
        .any(|line| line.contains("MCP server listening for") && names_port(line, port)))
}

pub fn announced_both(noise: &std::path::Path, sse: u16, ws: u16) -> Result<bool, String> {
    Ok(announced_on(noise, sse)? && announced_on(noise, ws)?)
}
