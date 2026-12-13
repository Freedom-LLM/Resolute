mod agent;
mod arguments;
mod call;
mod generated;
mod pins;
mod sftp;
use super::host_key_trust as trust;

pub use arguments::Target;
pub use call::{ApprovedCallGuard, inherit_approved_call, launcher_mount_authorized};
pub(crate) use call::{Launch, launch};

pub fn quote_transport_word(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

pub fn serve_approved_ssh(
    client: std::net::TcpStream,
    target: Target,
    token: &str,
    raw_door: &super::bridge::Open,
    args: Vec<String>,
    stopping: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> std::io::Result<()> {
    use std::sync::atomic::Ordering;
    let output = std::sync::Arc::new(std::sync::Mutex::new(client.try_clone()?));
    output
        .lock()
        .unwrap()
        .set_write_timeout(Some(std::time::Duration::from_secs(2)))?;
    let result = transport(client, &output, &target, token, raw_door, &args, &stopping);
    if let Err(why) = &result {
        let mut output = output.lock().unwrap_or_else(|error| error.into_inner());
        let _ = super::ssh_frames::write_ssh_frame(
            &mut *output,
            super::ssh_frames::ERROR,
            format!("SSH transport stopped: {why}\nThe operator can check this installation with resolute doctor and approve a fresh call after addressing the reported cause.\n").as_bytes(),
        );
        let _ =
            super::ssh_frames::write_ssh_frame(&mut *output, super::ssh_frames::EXIT, &255i32.to_be_bytes());
    }
    stopping.store(true, Ordering::Release);
    raw_door.stop_ssh_raw_door();
    let _ = output
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .shutdown(std::net::Shutdown::Both);
    result
}

fn transport(
    mut client: std::net::TcpStream,
    output: &std::sync::Arc<std::sync::Mutex<std::net::TcpStream>>,
    target: &Target,
    token: &str,
    raw_door: &super::bridge::Open,
    args: &[String],
    stopping: &std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> std::io::Result<()> {
    use std::io::{self, Read, Write};
    use std::sync::atomic::Ordering;
    let door_port = raw_door.ssh_transport_port();
    let context = call::context_for_capability(token)?;
    context.watch(stopping)?;
    if context.git_url != target.approved_git_url
        || context.approved != target.approved_argv
        || context.destination.host != target.host
        || context.destination.peer != target.peer
        || context.destination.ssh.as_ref().is_none_or(|metadata| {
            metadata.alias != target.alias
                || metadata.user != target.user
                || metadata.host_key_alias != target.host_key_alias
        })
    {
        return Err(io::Error::other(
            "The SSH service received a different action or destination from the approved call. The operator can approve a fresh plain SSH call.",
        ));
    }
    let user = target.user.clone().map(Ok).unwrap_or_else(operator_user)?;
    let checked = match target.approved_argv.first().map(String::as_str) {
        Some("ssh") => arguments::frozen(args, target, &user).map_err(io::Error::other)?,
        Some("scp" | "sftp") => {
            let checked = arguments::checked_ssh_arguments(args, target, &user).map_err(io::Error::other)?;
            if checked.remote != ["sftp"]
                || checked
                    .flags
                    .iter()
                    .filter(|flag| flag.as_str() == "-s")
                    .count()
                    != 1
            {
                return Err(io::Error::other(
                    "The approved file transfer requires the SFTP subsystem. The operator can approve a fresh plain scp or sftp call.",
                ));
            }
            checked
        }
        Some("rsync") => {
            let checked = arguments::checked_ssh_arguments(args, target, &user).map_err(io::Error::other)?;
            if checked != generated::rsync(&context)? {
                return Err(io::Error::other(
                    "The rsync remote command differs from the approved action. The operator can approve a fresh plain rsync call.",
                ));
            }
            checked
        }
        Some("git") => {
            let checked = arguments::checked_ssh_arguments(args, target, &user).map_err(io::Error::other)?;
            if checked != generated::frozen_git_command(target).map_err(io::Error::other)? {
                return Err(io::Error::other(
                    "The Git remote command differs from the approved repository action. The operator can approve a fresh Git call naming its concrete SSH URL.",
                ));
            }
            checked
        }
        _ => {
            return Err(io::Error::other(
                "This approved client has no frozen SSH action. The operator can approve a plain supported SSH client call.",
            ));
        }
    };
    let sftp = if matches!(
        target.approved_argv.first().map(String::as_str),
        Some("scp" | "sftp")
    ) {
        Some(std::sync::Arc::new(std::sync::Mutex::new(
            generated::sftp_policy(&context)?,
        )))
    } else {
        None
    };
    let material = call::MaterialRoot::create_material(&context.layout)?;
    let host_key_target = trust::HostKeyTarget {
        alias: target.alias.clone(),
        host: target.host.clone(),
        peer: target.peer,
        host_key_alias: target.host_key_alias.clone(),
    };
    let trust = trust::known_hosts(&context.layout, &context.operator_home, &host_key_target)?;
    if !trust.notice.is_empty() {
        super::ssh_frames::write_ssh_frame(
            &mut *output.lock().unwrap_or_else(|error| error.into_inner()),
            super::ssh_frames::ERROR,
            trust.notice.as_bytes(),
        )?;
    }
    let known = trust.contents;
    let known_path = material.write_material_file("known_hosts", known.as_bytes(), false)?;
    let config = material.write_material_file("config", b"", false)?;
    let offer = material.write_material_file("host-key-offer", b"", false)?;
    #[cfg(test)]
    let discovered = context
        .agent_candidates
        .as_ref()
        .map(|paths| super::restricted_agent::Agent::from_candidates(paths))
        .unwrap_or_else(super::restricted_agent::Agent::discover_loaded_agent);
    #[cfg(not(test))]
    let discovered = super::restricted_agent::Agent::discover_loaded_agent();
    let relay = match discovered {
        Ok(agent) => Some(agent::Relay::start_agent_relay(material.material_root(), agent)?),
        Err(why) => {
            let mut writer = output.lock().unwrap_or_else(|error| error.into_inner());
            super::ssh_frames::write_ssh_frame(
                &mut *writer,
                super::ssh_frames::ERROR,
                format!("{why}\n").as_bytes(),
            )?;
            None
        }
    };
    let mut command = std::process::Command::new("/usr/bin/ssh");
    command.args(pins::pinned_ssh_arguments(
        &context.executable,
        &config,
        &known_path,
        relay.as_ref().map(|relay| relay.path.as_path()),
        trust::lookup_alias(&host_key_target),
        &user,
        target.peer.port(),
    ));
    command
        .args(&checked.flags)
        .arg("--")
        .arg(&target.host)
        .args(&checked.remote);
    command.env(super::connect_adapter::MATERIAL,serde_json::json!({"port":door_port,"authority":context.destination.lease_authority(),"token":token}).to_string());
    command.env(super::host_key_offer::OFFER_PATH, &offer);
    command
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = crate::sandbox::ssh_transport::spawn_confined_transport(
        &mut command,
        material.material_root(),
        &offer,
        &context.executable,
        relay.as_ref().map(|relay| relay.path.as_path()),
        door_port,
        stopping.clone(),
    )?;
    let mut stdin=child.child_mut().stdin.take().ok_or_else(||io::Error::other("The SSH input pipe is unavailable. The operator must repair the transport installation."))?;
    let stdout = child.child_mut().stdout.take().unwrap();
    let stderr = child.child_mut().stderr.take().unwrap();
    let mut workers = Vec::new();
    for (tag, mut pipe) in [
        (
            super::ssh_frames::OUTPUT,
            Box::new(stdout) as Box<dyn Read + Send>,
        ),
        (
            super::ssh_frames::ERROR,
            Box::new(stderr) as Box<dyn Read + Send>,
        ),
    ] {
        let output = output.clone();
        let stopping = stopping.clone();
        let sftp = sftp.clone();
        workers.push(std::thread::spawn(move || {
            let mut bytes = [0; 32768];
            let mut decoder = sftp::Decoder::empty_sftp_buffer();
            loop {
                match pipe.read(&mut bytes) {
                    Ok(0) => {
                        if tag == super::ssh_frames::OUTPUT && sftp.is_some() && !decoder.sftp_frame_complete()
                        {
                            stopping.store(true, Ordering::Release);
                        }
                        break;
                    }
                    Ok(count) => {
                        let filtered = if tag == super::ssh_frames::OUTPUT {
                            if let Some(sftp) = &sftp {
                                decoder.feed_sftp_packet(&bytes[..count], |packet| {
                                    sftp.lock()
                                        .unwrap_or_else(|error| error.into_inner())
                                        .inspect_sftp_reply(packet)
                                })
                            } else {
                                Ok(bytes[..count].to_vec())
                            }
                        } else {
                            Ok(bytes[..count].to_vec())
                        };
                        let body = match filtered {
                            Ok(body) => body,
                            Err(why) => {
                                let _ = super::ssh_frames::write_ssh_frame(
                                    &mut *output.lock().unwrap_or_else(|error| error.into_inner()),
                                    super::ssh_frames::ERROR,
                                    format!("{why}\n").as_bytes(),
                                );
                                stopping.store(true, Ordering::Release);
                                break;
                            }
                        };
                        if body.is_empty() {
                            continue;
                        }
                        if super::ssh_frames::write_ssh_frame(
                            &mut *output.lock().unwrap_or_else(|error| error.into_inner()),
                            tag,
                            &body,
                        )
                        .is_err()
                        {
                            stopping.store(true, Ordering::Release);
                            break;
                        }
                    }
                    Err(why) if why.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => {
                        stopping.store(true, Ordering::Release);
                        break;
                    }
                }
            }
        }));
    }
    use std::os::fd::AsRawFd;
    let descriptor = stdin.as_raw_fd();
    // SAFETY: stdin owns the live pipe descriptor whose status flags are updated before its only writer thread starts.
    if unsafe { libc::fcntl(descriptor, libc::F_SETFL, libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let input_stop = stopping.clone();
    let input_output = output.clone();
    let input_stream = client.try_clone()?;
    let input = std::thread::spawn(move || {
        let mut decoder = sftp::Decoder::empty_sftp_buffer();
        loop {
            match super::ssh_frames::read_ssh_frame(&mut client) {
                Ok((super::ssh_frames::INPUT, body)) => {
                    let body = if let Some(sftp) = &sftp {
                        match decoder.feed_sftp_packet(&body, |packet| {
                            sftp.lock()
                                .unwrap_or_else(|error| error.into_inner())
                                .inspect_sftp_request(packet)
                        }) {
                            Ok(body) => body,
                            Err(why) => {
                                let _ = super::ssh_frames::write_ssh_frame(
                                    &mut *input_output
                                        .lock()
                                        .unwrap_or_else(|error| error.into_inner()),
                                    super::ssh_frames::ERROR,
                                    format!("{why}\n").as_bytes(),
                                );
                                input_stop.store(true, Ordering::Release);
                                break;
                            }
                        }
                    } else {
                        body
                    };
                    let mut remaining = body.as_slice();
                    while !remaining.is_empty() && !input_stop.load(Ordering::Acquire) {
                        match stdin.write(remaining) {
                            Ok(0) => {
                                input_stop.store(true, Ordering::Release);
                                break;
                            }
                            Ok(count) => remaining = &remaining[count..],
                            Err(why) if why.kind() == io::ErrorKind::BrokenPipe => return,
                            Err(why) if why.kind() == io::ErrorKind::WouldBlock => {
                                std::thread::sleep(std::time::Duration::from_millis(10))
                            }
                            Err(why) if why.kind() == io::ErrorKind::Interrupted => continue,
                            Err(_) => {
                                input_stop.store(true, Ordering::Release);
                                break;
                            }
                        }
                    }
                    if input_stop.load(Ordering::Acquire) {
                        break;
                    }
                }
                Ok((super::ssh_frames::INPUT_END, body)) if body.is_empty() => {
                    if sftp.is_some() && !decoder.sftp_frame_complete() {
                        input_stop.store(true, Ordering::Release);
                    }
                    break;
                }
                _ => {
                    input_stop.store(true, Ordering::Release);
                    break;
                }
            }
        }
    });
    let input = Input {
        stream: input_stream,
        stopping: stopping.clone(),
        worker: Some(input),
    };
    let status = loop {
        if stopping.load(Ordering::Acquire) || !context.call_is_live() {
            stopping.store(true, Ordering::Release);
            break None;
        }
        if let Some(status) = child.child_mut().try_wait()? {
            break Some(status);
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    if status.is_none() {
        child.stop_process_group();
    }
    raw_door.stop_ssh_raw_door();
    if status.is_none() {
        let _ = child.child_mut().wait();
    }
    for worker in workers {
        let _ = worker.join();
    }
    let code = status
        .and_then(|status| status.code())
        .unwrap_or(255)
        .clamp(0, 255);
    if code != 0 && !stopping.load(Ordering::Acquire) && context.call_is_live() {
        let notice = trust::after_strict_failure(
            &context.layout,
            &context.operator_home,
            &context.session_id,
            &context.call_id,
            &host_key_target,
            &offer,
            &known,
            !stopping.load(Ordering::Acquire) && context.call_is_live(),
        )?;
        if !notice.is_empty() {
            super::ssh_frames::write_ssh_frame(
                &mut *output.lock().unwrap_or_else(|error| error.into_inner()),
                super::ssh_frames::ERROR,
                notice.as_bytes(),
            )?;
        }
    }
    super::ssh_frames::write_ssh_frame(
        &mut *output.lock().unwrap_or_else(|error| error.into_inner()),
        super::ssh_frames::EXIT,
        &code.to_be_bytes(),
    )?;
    let _ = output
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .shutdown(std::net::Shutdown::Both);
    drop(input);
    drop(child);
    drop(relay);
    Ok(())
}
fn operator_user() -> std::io::Result<String> {
    let mut buffer = vec![0u8; 65536];
    let mut record = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut result = std::ptr::null_mut();
    // SAFETY: the passwd record and bounded backing buffer stay live throughout the lookup and string copy.
    let code = unsafe {
        libc::getpwuid_r(
            libc::geteuid(),
            record.as_mut_ptr(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            &mut result,
        )
    };
    if code != 0 || result.is_null() {
        return Err(std::io::Error::other(
            "The remote login user could not be determined. The operator can approve a fresh call naming user@host.",
        ));
    }
    // SAFETY: a successful getpwuid_r returned a populated record whose string remains in buffer.
    let user = unsafe { std::ffi::CStr::from_ptr((*result).pw_name) }
        .to_str()
        .map_err(std::io::Error::other)?
        .to_owned();
    if user.is_empty() {
        return Err(std::io::Error::other(
            "The remote login user is empty. The operator can name user@host in a fresh call.",
        ));
    }
    Ok(user)
}

struct Input {
    stream: std::net::TcpStream,
    stopping: std::sync::Arc<std::sync::atomic::AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}
impl Drop for Input {
    fn drop(&mut self) {
        self.stopping
            .store(true, std::sync::atomic::Ordering::Release);
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
#[path = "../../tests/common/ssh_transport.rs"]
mod service_gate;
