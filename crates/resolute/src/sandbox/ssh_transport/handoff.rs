use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};

pub fn send_transport_descriptor(channel: RawFd, payload: RawFd) -> io::Result<()> {
    let mut byte = [1u8];
    let mut iov = libc::iovec {
        iov_base: byte.as_mut_ptr().cast(),
        iov_len: 1,
    };
    let mut control = [0usize; 4];
    // SAFETY: zero initializes every optional msghdr field before the live buffers are assigned.
    let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
    message.msg_iov = &mut iov;
    message.msg_iovlen = 1;
    message.msg_control = control.as_mut_ptr().cast();
    message.msg_controllen = std::mem::size_of_val(&control) as _;
    // SAFETY: the control buffer is aligned, large enough for one descriptor, and lives through sendmsg.
    let sent = unsafe {
        let header = libc::CMSG_FIRSTHDR(&message);
        if header.is_null() {
            return Err(io::Error::from_raw_os_error(libc::EINVAL));
        }
        (*header).cmsg_level = libc::SOL_SOCKET;
        (*header).cmsg_type = libc::SCM_RIGHTS;
        (*header).cmsg_len = libc::CMSG_LEN(std::mem::size_of::<RawFd>() as u32) as _;
        std::ptr::write_unaligned(libc::CMSG_DATA(header).cast::<RawFd>(), payload);
        libc::sendmsg(channel, &message, libc::MSG_NOSIGNAL)
    };
    if sent == 1 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

pub fn receive_transport_descriptor(channel: &OwnedFd) -> io::Result<OwnedFd> {
    let mut byte = [0u8];
    let mut iov = libc::iovec {
        iov_base: byte.as_mut_ptr().cast(),
        iov_len: 1,
    };
    let mut control = [0usize; 4];
    // SAFETY: zero initializes every optional msghdr field before live buffers are assigned.
    let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
    message.msg_iov = &mut iov;
    message.msg_iovlen = 1;
    message.msg_control = control.as_mut_ptr().cast();
    message.msg_controllen = std::mem::size_of_val(&control) as _;
    // SAFETY: the socket is owned and all writable buffers remain live throughout recvmsg.
    let got = unsafe { libc::recvmsg(channel.as_raw_fd(), &mut message, libc::MSG_CMSG_CLOEXEC) };
    if got != 1 {
        return Err(io::Error::other(
            "The confined SSH child did not hand back its notification descriptor. The operator must restore seccomp notification support and retry.",
        ));
    }
    let mut descriptors = Vec::new();
    // SAFETY: recvmsg supplied the bounded ancillary buffer and CMSG traversal validates its entries.
    unsafe {
        let mut header = libc::CMSG_FIRSTHDR(&message);
        while !header.is_null() {
            if (*header).cmsg_level == libc::SOL_SOCKET && (*header).cmsg_type == libc::SCM_RIGHTS {
                let base = libc::CMSG_LEN(0) as usize;
                let length = (*header).cmsg_len as usize;
                if length < base {
                    break;
                }
                let count = (length - base) / std::mem::size_of::<RawFd>();
                for at in 0..count {
                    let fd =
                        std::ptr::read_unaligned(libc::CMSG_DATA(header).cast::<RawFd>().add(at));
                    if fd >= 0 {
                        descriptors.push(OwnedFd::from_raw_fd(fd));
                    }
                }
            }
            header = libc::CMSG_NXTHDR(&message, header);
        }
    }
    if byte != [1] || message.msg_flags & libc::MSG_CTRUNC != 0 || descriptors.len() != 1 {
        return Err(io::Error::other(
            "The confined SSH descriptor handoff was invalid. The operator must retry the call.",
        ));
    }
    Ok(descriptors.remove(0))
}
