use base64::Engine;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, SocketAddrV4, TcpStream};
use std::os::fd::AsRawFd;
use std::time::{Duration, Instant};

pub const VERB: &str = "__connect";
pub const MATERIAL: &str = "RESOLUTE_CONNECT_MATERIAL";

pub struct Material {
    pub port: u16,
    pub authority: String,
    pub token: String,
}

impl Material {
    pub fn validate_connect_material(&self) -> io::Result<()> {
        let invalid = || {
            io::Error::other(
                "The approved CONNECT material is missing or invalid. The operator must approve a fresh network call.",
            )
        };
        if self.port == 0
            || self.token.is_empty()
            || self.token.len() > 512
            || !self
                .token
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
            || self.authority.len() > 1024
            || self
                .authority
                .bytes()
                .any(|byte| byte.is_ascii_control() || byte.is_ascii_whitespace())
        {
            return Err(invalid());
        }
        let target =
            super::bridge::parse_request_line(&format!("CONNECT {} HTTP/1.1", self.authority))
                .map_err(|_| invalid())?;
        let authority = if target.host.contains(':') {
            format!("[{}]:{}", target.host, target.port)
        } else {
            format!("{}:{}", target.host, target.port)
        };
        if authority != self.authority {
            return Err(invalid());
        }
        Ok(())
    }

    pub fn connect_approved_door(&self) -> io::Result<TcpStream> {
        self.connect_with_ssh(None)
    }

    pub fn connect_with_ssh(&self, arguments: Option<&[String]>) -> io::Result<TcpStream> {
        self.validate_connect_material()?;
        let extension = if let Some(arguments) = arguments {
            let bytes = serde_json::to_vec(arguments)?;
            if bytes.len() > 16384
                || arguments.len() > 256
                || arguments.iter().any(|argument| argument.contains('\0'))
            {
                return Err(io::Error::other(
                    "The SSH request exceeds its argument bound. The operator can split the command and approve it again.",
                ));
            }
            format!(
                "Resolute-SSH: {}\r\n",
                base64::engine::general_purpose::STANDARD.encode(bytes)
            )
        } else {
            String::new()
        };
        let peer = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, self.port));
        let mut stream = TcpStream::connect_timeout(&peer,Duration::from_secs(10))
            .map_err(|_| io::Error::other("The approved network bridge did not answer. The operator must approve a fresh call or repair Resolute's bridge."))?;
        let credential =
            base64::engine::general_purpose::STANDARD.encode(format!("resolute:{}", self.token));
        let request = format!(
            "CONNECT {} HTTP/1.1\r\nHost: {}\r\nProxy-Authorization: Basic {}\r\n{}\r\n",
            self.authority, self.authority, credential, extension
        );
        stream.set_nonblocking(true)?;
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut remaining = request.as_bytes();
        while !remaining.is_empty() {
            handshake_ready(&stream, libc::POLLOUT, deadline)?;
            match stream.write(remaining) {
                Ok(0) => return Err(io::Error::other("The network bridge closed before accepting CONNECT. The operator must repair the bridge and approve a fresh call.")),
                Ok(count) => remaining = &remaining[count..],
                Err(why) if why.kind() == io::ErrorKind::Interrupted => continue,
                Err(why) if why.kind() == io::ErrorKind::WouldBlock => handshake_ready(&stream, libc::POLLOUT, deadline)?,
                Err(_) => return Err(io::Error::other("The network bridge could not accept CONNECT. The operator must repair the bridge and approve a fresh call.")),
            }
        }
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            if head.len() >= super::bridge::MAX_REQUEST_HEAD {
                return Err(io::Error::other(
                    "The network bridge sent an oversized response. The operator must repair the bridge before retrying.",
                ));
            }
            handshake_ready(&stream, libc::POLLIN, deadline)?;
            let mut byte = [0];
            match stream.read(&mut byte) {
                Ok(1) => head.push(byte[0]),
                Err(why) if why.kind() == io::ErrorKind::Interrupted => continue,
                Err(why) if why.kind() == io::ErrorKind::WouldBlock => handshake_ready(&stream, libc::POLLIN, deadline)?,
                _ => return Err(io::Error::other("The network bridge did not finish its CONNECT response. The operator must approve a fresh call.")),
            }
        }
        let line = head.split(|byte| *byte == b'\n').next().unwrap_or_default();
        let valid = line.starts_with(b"HTTP/1.1 200 ")
            || line == b"HTTP/1.1 200\r"
            || line.starts_with(b"HTTP/1.0 200 ")
            || line == b"HTTP/1.0 200\r";
        if !valid {
            return Err(io::Error::other(
                "The network bridge refused this CONNECT. The operator must approve the exact host and port in a fresh call.",
            ));
        }
        stream.set_nonblocking(false)?;
        Ok(stream)
    }
}

fn handshake_ready(stream: &TcpStream, events: libc::c_short, deadline: Instant) -> io::Result<()> {
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "The network bridge did not complete CONNECT within ten seconds. The operator can check the bridge and approve a fresh call."));
        }
        let mut descriptor = libc::pollfd { fd: stream.as_raw_fd(), events, revents: 0 };
        // SAFETY: descriptor holds one live stream descriptor throughout the bounded poll.
        let ready = unsafe { libc::poll(&mut descriptor, 1, remaining.as_millis().clamp(1, i32::MAX as u128) as i32) };
        if ready > 0 { return Ok(()); }
        if ready < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return Err(io::Error::other("The network bridge readiness check failed. The operator must repair the bridge before approving a fresh call."));
        }
    }
}

pub fn relay_stdio(stream: TcpStream) -> io::Result<()> {
    relay_stdio_with_idle(stream, None)
}
pub fn relay_stdio_with_idle(mut stream: TcpStream, idle: Option<Duration>) -> io::Result<()> {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut reading_input = true;
    let mut bytes = [0; 32768];
    loop {
        let mut fds = [
            libc::pollfd {
                fd: if reading_input { 0 } else { -1 },
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: stream.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        // SAFETY: both entries reference live descriptors or the ignored negative descriptor.
        let ready = unsafe {
            libc::poll(
                fds.as_mut_ptr(),
                fds.len() as libc::nfds_t,
                idle.map(|idle| idle.as_millis().min(i32::MAX as u128) as i32)
                    .unwrap_or(-1),
            )
        };
        if ready == 0 {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "The approved TCP tunnel reached its idle timeout. The operator can approve a fresh call with a longer timeout.",
            ));
        }
        if ready < 0 {
            let why = io::Error::last_os_error();
            if why.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(why);
        }
        if fds[0].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0 {
            match input.read(&mut bytes) {
                Ok(0) => {
                    reading_input = false;
                    stream.shutdown(Shutdown::Write)?;
                }
                Ok(count) => stream.write_all(&bytes[..count])?,
                Err(why) if why.kind() == io::ErrorKind::Interrupted => continue,
                Err(why) => return Err(why),
            }
        }
        if fds[1].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0 {
            match stream.read(&mut bytes) {
                Ok(0) => {
                    output.flush()?;
                    return Ok(());
                }
                Ok(count) => {
                    output.write_all(&bytes[..count])?;
                    output.flush()?;
                }
                Err(why) if why.kind() == io::ErrorKind::Interrupted => continue,
                Err(why) => return Err(why),
            }
        }
    }
}

pub fn from_environment() -> Result<Material, String> {
    let value=std::env::var(MATERIAL).map_err(|_| "No approved CONNECT material was supplied. The operator must approve a fresh network call.".to_string())?;
    let invalid = || {
        "The approved CONNECT material is invalid. The operator must approve a fresh network call."
            .to_string()
    };
    if value.len() > 4096 {
        return Err(invalid());
    }
    let parsed: serde_json::Value = serde_json::from_str(&value).map_err(|_| invalid())?;
    let object = parsed
        .as_object()
        .filter(|object| object.len() == 3)
        .ok_or_else(invalid)?;
    let material = Material {
        port: object
            .get("port")
            .and_then(serde_json::Value::as_u64)
            .and_then(|port| u16::try_from(port).ok())
            .ok_or_else(invalid)?,
        authority: object
            .get("authority")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(invalid)?
            .to_owned(),
        token: object
            .get("token")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(invalid)?
            .to_owned(),
    };
    material.validate_connect_material().map_err(|why| why.to_string())?;
    Ok(material)
}

pub fn run_from_environment() -> Result<(), String> {
    let stream = from_environment()?
        .connect_approved_door()
        .map_err(|why| why.to_string())?;
    relay_stdio(stream).map_err(|_| "The approved network tunnel closed while relaying bytes. The operator can retry with a fresh approval.".to_string())
}
