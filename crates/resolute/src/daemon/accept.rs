use crate::sandbox::kill::{Lineage, lineage_of};

pub const CONTROL_SOCKET_RULE: &str = "a connection to the control socket is refused if the \
     process that opened it is a tool this daemon is running, or a descendant of one; the \
     daemon decides that from the kernel's own answer about the peer, never from anything the \
     client says, and it says so in the refusal and in the daemon log, naming the session the \
     tool belongs to";

pub struct Admission {
    pub peer: Option<u32>,
    pub lineage: Lineage,
    pub took: std::time::Duration,
}

impl Admission {
    pub fn admitted(&self) -> bool {
        self.lineage.admits()
    }

    fn placed(&self) -> String {
        match self.peer {
            Some(peer) => self.lineage.describe(peer),
            None => "the kernel reported no pid for the peer; unknown is refused".to_string(),
        }
    }

    pub fn log_line(&self) -> String {
        format!(
            "refused a connection on the control socket: {}. The socket admits the \
             operator's own shell only, and this decision came from the kernel's record of the \
             connecting process ({}us)",
            self.placed(),
            self.took.as_micros()
        )
    }

    pub fn refusal(&self) -> String {
        format!("{} This refusal is recorded in the daemon log.", self.refusal_on("control socket", "shell"))
    }

    pub fn refusal_on(&self, socket: &str, served: &str) -> String {
        format!(
            "Refused: this connection was opened by a process the daemon will not serve: {}. \
             The {socket} is for the operator's own {served}. A tool cannot read or change \
             configuration, secrets, or other sessions through it, and retrying will not change \
             that, because the answer comes from the kernel's record of which process connected. \
             If the task needs one of those changed, say exactly what is needed in your result and \
             let the operator do it.",
            self.placed()
        )
    }
}

pub fn examine(peer: Option<u32>) -> Admission {
    let started = std::time::Instant::now();
    let lineage = match peer {
        Some(pid) => lineage_of(pid),
        None => Lineage::Unknown {
            reason: "the kernel reported no pid for the peer".to_string(),
        },
    };
    Admission {
        peer,
        lineage,
        took: started.elapsed(),
    }
}

pub fn admit(
    stream: tokio::net::UnixStream,
    log: &super::log::DaemonLog,
) -> Option<tokio::net::UnixStream> {
    let peer = stream
        .peer_cred()
        .ok()
        .and_then(|cred| cred.pid())
        .and_then(|pid| u32::try_from(pid).ok())
        .filter(|pid| *pid > 0);
    let admission = examine(peer);
    if admission.admitted() {
        return Some(stream);
    }
    log.error(&admission.log_line());
    let message = super::protocol::ServerMessage::Error {
        message: admission.refusal(),
    };
    if let Ok(stream) = stream.into_std() {
        deliver_refusal(stream, super::protocol::encode(&super::protocol::with_a_reason(message.to_json(), super::protocol::REFUSED_CONNECTION)));
    }
    None
}

pub const REFUSAL_HELD_OPEN: std::time::Duration = std::time::Duration::from_secs(2);

const MOST_REFUSALS_HELD_OPEN: usize = 16;

static REFUSALS_HELD_OPEN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub fn deliver_refusal(stream: std::os::unix::net::UnixStream, told: String) {
    use std::io::{Read, Write};
    use std::sync::atomic::Ordering;

    if REFUSALS_HELD_OPEN.fetch_add(1, Ordering::SeqCst) >= MOST_REFUSALS_HELD_OPEN {
        REFUSALS_HELD_OPEN.fetch_sub(1, Ordering::SeqCst);
        let _ = stream.set_nonblocking(true);
        let _ = (&stream).write(told.as_bytes());
        return;
    }
    std::thread::spawn(move || {
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_write_timeout(Some(REFUSAL_HELD_OPEN));
        let _ = stream.set_read_timeout(Some(REFUSAL_HELD_OPEN));
        let _ = (&stream).write_all(told.as_bytes());
        let _ = stream.shutdown(std::net::Shutdown::Write);
        let deadline = std::time::Instant::now() + REFUSAL_HELD_OPEN;
        let mut drained = [0u8; 4096];
        while std::time::Instant::now() < deadline {
            match (&stream).read(&mut drained) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
        REFUSALS_HELD_OPEN.fetch_sub(1, Ordering::SeqCst);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn the_peer_check_refuses_an_owned_tool_without_a_filesystem_boundary() {
        let measured = std::time::Instant::now();
        let session = format!("peer-check-{}", crate::session::live::new_id());
        let _session = crate::sandbox::kill::session_processes_scoped(&session);
        let operator = examine(Some(std::process::id()));
        assert!(operator.admitted(), "the operator control was refused: {}", operator.refusal());
        let mut command = std::process::Command::new("sleep");
        command.arg("30");
        let mut child = crate::sandbox::kill::spawn_owned(&mut command).unwrap();
        let tool_pid = child.id();
        let admission = examine(Some(tool_pid));
        let _ = child.kill();
        let _ = child.wait();
        crate::sandbox::kill::forget_child(child.id());
        eprintln!("measured operator peer {:?} admitted={}, owned tool peer {tool_pid} admitted={} without a filesystem boundary in {:?}; {}", operator.peer, operator.admitted(), admission.admitted(), measured.elapsed(), admission.log_line());
        assert!(!admission.admitted(), "the owned tool passed the daemon's peer check");
        assert!(admission.log_line().contains(&session), "{}", admission.log_line());
        assert!(admission.refusal().contains("operator's own shell"), "{}", admission.refusal());
    }

    #[test]
    fn a_refused_client_that_writes_after_the_refusal_still_reads_why() {
        let (held, client) = std::os::unix::net::UnixStream::pair().unwrap();
        deliver_refusal(held, "refused\n".to_string());
        std::thread::sleep(std::time::Duration::from_millis(200));
        (&client)
            .write_all(b"{\"type\":\"secret.set\"}\n")
            .expect("the client's line met a closed socket, so it never reads the refusal");
        client.set_read_timeout(Some(REFUSAL_HELD_OPEN * 2)).unwrap();
        let mut said = String::new();
        (&client).read_to_string(&mut said).unwrap();
        assert_eq!(said, "refused\n");
    }
}

pub const FIRST_PAUSE: std::time::Duration = std::time::Duration::from_millis(100);
pub const LONGEST_PAUSE: std::time::Duration = std::time::Duration::from_secs(2);

pub struct Refusals {
    listener: &'static str,
    pause: std::time::Duration,
    said: Option<String>,
}

impl Refusals {
    pub fn on(listener: &'static str) -> Refusals {
        Refusals { listener, pause: FIRST_PAUSE, said: None }
    }

    pub fn accept_failed(&mut self, err: &std::io::Error) -> (std::time::Duration, Option<String>) {
        let out_of_descriptors = matches!(err.raw_os_error(), Some(libc::EMFILE | libc::ENFILE));
        let said = format!(
            "{}: a connection could not be taken ({err}){}. It is tried again after a pause that grows to {}s while this lasts.",
            self.listener,
            if out_of_descriptors {
                ": the daemon has run out of file descriptors. Raise its limit (`ulimit -n`, or `LimitNOFILE=` in its service unit), or end some sessions"
            } else {
                ""
            },
            LONGEST_PAUSE.as_secs()
        );
        let tell = (self.said.as_deref() != Some(said.as_str())).then(|| said.clone());
        self.said = Some(said);
        let pause = self.pause;
        self.pause = (self.pause * 2).min(LONGEST_PAUSE);
        (pause, tell)
    }

    pub fn took_one(&mut self) -> Option<String> {
        self.pause = FIRST_PAUSE;
        self.said.take().map(|_| format!("{}: connections are taken again.", self.listener))
    }
}

#[cfg(test)]
mod refusal_tests {
    use super::*;

    #[test]
    fn a_listener_out_of_descriptors_says_so_once_and_pauses_between_tries() {
        let mut refusals = Refusals::on("the control socket");
        let emfile = std::io::Error::from_raw_os_error(libc::EMFILE);
        let mut said = Vec::new();
        let mut waited = std::time::Duration::ZERO;
        for _ in 0..1000 {
            let (pause, tell) = refusals.accept_failed(&emfile);
            waited += pause;
            said.extend(tell);
        }
        assert_eq!(said.len(), 1, "a listener that kept failing logged {} lines: {said:?}", said.len());
        assert!(said[0].contains("ulimit -n") && said[0].contains("the control socket"), "{}", said[0]);
        assert!(waited >= LONGEST_PAUSE * 990, "1000 failed accepts waited only {waited:?} between them");
        let back = refusals.took_one();
        assert!(back.as_deref().is_some_and(|back| back.contains("taken again")), "{back:?}");
        assert_eq!(refusals.took_one(), None, "a listener that was never failing said it recovered");
        assert_eq!(refusals.accept_failed(&emfile).0, FIRST_PAUSE, "the pause did not start again small after a connection was taken");
    }

    #[test]
    fn a_different_accept_error_is_said_as_a_change() {
        let mut refusals = Refusals::on("the dashboard");
        let first = refusals.accept_failed(&std::io::Error::from_raw_os_error(libc::EMFILE)).1;
        let second = refusals.accept_failed(&std::io::Error::from_raw_os_error(libc::ENOBUFS)).1;
        assert!(first.is_some() && second.is_some(), "a change of error was not said: {first:?} {second:?}");
    }
}
