use std::collections::HashMap;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

const SO_SNDTIMEO_NEW: u32 = 67;

pub struct Filter {
    instructions: Vec<libc::sock_filter>,
}

impl Filter {
    pub fn transport_socket_filter() -> Self {
        let stmt = |code, k| libc::sock_filter {
            code,
            jt: 0,
            jf: 0,
            k,
        };
        let jump = |k, jt, jf| libc::sock_filter {
            code: 0x15,
            jt,
            jf,
            k,
        };
        #[cfg(target_arch = "x86_64")]
        let arch = 0xc000003e;
        #[cfg(target_arch = "aarch64")]
        let arch = 0xc00000b7;
        let mut instructions = vec![
            stmt(0x20, 4),
            jump(arch, 1, 0),
            stmt(0x06, libc::SECCOMP_RET_KILL_PROCESS),
            stmt(0x20, 0),
        ];
        instructions.extend([
            jump(libc::SYS_socketpair as u32, 0, 10),
            stmt(0x20, 16),
            jump(libc::AF_UNIX as u32, 0, 6),
            stmt(0x20, 24),
            stmt(0x54, !(libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK) as u32),
            jump(libc::SOCK_STREAM as u32, 0, 3),
            stmt(0x20, 32),
            jump(0, 2, 0),
            stmt(0x06, libc::SECCOMP_RET_ERRNO | libc::EPERM as u32),
            stmt(0x06, libc::SECCOMP_RET_ERRNO | libc::EPERM as u32),
            stmt(0x20, 0),
        ]);
        for nr in [libc::SYS_socket, libc::SYS_connect] {
            instructions.push(jump(nr as u32, 0, 1));
            instructions.push(stmt(0x06, libc::SECCOMP_RET_USER_NOTIF));
        }
        for nr in [
            libc::SYS_bind,
            libc::SYS_listen,
            libc::SYS_accept,
            libc::SYS_accept4,
            libc::SYS_setpgid,
            libc::SYS_setsid,
        ] {
            instructions.push(jump(nr as u32, 0, 1));
            instructions.push(stmt(0x06, libc::SECCOMP_RET_ERRNO | libc::EPERM as u32));
        }
        instructions.extend([
            jump(libc::SYS_setsockopt as u32, 0, 6),
            stmt(0x20, 24),
            jump(libc::SOL_SOCKET as u32, 0, 4),
            stmt(0x20, 32),
            jump(libc::SO_SNDTIMEO as u32, 1, 0),
            jump(SO_SNDTIMEO_NEW, 0, 1),
            stmt(0x06, libc::SECCOMP_RET_ERRNO | libc::EPERM as u32),
        ]);
        instructions.push(stmt(0x06, libc::SECCOMP_RET_ALLOW));
        Self { instructions }
    }

    pub fn install_broker_filter(&self) -> io::Result<OwnedFd> {
        let program = libc::sock_fprog {
            len: self.instructions.len() as u16,
            filter: self.instructions.as_ptr() as *mut libc::sock_filter,
        };
        // SAFETY: the program and its instructions remain valid through the synchronous syscall.
        let fd = unsafe {
            libc::syscall(
                libc::SYS_seccomp,
                libc::SECCOMP_SET_MODE_FILTER,
                libc::SECCOMP_FILTER_FLAG_NEW_LISTENER,
                &program,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: seccomp returned a new owned notification descriptor.
        Ok(unsafe { OwnedFd::from_raw_fd(fd as RawFd) })
    }
}

struct Socket {
    fd: OwnedFd,
    family: i32,
    connected: bool,
}

pub struct Broker {
    notification: OwnedFd,
    relay: Option<Vec<u8>>,
    door: u16,
    sockets: HashMap<(u32, i32), Socket>,
    issued: usize,
}

impl Broker {
    pub fn transport_socket_broker(notification: OwnedFd, relay: Option<&Path>, door: u16) -> io::Result<Self> {
        let relay = relay.map(|path| path.as_os_str().as_bytes().to_vec());
        if relay.as_ref().is_some_and(|path| path.is_empty() || path.len() > 100 || path.contains(&0)) || door == 0 {
            return Err(io::Error::other(
                "The SSH relay configuration is invalid. The operator must retry the approved call.",
            ));
        }
        Ok(Self {
            notification,
            relay,
            door,
            sockets: HashMap::new(),
            issued: 0,
        })
    }

    fn valid(&self, id: u64) -> bool {
        // SAFETY: id points to an initialized notification identifier and the listener is live.
        (unsafe {
            libc::ioctl(
                self.notification.as_raw_fd(),
                libc::SECCOMP_IOCTL_NOTIF_ID_VALID,
                &id,
            )
        }) == 0
    }

    fn answer_notification(&self, id: u64, value: i64, error: i32) -> io::Result<()> {
        let mut response = libc::seccomp_notif_resp {
            id,
            val: value,
            error: -error,
            flags: 0,
        };
        // SAFETY: response has the kernel response layout and the listener stays owned.
        let result = unsafe {
            libc::ioctl(
                self.notification.as_raw_fd(),
                libc::SECCOMP_IOCTL_NOTIF_SEND,
                &mut response,
            )
        };
        if result == 0 {
            return Ok(());
        }
        let why = io::Error::last_os_error();
        if why.raw_os_error() == Some(libc::ENOENT) {
            Ok(())
        } else {
            Err(why)
        }
    }

    fn create_stream_socket(&mut self, request: &libc::seccomp_notif) -> io::Result<()> {
        let args = request.data.args;
        let family = args[0] as i32;
        let kind = args[1] as i32;
        if self.issued >= 64
            || !matches!(family, libc::AF_UNIX | libc::AF_INET)
            || family == libc::AF_UNIX && self.relay.is_none()
            || kind & !(libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK) != libc::SOCK_STREAM
            || args[2] != 0
        {
            return self.answer_notification(request.id, 0, libc::EPERM);
        }
        // SAFETY: socket arguments are restricted to local or IPv4 stream sockets.
        let fd = unsafe { libc::socket(family, kind | libc::SOCK_CLOEXEC, 0) };
        if fd < 0 {
            return self.answer_notification(
                request.id,
                0,
                io::Error::last_os_error()
                    .raw_os_error()
                    .unwrap_or(libc::EPERM),
            );
        }
        // SAFETY: socket returned a new owned descriptor.
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let timeout = libc::timeval { tv_sec: 1, tv_usec: 0 };
        // SAFETY: timeout has the socket option's expected layout and both arguments stay live.
        let result = unsafe {
            libc::setsockopt(fd.as_raw_fd(), libc::SOL_SOCKET, libc::SO_SNDTIMEO,
                (&timeout as *const libc::timeval).cast(), std::mem::size_of_val(&timeout) as _)
        };
        if result != 0 {
            return self.answer_notification(request.id, 0, io::Error::last_os_error().raw_os_error().unwrap_or(libc::EPERM));
        }
        let mut add = libc::seccomp_notif_addfd {
            id: request.id,
            flags: libc::SECCOMP_ADDFD_FLAG_SEND as u32,
            srcfd: fd.as_raw_fd() as u32,
            newfd: 0,
            newfd_flags: if kind & libc::SOCK_CLOEXEC != 0 {
                libc::O_CLOEXEC as u32
            } else {
                0
            },
        };
        // SAFETY: add describes an owned live socket and an outstanding notification; SEND completes that notification atomically.
        let child_fd = unsafe {
            libc::ioctl(
                self.notification.as_raw_fd(),
                libc::SECCOMP_IOCTL_NOTIF_ADDFD,
                &mut add,
            )
        };
        if child_fd < 0 {
            let why = io::Error::last_os_error();
            if why.raw_os_error() == Some(libc::ENOENT) {
                return Ok(());
            }
            return self.answer_notification(request.id, 0, libc::EPERM);
        }
        self.issued += 1;
        self.sockets.insert(
            (request.pid, child_fd),
            Socket {
                fd,
                family,
                connected: false,
            },
        );
        Ok(())
    }

    fn connect_permitted_socket(&mut self, request: &libc::seccomp_notif) -> io::Result<()> {
        let args = request.data.args;
        let length = args[2] as usize;
        if !(2..=128).contains(&length) || !self.valid(request.id) {
            return self.answer_notification(request.id, 0, libc::EPERM);
        }
        let mut address = [0u8; 128];
        let local = libc::iovec {
            iov_base: address.as_mut_ptr().cast(),
            iov_len: length,
        };
        let remote = libc::iovec {
            iov_base: args[1] as usize as *mut libc::c_void,
            iov_len: length,
        };
        // SAFETY: the destination buffer is bounded and writable; process_vm_readv validates the untrusted source mapping.
        let read = unsafe { libc::process_vm_readv(request.pid as i32, &local, 1, &remote, 1, 0) };
        if read != length as isize || !self.valid(request.id) {
            return self.answer_notification(request.id, 0, libc::EFAULT);
        }
        let Some(socket) = self.sockets.get_mut(&(request.pid, args[0] as i32)) else {
            return self.answer_notification(request.id, 0, libc::EPERM);
        };
        if socket.connected {
            return self.answer_notification(request.id, 0, libc::EISCONN);
        }
        let family = u16::from_ne_bytes(address[..2].try_into().unwrap()) as i32;
        let result = if family == libc::AF_UNIX
            && socket.family == libc::AF_UNIX
            && let Some(relay) = &self.relay
            && length >= relay.len() + 3
            && address[2..2 + relay.len()] == *relay
            && address[2 + relay.len()] == 0
        {
            // SAFETY: zeroing initializes sockaddr_un and the checked relay path fits sun_path.
            let mut target: libc::sockaddr_un = unsafe { std::mem::zeroed() };
            target.sun_family = libc::AF_UNIX as _;
            for (to, from) in target.sun_path.iter_mut().zip(relay.iter()) {
                *to = *from as libc::c_char;
            }
            // SAFETY: target is initialized, its pathname is terminated, and the parent-owned socket is live.
            unsafe {
                libc::connect(
                    socket.fd.as_raw_fd(),
                    (&target as *const libc::sockaddr_un).cast(),
                    (2 + relay.len() + 1) as libc::socklen_t,
                )
            }
        } else if family == libc::AF_INET
            && socket.family == libc::AF_INET
            && length == std::mem::size_of::<libc::sockaddr_in>()
            && address[2..4] == self.door.to_be_bytes()
            && address[4..8] == [127, 0, 0, 1]
        {
            let target = libc::sockaddr_in {
                sin_family: libc::AF_INET as _,
                sin_port: self.door.to_be(),
                sin_addr: libc::in_addr {
                    s_addr: u32::from_ne_bytes([127, 0, 0, 1]),
                },
                sin_zero: [0; 8],
            };
            // SAFETY: target is a fixed initialized loopback address and the parent-owned socket is live.
            unsafe {
                libc::connect(
                    socket.fd.as_raw_fd(),
                    (&target as *const libc::sockaddr_in).cast(),
                    std::mem::size_of_val(&target) as _,
                )
            }
        } else {
            return self.answer_notification(request.id, 0, libc::EPERM);
        };
        let error = if result == 0 {
            0
        } else {
            io::Error::last_os_error()
                .raw_os_error()
                .unwrap_or(libc::EPERM)
        };
        socket.connected = result == 0 || error == libc::EINPROGRESS;
        self.answer_notification(request.id, 0, error)
    }

    pub fn run_transport_broker(mut self, stopping: Arc<AtomicBool>) -> io::Result<()> {
        while !stopping.load(Ordering::Acquire) {
            let mut poll = libc::pollfd {
                fd: self.notification.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: poll points to one initialized descriptor entry whose listener stays owned.
            let ready = unsafe { libc::poll(&mut poll, 1, 50) };
            if ready < 0 {
                if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(io::Error::last_os_error());
            }
            if ready == 0 {
                continue;
            }
            if poll.revents & libc::POLLHUP != 0 {
                return Ok(());
            }
            // SAFETY: zero initializes all fields the kernel reads and writes in seccomp_notif.
            let mut request: libc::seccomp_notif = unsafe { std::mem::zeroed() };
            // SAFETY: request is the kernel notification layout and the listener stays live.
            if unsafe {
                libc::ioctl(
                    self.notification.as_raw_fd(),
                    libc::SECCOMP_IOCTL_NOTIF_RECV,
                    &mut request,
                )
            } < 0
            {
                let why = io::Error::last_os_error();
                if matches!(why.raw_os_error(), Some(libc::EINTR) | Some(libc::ENOENT)) {
                    continue;
                }
                return Err(why);
            }
            match request.data.nr as i64 {
                libc::SYS_socket => self.create_stream_socket(&request)?,
                libc::SYS_connect => self.connect_permitted_socket(&request)?,
                _ => self.answer_notification(request.id, 0, libc::EPERM)?,
            }
        }
        Ok(())
    }
}
