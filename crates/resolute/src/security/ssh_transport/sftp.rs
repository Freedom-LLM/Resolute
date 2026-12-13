use std::collections::HashMap;
use std::io;

fn denied() -> io::Error {
    io::Error::other(
        "The file-transfer stream requested a path or operation outside the approved remote action. The operator can approve the complete intended path in a fresh call.",
    )
}
fn sftp_bytes_field<'a>(bytes: &mut &'a [u8]) -> io::Result<&'a [u8]> {
    let length =
        u32::from_be_bytes(bytes.get(..4).ok_or_else(denied)?.try_into().unwrap()) as usize;
    let value = bytes
        .get(4..4usize.checked_add(length).ok_or_else(denied)?)
        .ok_or_else(denied)?;
    *bytes = &bytes[4 + length..];
    Ok(value)
}
fn sftp_path_field(bytes: &mut &[u8]) -> io::Result<String> {
    let value = std::str::from_utf8(sftp_bytes_field(bytes)?).map_err(|_| denied())?;
    if value.contains('\0') {
        return Err(denied());
    }
    Ok(value.into())
}
fn normal(path: &str) -> io::Result<String> {
    if path.contains('\0') || path.starts_with('~') {
        return Err(denied());
    }
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err(denied());
                }
            }
            _ => parts.push(part),
        }
    }
    Ok(format!(
        "{}{}",
        if path.starts_with('/') { "/" } else { "" },
        parts.join("/")
    ))
}
#[derive(Clone)]
pub struct Scope {
    pub root: String,
    pub recursive: bool,
    pub write: bool,
    pub read: bool,
}
pub struct Policy {
    scopes: Vec<Scope>,
    interactive: bool,
    home: Option<String>,
    canonical: Vec<Scope>,
    pending: HashMap<u32, (u8, String, bool, bool)>,
    handles: HashMap<Vec<u8>, (bool, bool)>,
}
impl Policy {
    pub fn approved_sftp_policy(scopes: Vec<Scope>, interactive: bool) -> Self {
        Self {
            scopes,
            interactive,
            home: None,
            canonical: Vec::new(),
            pending: HashMap::new(),
            handles: HashMap::new(),
        }
    }
    fn permits_sftp_path(&self, name: &str, write: bool) -> bool {
        if self.interactive {
            return true;
        }
        let Ok(name) = normal(name) else {
            return false;
        };
        self.scopes.iter().chain(&self.canonical).any(|scope| {
            if write && !scope.write {
                return false;
            }
            let Ok(root) = normal(&scope.root) else {
                return false;
            };
            let matches = |name: &str, root: &str| {
                name == root
                    || scope.recursive
                        && name
                            .strip_prefix(root)
                            .is_some_and(|tail| tail.starts_with('/'))
            };
            matches(&name, &root)
                || self.home.as_ref().is_some_and(|home| {
                    let absolute = if root.starts_with('/') {
                        root.clone()
                    } else {
                        format!("{home}/{root}")
                    };
                    let actual = if name.starts_with('/') {
                        name.clone()
                    } else {
                        format!("{home}/{name}")
                    };
                    matches(&actual, &absolute)
                })
        })
    }
    fn content_read(&self, name: &str) -> bool {
        if self.interactive {
            return true;
        }
        let scopes = self
            .scopes
            .iter()
            .chain(&self.canonical)
            .filter(|scope| scope.read)
            .cloned()
            .collect();
        let mut reader = Self::approved_sftp_policy(scopes, false);
        reader.home = self.home.clone();
        reader.permits_sftp_path(name, false)
    }
    pub fn inspect_sftp_request(&mut self, packet: &[u8]) -> io::Result<()> {
        let (&tag, mut bytes) = packet.split_first().ok_or_else(denied)?;
        if tag == 1 {
            return if bytes.len() == 4 && u32::from_be_bytes(bytes.try_into().unwrap()) == 3 {
                Ok(())
            } else {
                Err(denied())
            };
        }
        let id = u32::from_be_bytes(bytes.get(..4).ok_or_else(denied)?.try_into().unwrap());
        bytes = &bytes[4..];
        if self.pending.len() >= 256 || self.pending.contains_key(&id) {
            return Err(denied());
        }
        let mut requested = String::new();
        let mut writable = false;
        let mut readable = false;
        match tag {
            3 => {
                requested = sftp_path_field(&mut bytes)?;
                let flags =
                    u32::from_be_bytes(bytes.get(..4).ok_or_else(denied)?.try_into().unwrap());
                if flags & !63 != 0 {
                    return Err(denied());
                }
                writable = flags & 62 != 0;
                readable = flags & 1 != 0;
                if readable && !self.content_read(&requested) {
                    return Err(denied());
                }
                if !self.permits_sftp_path(&requested, writable) {
                    return Err(denied());
                }
            }
            7 | 17 | 11 | 19 => {
                requested = sftp_path_field(&mut bytes)?;
                if !self.permits_sftp_path(&requested, false) {
                    return Err(denied());
                }
            }
            9 | 13 | 14 | 15 => {
                requested = sftp_path_field(&mut bytes)?;
                writable = true;
                if !self.permits_sftp_path(&requested, true) {
                    return Err(denied());
                }
            }
            16 => {
                requested = sftp_path_field(&mut bytes)?;
                if requested != "." && !self.permits_sftp_path(&requested, false) {
                    return Err(denied());
                }
            }
            18 => {
                let from = sftp_path_field(&mut bytes)?;
                let to = sftp_path_field(&mut bytes)?;
                if !self.permits_sftp_path(&from, true) || !self.permits_sftp_path(&to, true) {
                    return Err(denied());
                }
            }
            4 | 5 | 6 | 8 | 10 | 12 => {
                let handle = sftp_bytes_field(&mut bytes)?;
                let (can_write, can_read) = *self.handles.get(handle).ok_or_else(denied)?;
                if tag == 5 && !can_read {
                    return Err(denied());
                }
                if matches!(tag, 6 | 10) && !can_write {
                    return Err(denied());
                }
                if tag == 4 {
                    self.handles.remove(handle);
                }
            }
            200 => {
                let extension = sftp_bytes_field(&mut bytes)?;
                match extension {
                    b"limits@openssh.com" if bytes.is_empty() => {}
                    b"expand-path@openssh.com" => {
                        requested = sftp_path_field(&mut bytes)?;
                        if !self.permits_sftp_path(&requested, false) {
                            return Err(denied());
                        }
                    }
                    b"posix-rename@openssh.com" => {
                        let from = sftp_path_field(&mut bytes)?;
                        let to = sftp_path_field(&mut bytes)?;
                        if !self.permits_sftp_path(&from, true) || !self.permits_sftp_path(&to, true) {
                            return Err(denied());
                        }
                    }
                    b"fsync@openssh.com" => {
                        if !self
                            .handles
                            .get(sftp_bytes_field(&mut bytes)?)
                            .map(|rights| rights.0)
                            .unwrap_or(false)
                        {
                            return Err(denied());
                        }
                    }
                    _ => return Err(denied()),
                }
            }
            _ => return Err(denied()),
        }
        self.pending
            .insert(id, (tag, requested, writable, readable));
        Ok(())
    }
    pub fn inspect_sftp_reply(&mut self, packet: &[u8]) -> io::Result<()> {
        let (&tag, mut bytes) = packet.split_first().ok_or_else(denied)?;
        if tag == 2 {
            return if bytes.len() >= 4 && u32::from_be_bytes(bytes[..4].try_into().unwrap()) == 3 {
                Ok(())
            } else {
                Err(denied())
            };
        }
        let id = u32::from_be_bytes(bytes.get(..4).ok_or_else(denied)?.try_into().unwrap());
        bytes = &bytes[4..];
        let (request, name, writable, readable) = self.pending.remove(&id).ok_or_else(denied)?;
        if tag == 102 {
            if !matches!(request, 3 | 11) || self.handles.len() >= 1024 {
                return Err(denied());
            }
            let handle = sftp_bytes_field(&mut bytes)?.to_vec();
            self.handles.insert(handle, (writable, readable));
        }
        if tag == 104 && matches!(request, 16 | 200) && !name.is_empty() {
            let count = u32::from_be_bytes(bytes.get(..4).ok_or_else(denied)?.try_into().unwrap());
            bytes = &bytes[4..];
            if count != 1 {
                return Err(denied());
            }
            let canonical = sftp_path_field(&mut bytes)?;
            if name == "." {
                self.home = Some(normal(&canonical)?);
            } else {
                for scope in self.scopes.clone() {
                    if normal(&scope.root)? == normal(&name)? {
                        self.canonical.push(Scope {
                            root: normal(&canonical)?,
                            ..scope
                        });
                    }
                }
            }
        }
        Ok(())
    }
}

pub struct Decoder(Vec<u8>);
impl Decoder {
    pub fn empty_sftp_buffer() -> Self {
        Self(Vec::new())
    }
    pub fn feed_sftp_packet(
        &mut self,
        bytes: &[u8],
        mut check: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<Vec<u8>> {
        if self.0.len() + bytes.len() > 2 * 1024 * 1024 {
            return Err(denied());
        }
        self.0.extend_from_slice(bytes);
        let mut out = Vec::new();
        loop {
            if self.0.len() < 4 {
                break;
            }
            let size = u32::from_be_bytes(self.0[..4].try_into().unwrap()) as usize;
            if size == 0 || size > 1024 * 1024 {
                return Err(denied());
            }
            if self.0.len() < size + 4 {
                break;
            }
            check(&self.0[4..4 + size])?;
            out.extend_from_slice(&self.0[..4 + size]);
            self.0.drain(..4 + size);
        }
        Ok(out)
    }
    pub fn sftp_frame_complete(&self) -> bool {
        self.0.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn encoded_sftp_field(value: &str) -> Vec<u8> {
        let mut bytes = (value.len() as u32).to_be_bytes().to_vec();
        bytes.extend_from_slice(value.as_bytes());
        bytes
    }
    fn request(tag: u8, id: u32, path: &str) -> Vec<u8> {
        let mut bytes = vec![tag];
        bytes.extend_from_slice(&id.to_be_bytes());
        bytes.extend(encoded_sftp_field(path));
        bytes
    }
    #[test]
    fn approved_file_handles_work_while_other_paths_and_write_modes_are_refused() {
        let mut policy = Policy::approved_sftp_policy(
            vec![Scope {
                root: "/approved/input".into(),
                recursive: false,
                write: false,
                read: true,
            }],
            false,
        );
        let mut open = request(3, 1, "/approved/input");
        open.extend_from_slice(&1u32.to_be_bytes());
        open.extend_from_slice(&0u32.to_be_bytes());
        policy.inspect_sftp_request(&open).unwrap();
        let mut handle = vec![102];
        handle.extend_from_slice(&1u32.to_be_bytes());
        handle.extend(encoded_sftp_field("handle"));
        policy.inspect_sftp_reply(&handle).unwrap();
        let mut read = request(5, 2, "handle");
        read.extend_from_slice(&0u64.to_be_bytes());
        read.extend_from_slice(&16u32.to_be_bytes());
        policy.inspect_sftp_request(&read).unwrap();
        assert!(policy.inspect_sftp_request(&request(6, 3, "handle")).is_err());
        assert!(policy.inspect_sftp_request(&request(10, 4, "handle")).is_err());
        assert!(policy.inspect_sftp_request(&request(5, 5, "forged-handle")).is_err());
        for path in [
            "/elsewhere/input",
            "/approved/input-suffix",
            "/approved/input/child",
            "/approved/../elsewhere/input",
        ] {
            let mut other = request(3, 6, path);
            other.extend_from_slice(&1u32.to_be_bytes());
            assert!(policy.inspect_sftp_request(&other).is_err(), "{path}");
        }
        let mut write = request(3, 7, "/approved/input");
        write.extend_from_slice(&2u32.to_be_bytes());
        assert!(policy.inspect_sftp_request(&write).is_err());
    }
    #[test]
    fn transfer_frames_are_checked_after_fragmentation_and_before_forwarding() {
        let packet = request(17, 1, "/approved/input");
        let mut frame = (packet.len() as u32).to_be_bytes().to_vec();
        frame.extend_from_slice(&packet);
        let mut decoder = Decoder::empty_sftp_buffer();
        let mut policy = Policy::approved_sftp_policy(
            vec![Scope {
                root: "/approved/input".into(),
                recursive: false,
                write: false,
                read: true,
            }],
            false,
        );
        let mut output = Vec::new();
        for byte in &frame {
            output.extend(
                decoder
                    .feed_sftp_packet(&[*byte], |packet| policy.inspect_sftp_request(packet))
                    .unwrap(),
            );
        }
        assert_eq!(output, frame);
        assert!(decoder.sftp_frame_complete());
        assert!(decoder.feed_sftp_packet(&[255, 255, 255, 255], |_| Ok(())).is_err());
        let mut other = Decoder::empty_sftp_buffer();
        assert!(other.feed_sftp_packet(&[0, 0, 0, 0], |_| Ok(())).is_err());
    }
    #[test]
    fn recursive_uploads_allow_descendants_but_never_parent_traversal_or_links() {
        let mut policy = Policy::approved_sftp_policy(
            vec![Scope {
                root: "dest".into(),
                recursive: true,
                write: true,
                read: false,
            }],
            false,
        );
        for (id, path) in [(1, "dest/child"), (2, "dest/child/../other")] {
            let mut open = request(3, id, path);
            open.extend_from_slice(&10u32.to_be_bytes());
            policy.inspect_sftp_request(&open).unwrap();
        }
        assert!(policy.inspect_sftp_request(&request(14, 3, "dest/../../other")).is_err());
        assert!(policy.inspect_sftp_request(&request(20, 4, "dest/link")).is_err());
        assert!(
            policy
                .inspect_sftp_request(&request(200, 5, "hardlink@openssh.com"))
                .is_err()
        );
    }
}
