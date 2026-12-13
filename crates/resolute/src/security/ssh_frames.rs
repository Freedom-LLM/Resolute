use std::io::{self, Read, Write};

pub const INPUT: u8 = 0;
pub const INPUT_END: u8 = 1;
pub const OUTPUT: u8 = 2;
pub const ERROR: u8 = 3;
pub const EXIT: u8 = 4;
const MAX_FRAME: usize = 1024 * 1024;

pub fn read_ssh_frame(from: &mut impl Read) -> io::Result<(u8, Vec<u8>)> {
    let mut head = [0; 5];
    from.read_exact(&mut head)?;
    let length = u32::from_be_bytes(head[1..].try_into().unwrap()) as usize;
    if length > MAX_FRAME {
        return Err(io::Error::other(
            "The SSH transport sent an oversized frame. The operator can approve a fresh call after checking the remote command.",
        ));
    }
    let mut body = vec![0; length];
    from.read_exact(&mut body)?;
    Ok((head[0], body))
}

pub fn write_ssh_frame(to: &mut impl Write, tag: u8, body: &[u8]) -> io::Result<()> {
    if body.len() > MAX_FRAME {
        return Err(io::Error::other(
            "The SSH transport output exceeded its frame bound. The operator can split the remote command and retry.",
        ));
    }
    let mut head = [0; 5];
    head[0] = tag;
    head[1..].copy_from_slice(&(body.len() as u32).to_be_bytes());
    to.write_all(&head)?;
    to.write_all(body)?;
    to.flush()
}

pub fn relay_ssh_frames(mut stream: std::net::TcpStream) -> io::Result<i32> {
    let stopping = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stopped = stopping.clone();
    let input = stream.try_clone()?;
    let input = std::thread::spawn(move || {
        let mut input = input;
        let mut stdin = io::stdin().lock();
        let mut bytes = [0; 32768];
        loop {
            if stopped.load(std::sync::atomic::Ordering::Acquire) {
                return Ok(());
            }
            let mut poll = libc::pollfd {
                fd: 0,
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: poll points to one initialized entry for the process stdin descriptor.
            let ready = unsafe { libc::poll(&mut poll, 1, 100) };
            if ready < 0 {
                let why = io::Error::last_os_error();
                if why.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(why);
            }
            if ready == 0 {
                continue;
            }
            match stdin.read(&mut bytes) {
                Ok(0) => return write_ssh_frame(&mut input, INPUT_END, &[]),
                Ok(count) => write_ssh_frame(&mut input, INPUT, &bytes[..count])?,
                Err(why) if why.kind() == io::ErrorKind::Interrupted => continue,
                Err(why) => return Err(why),
            }
        }
    });
    stream.set_write_timeout(Some(std::time::Duration::from_secs(2)))?;
    let mut stdout = io::stdout().lock();
    let mut stderr = io::stderr().lock();
    let result = loop {
        let (tag, body) = match read_ssh_frame(&mut stream) {
            Ok(frame) => frame,
            Err(why) => break Err(why),
        };
        let result = match tag {
            OUTPUT => stdout.write_all(&body).and_then(|()| stdout.flush()),
            ERROR => stderr.write_all(&body).and_then(|()| stderr.flush()),
            EXIT if body.len() == 4 => {
                let status = i32::from_be_bytes(body.try_into().unwrap());
                break u8::try_from(status).map(i32::from).map_err(|_| io::Error::other("The SSH transport sent an invalid exit status. The operator can approve a fresh call after checking the Resolute installation."));
            }
            _ => Err(io::Error::other(
                "The SSH transport sent an invalid response. The operator can approve a fresh call after checking the Resolute installation.",
            )),
        };
        if let Err(why) = result {
            break Err(why);
        }
    };
    stopping.store(true, std::sync::atomic::Ordering::Release);
    let _ = stream.shutdown(std::net::Shutdown::Both);
    let _ = input.join();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stdout_stderr_and_exit_frames_survive_fragmented_reads() {
        struct Fragmented(std::io::Cursor<Vec<u8>>);
        impl Read for Fragmented {
            fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
                let count = bytes.len().min(1);
                self.0.read(&mut bytes[..count])
            }
        }
        let mut bytes = Vec::new();
        for (tag, body) in [
            (OUTPUT, b"out".as_slice()),
            (ERROR, b"err".as_slice()),
            (EXIT, 7i32.to_be_bytes().as_slice()),
        ] {
            write_ssh_frame(&mut bytes, tag, body).unwrap();
        }
        let mut bytes = Fragmented(std::io::Cursor::new(bytes));
        assert_eq!(read_ssh_frame(&mut bytes).unwrap(), (OUTPUT, b"out".to_vec()));
        assert_eq!(read_ssh_frame(&mut bytes).unwrap(), (ERROR, b"err".to_vec()));
        assert_eq!(
            read_ssh_frame(&mut bytes).unwrap(),
            (EXIT, 7i32.to_be_bytes().to_vec())
        );
        assert!(read_ssh_frame(&mut bytes).is_err());
    }
    #[test]
    fn truncated_and_oversized_frames_fail_before_being_used() {
        for bytes in [
            vec![],
            vec![INPUT],
            vec![INPUT, 0, 0, 0, 2, 1],
            vec![OUTPUT, 0xff, 0xff, 0xff, 0xff],
        ] {
            assert!(read_ssh_frame(&mut std::io::Cursor::new(bytes)).is_err());
        }
        assert!(write_ssh_frame(&mut Vec::new(), OUTPUT, &vec![0; MAX_FRAME + 1]).is_err());
    }
}
