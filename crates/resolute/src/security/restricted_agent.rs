use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

const MAX_FRAME: usize = 1024 * 1024;
const FAILURE: &[u8] = &[5];

fn read_agent_frame(stream: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut length = [0; 4];
    stream.read_exact(&mut length)?;
    let length = u32::from_be_bytes(length) as usize;
    if length == 0 || length > MAX_FRAME {
        return Err(io::Error::other(
            "The ssh-agent sent an invalid frame length. The operator must restart the agent for the Resolute service and retry.",
        ));
    }
    let mut body = vec![0; length];
    stream.read_exact(&mut body)?;
    Ok(body)
}

fn write_frame(stream: &mut impl Write, body: &[u8]) -> io::Result<()> {
    stream.write_all(&(body.len() as u32).to_be_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

fn string<'a>(body: &mut &'a [u8]) -> Option<&'a [u8]> {
    let length = u32::from_be_bytes(body.get(..4)?.try_into().ok()?) as usize;
    *body = body.get(4..)?;
    let value = body.get(..length)?;
    *body = body.get(length..)?;
    Some(value)
}

fn allowed_request(body: &[u8]) -> bool {
    if body == [11] {
        return true;
    }
    if body.first() != Some(&13) {
        return false;
    }
    let mut fields = &body[1..];
    let Some(key) = string(&mut fields) else {
        return false;
    };
    let Some(data) = string(&mut fields) else {
        return false;
    };
    !key.is_empty()
        && !data.is_empty()
        && fields.len() == 4
        && matches!(u32::from_be_bytes(fields.try_into().unwrap()), 0 | 2 | 4)
}

fn identities(body: &[u8]) -> Option<u32> {
    if body.first() != Some(&12) {
        return None;
    }
    let count = u32::from_be_bytes(body.get(1..5)?.try_into().ok()?);
    if count > 4096 {
        return None;
    }
    let mut fields = &body[5..];
    for _ in 0..count {
        if string(&mut fields)?.is_empty() {
            return None;
        }
        string(&mut fields)?;
    }
    fields.is_empty().then_some(count)
}

fn allowed_response(request: &[u8], response: &[u8]) -> bool {
    if response == FAILURE {
        return true;
    }
    if request == [11] {
        return identities(response).is_some();
    }
    if response.first() != Some(&14) {
        return false;
    }
    let mut fields = &response[1..];
    string(&mut fields).is_some_and(|signature| !signature.is_empty()) && fields.is_empty()
}

pub struct Agent {
    stream: UnixStream,
    pub path: PathBuf,
}

impl Agent {
    pub fn cancellation_handle(&self) -> io::Result<UnixStream> { self.stream.try_clone() }

    pub fn discover_loaded_agent() -> Result<Self, String> {
        let mut candidates = Vec::new();
        if let Some(path) = std::env::var_os("SSH_AUTH_SOCK").filter(|path| !path.is_empty()) {
            candidates.push(PathBuf::from(path));
        }
        if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from) {
            candidates.extend([
                runtime.join("ssh-agent.socket"),
                runtime.join("gcr/ssh"),
                runtime.join("keyring/ssh"),
            ]);
        }
        Self::from_candidates(&candidates)
    }

    pub fn from_candidates(candidates: &[PathBuf]) -> Result<Self, String> {
        for path in candidates {
            let Ok(mut stream) = UnixStream::connect(path) else {
                continue;
            };
            if stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .is_err()
                || stream
                    .set_write_timeout(Some(Duration::from_secs(2)))
                    .is_err()
            {
                continue;
            }
            if write_frame(&mut stream, &[11]).is_ok()
                && read_agent_frame(&mut stream)
                    .ok()
                    .and_then(|reply| identities(&reply))
                    .is_some_and(|count| count > 0)
            {
                if stream
                    .set_read_timeout(Some(Duration::from_secs(30)))
                    .is_err()
                    || stream
                        .set_write_timeout(Some(Duration::from_secs(30)))
                        .is_err()
                {
                    continue;
                }
                return Ok(Self {
                    stream,
                    path: path.clone(),
                });
            }
        }
        let tried = if candidates.is_empty() {
            "SSH_AUTH_SOCK and XDG_RUNTIME_DIR were unset".to_owned()
        } else {
            candidates
                .iter()
                .map(|path| crate::cli::ui::sanitize::strip_control(&path.to_string_lossy()))
                .collect::<Vec<_>>()
                .join(", ")
        };
        Err(format!(
            "No ssh-agent with your keys is running for the Resolute service. Tried: {tried}. The operator must start or expose an agent with a loaded key for the service; the manual section `Make your SSH agent available` explains how. Private key files are never read."
        ))
    }

    pub fn answer_agent_request(&mut self, request: &[u8]) -> io::Result<Vec<u8>> {
        if request.len() > MAX_FRAME || !allowed_request(request) {
            return Ok(FAILURE.to_vec());
        }
        write_frame(&mut self.stream, request)?;
        let response = read_agent_frame(&mut self.stream)?;
        Ok(if allowed_response(request, &response) {
            response
        } else {
            FAILURE.to_vec()
        })
    }

    pub fn relay_agent_requests(&mut self, client: &mut UnixStream) -> io::Result<()> {
        client.set_read_timeout(Some(Duration::from_secs(10)))?;
        client.set_write_timeout(Some(Duration::from_secs(10)))?;
        loop {
            let request = match read_agent_frame(client) {
                Ok(request) => request,
                Err(why)
                    if matches!(
                        why.kind(),
                        io::ErrorKind::UnexpectedEof | io::ErrorKind::ConnectionReset
                    ) =>
                {
                    return Ok(());
                }
                Err(why) => return Err(why),
            };
            let response = self.answer_agent_request(&request)?;
            write_frame(client, &response)?;
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    struct Root(PathBuf);
    impl std::ops::Deref for Root {
        type Target = std::path::Path;
        fn deref(&self) -> &Self::Target {
            &self.0
        }
    }
    impl Drop for Root {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn disposable_root() -> Option<Root> {
        let root = crate::storage::scratch::root();
        if crate::enforcement::free_bytes(&root) < crate::enforcement::SCRATCH_FLOOR + 65536 {
            crate::enforcement::stood_down(
                "SSH agent relay fixture",
                Some("the fixture filesystem is below the 10.5 GiB floor"),
                "ops/verify-ssh-transport-in-container.sh after the operator frees fixture space",
            );
            return None;
        }
        use std::os::unix::ffi::{OsStrExt, OsStringExt};
        let mut template = root
            .join("agent-relay-XXXXXX")
            .as_os_str()
            .as_bytes()
            .to_vec();
        template.push(0);
        // SAFETY: the writable, terminated template remains live while mkdtemp creates its private directory atomically.
        let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        assert!(!made.is_null(), "{}", io::Error::last_os_error());
        template.pop();
        let root = PathBuf::from(std::ffi::OsString::from_vec(template));
        Some(Root(root))
    }

    fn identities_reply() -> Vec<u8> {
        let mut reply = vec![12];
        reply.extend_from_slice(&1u32.to_be_bytes());
        for field in [b"public-key".as_slice(), b"transport-key".as_slice()] {
            reply.extend_from_slice(&(field.len() as u32).to_be_bytes());
            reply.extend_from_slice(field);
        }
        reply
    }

    #[test]
    fn only_identity_and_sign_requests_reach_the_operator_agent() {
        let Some(root) = disposable_root() else {
            return;
        };
        let path = root.join("agent");
        let listener = UnixListener::bind(&path).unwrap();
        let forbidden = Arc::new(AtomicUsize::new(0));
        let observed = forbidden.clone();
        let allowed = Arc::new(AtomicUsize::new(0));
        let forwarded = allowed.clone();
        let server = std::thread::spawn(move || {
            let (mut client, _) = listener.accept().unwrap();
            while let Ok(request) = read_agent_frame(&mut client) {
                let reply = match request.first() {
                    Some(11) => {
                        forwarded.fetch_add(1, Ordering::SeqCst);
                        identities_reply()
                    }
                    Some(13) => {
                        forwarded.fetch_add(1, Ordering::SeqCst);
                        let mut reply = vec![14];
                        reply.extend_from_slice(&9u32.to_be_bytes());
                        reply.extend_from_slice(b"signature");
                        reply
                    }
                    _ => {
                        observed.fetch_add(1, Ordering::SeqCst);
                        vec![5]
                    }
                };
                write_frame(&mut client, &reply).unwrap();
            }
        });
        let mut agent = Agent::from_candidates(&[path]).unwrap();
        assert_eq!(agent.answer_agent_request(&vec![13; MAX_FRAME + 1]).unwrap(), [5]);
        let (mut client, mut inlet) = UnixStream::pair().unwrap();
        let relay = std::thread::spawn(move || agent.relay_agent_requests(&mut inlet).unwrap());
        fn exchange(client: &mut UnixStream, request: &[u8]) -> Vec<u8> {
            write_frame(client, request).unwrap();
            read_agent_frame(client).unwrap()
        }
        assert_eq!(exchange(&mut client, &[11]), identities_reply());
        let mut signing = vec![13];
        for field in [b"public-key".as_slice(), b"challenge".as_slice()] {
            signing.extend_from_slice(&(field.len() as u32).to_be_bytes());
            signing.extend_from_slice(field);
        }
        signing.extend_from_slice(&0u32.to_be_bytes());
        assert_eq!(exchange(&mut client, &signing)[0], 14);
        for message in 0..=255u8 {
            if message != 11 {
                assert_eq!(
                    exchange(&mut client, &[message]),
                    [5],
                    "forbidden or malformed message {message}"
                );
            }
        }
        drop(client);
        relay.join().unwrap();
        server.join().unwrap();
        assert_eq!(
            forbidden.load(Ordering::SeqCst),
            0,
            "the real agent received a forbidden message"
        );
        assert_eq!(
            allowed.load(Ordering::SeqCst),
            3,
            "the identity/sign control did not traverse the relay"
        );
        eprintln!(
            "measured actual Unix agent traffic: identities/sign forwarded, mutation/lock/extensions/malformed requests not forwarded"
        );
    }

    #[test]
    fn discovery_skips_an_agent_without_loaded_keys() {
        let Some(root) = disposable_root() else {
            return;
        };
        let empty_path = root.join("empty");
        let loaded_path = root.join("loaded");
        let empty = UnixListener::bind(&empty_path).unwrap();
        let loaded = UnixListener::bind(&loaded_path).unwrap();
        let first = std::thread::spawn(move || {
            let (mut client, _) = empty.accept().unwrap();
            assert_eq!(read_agent_frame(&mut client).unwrap(), [11]);
            write_frame(&mut client, &[12, 0, 0, 0, 0]).unwrap();
        });
        let second = std::thread::spawn(move || {
            let (mut client, _) = loaded.accept().unwrap();
            assert_eq!(read_agent_frame(&mut client).unwrap(), [11]);
            write_frame(&mut client, &identities_reply()).unwrap();
        });
        let agent = Agent::from_candidates(&[root.join("absent"), empty_path, loaded_path.clone()])
            .unwrap();
        assert_eq!(agent.path, loaded_path);
        drop(agent);
        first.join().unwrap();
        second.join().unwrap();
    }

    #[test]
    fn invalid_agent_frames_and_signing_flags_are_refused() {
        let mut bytes = std::io::Cursor::new([0, 0, 0, 0]);
        assert!(read_agent_frame(&mut bytes).is_err());
        let mut bytes = std::io::Cursor::new(((MAX_FRAME + 1) as u32).to_be_bytes());
        assert!(read_agent_frame(&mut bytes).is_err());
        for flags in [1u32, 3, 8, u32::MAX] {
            let mut body = vec![13];
            for field in [b"key".as_slice(), b"data".as_slice()] {
                body.extend_from_slice(&(field.len() as u32).to_be_bytes());
                body.extend_from_slice(field);
            }
            body.extend_from_slice(&flags.to_be_bytes());
            assert!(!allowed_request(&body));
        }
        assert!(identities(&[12, 0, 0, 16, 1]).is_none());
    }
    #[test]
    fn a_real_ssh_agent_signs_without_exposing_or_removing_its_private_key() {
        use std::os::unix::fs::PermissionsExt;
        use std::process::{Command, Stdio};
        for program in [
            "/usr/bin/ssh-agent",
            "/usr/bin/ssh-keygen",
            "/usr/bin/ssh-add",
        ] {
            if !std::path::Path::new(program).is_file() {
                crate::enforcement::stood_down(
                    "real SSH agent signing",
                    Some("OpenSSH agent/client tools are not installed"),
                    "ops/verify-ssh-transport-in-container.sh",
                );
                return;
            }
        }
        let Some(root) = disposable_root() else {
            return;
        };
        struct Running(std::process::Child);
        impl Drop for Running {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let key = root.join("identity");
        let path = root.join("agent");
        assert!(
            Command::new("/usr/bin/ssh-keygen")
                .args(["-q", "-t", "ed25519", "-N", "", "-C", "transport-key", "-f"])
                .arg(&key)
                .status()
                .unwrap()
                .success()
        );
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
        let mut running = Running(
            Command::new("/usr/bin/ssh-agent")
                .args(["-D", "-a"])
                .arg(&path)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let until = std::time::Instant::now() + Duration::from_secs(3);
        while !path.exists() {
            assert!(
                running.0.try_wait().unwrap().is_none(),
                "the disposable ssh-agent exited before listening"
            );
            assert!(
                std::time::Instant::now() < until,
                "the disposable ssh-agent never listened"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        let loaded = Command::new("/usr/bin/ssh-add")
            .arg(&key)
            .env("SSH_AUTH_SOCK", &path)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(
            loaded.status.success(),
            "{}",
            String::from_utf8_lossy(&loaded.stderr)
        );
        let mut agent = Agent::from_candidates(&[path]).unwrap();
        let reply = agent.answer_agent_request(&[11]).unwrap();
        assert_eq!(identities(&reply), Some(1));
        let mut fields = &reply[5..];
        let public = string(&mut fields).unwrap().to_vec();
        let challenge = b"approved-transport-challenge";
        let mut request = vec![13];
        for value in [public.as_slice(), challenge.as_slice()] {
            request.extend_from_slice(&(value.len() as u32).to_be_bytes());
            request.extend_from_slice(value);
        }
        request.extend_from_slice(&0u32.to_be_bytes());
        let reply = agent.answer_agent_request(&request).unwrap();
        assert_eq!(reply[0], 14);
        let mut fields = &reply[1..];
        let mut signature = string(&mut fields).unwrap();
        assert_eq!(string(&mut signature).unwrap(), b"ssh-ed25519");
        let signature = string(&mut signature).unwrap();
        let mut fields = public.as_slice();
        assert_eq!(string(&mut fields).unwrap(), b"ssh-ed25519");
        let public: [u8; 32] = string(&mut fields).unwrap().try_into().unwrap();
        use ed25519_dalek::Verifier;
        let key = ed25519_dalek::VerifyingKey::from_bytes(&public).unwrap();
        key.verify(
            challenge,
            &ed25519_dalek::Signature::from_slice(signature).unwrap(),
        )
        .unwrap();
        assert_eq!(agent.answer_agent_request(&[19]).unwrap(), [5]);
        assert_eq!(
            identities(&agent.answer_agent_request(&[11]).unwrap()),
            Some(1),
            "a forbidden remove-all request deleted the real agent key"
        );
        drop(agent);
        drop(running);
        eprintln!(
            "measured real ssh-agent identities, verified Ed25519 signature and refused remove-all while the loaded key remained present"
        );
    }
}
