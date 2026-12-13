use std::io;
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

pub struct Relay {
    pub path: PathBuf,
    stop: Arc<AtomicBool>,
    upstream: UnixStream,
    client: Arc<Mutex<Option<UnixStream>>>,
    worker: Option<std::thread::JoinHandle<()>>,
}
impl Relay {
    pub fn start_agent_relay(root: &Path, mut agent: super::super::restricted_agent::Agent) -> io::Result<Self> {
        let path = root.join("agent.sock");
        let listener = UnixListener::bind(&path)?;
        listener.set_nonblocking(true)?;
        let upstream = agent.cancellation_handle()?;
        let stop = Arc::new(AtomicBool::new(false));
        let client = Arc::new(Mutex::new(None));
        let stopped = stop.clone();
        let held = client.clone();
        let worker = std::thread::Builder::new()
            .name("ssh-restricted-agent".into())
            .spawn(move || {
                while !stopped.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            if let Ok(copy) = stream.try_clone() {
                                *held.lock().unwrap_or_else(|error| error.into_inner()) =
                                    Some(copy);
                            }
                            let _ = agent.relay_agent_requests(&mut stream);
                            held.lock()
                                .unwrap_or_else(|error| error.into_inner())
                                .take();
                        }
                        Err(why) if why.kind() == io::ErrorKind::WouldBlock => {
                            std::thread::sleep(std::time::Duration::from_millis(10))
                        }
                        Err(_) => break,
                    }
                }
            })?;
        Ok(Self {
            path,
            stop,
            upstream,
            client,
            worker: Some(worker),
        })
    }
}
impl Drop for Relay {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.upstream.shutdown(Shutdown::Both);
        if let Some(client) = self
            .client
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .as_ref()
        {
            let _ = client.shutdown(Shutdown::Both);
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        let _ = std::fs::remove_file(&self.path);
    }
}
