use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use ring::rand::SecureRandom;
use serde_json::{Value, json};

pub(crate) const FILE: &str = "events.auth";

fn invalid(why: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("{} Manual: Imported session history.", why.into()))
}

fn location(events: &Path) -> io::Result<(PathBuf, String)> {
    let parent = events.parent().ok_or_else(|| invalid("The session log has no parent directory."))?;
    if let Some(session) = parent.ancestors().find(|dir| dir.parent().is_some_and(|parent| parent.file_name().is_some_and(|name| name == "sessions"))) {
        let root = session.parent().and_then(Path::parent).ok_or_else(|| invalid("The session has no installation root."))?;
        return Ok((root.to_path_buf(), session.file_name().unwrap_or_default().to_string_lossy().into_owned()));
    }
    let root = if parent.file_name().is_some_and(|name| name.to_string_lossy().starts_with(".chronicle-")) { parent.parent().unwrap_or(parent) } else { parent };
    Ok((root.to_path_buf(), root.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "standalone".into())))
}

pub(crate) fn read_regular(path: &Path, most: u64, private: bool) -> io::Result<Vec<u8>> {
    let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)?;
    let metadata = file.metadata()?;
    // SAFETY: geteuid reads the account identity without accessing borrowed storage.
    let owner = unsafe { libc::geteuid() };
    if !metadata.is_file() || private && (metadata.uid() != owner || metadata.mode() & 0o077 != 0 || metadata.nlink() != 1) {
        return Err(invalid("The session authentication key must be a regular single-link file owned by this account with mode 0600."));
    }
    if metadata.len() > most { return Err(invalid(format!("The session authentication record exceeds {most} bytes."))); }
    let mut bytes = Vec::new();
    file.take(most + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > most { return Err(invalid(format!("The session authentication record exceeds {most} bytes."))); }
    Ok(bytes)
}

fn install_key(root: &Path, create: bool) -> io::Result<[u8; 32]> {
    let path = root.join(super::chain::KEY_FILE);
    let held = if create {
        let lock = crate::storage::lock::exclusive(&path);
        if !lock.was_taken() { return Err(invalid("The installation's session authentication key cannot be claimed.")); }
        Some(lock)
    } else { None };
    let bytes = match read_regular(&path, 32, true) {
        Ok(bytes) => bytes,
        Err(why) if create && why.kind() == io::ErrorKind::NotFound => {
            let mut bytes = [0u8; 32];
            ring::rand::SystemRandom::new().fill(&mut bytes).map_err(|_| invalid("No random bytes were available for session authentication."))?;
            let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(&path)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            bytes.to_vec()
        }
        Err(why) => return Err(why),
    };
    drop(held);
    bytes.try_into().map_err(|_| invalid("The installation's session authentication key is not 32 bytes. Restore the original private key; do not replace an existing key with unrelated bytes."))
}

#[derive(Clone)]
pub(crate) struct Auth {
    key: [u8; 32],
    version: u64,
    min_reader: u64,
    key_id: String,
    session: String,
    pub(crate) start: u64,
    pub(crate) imported: Option<String>,
}

impl Auth {
    fn unsigned(&self) -> Value {
        json!({"version":self.version,"min_reader":self.min_reader,"key_id":self.key_id,"session_id":self.session,"start":self.start,"imported":self.imported})
    }

    pub(crate) fn tag(&self, domain: &str, value: &[u8]) -> String {
        let mut message = format!("resolute-session-{domain}/1\n").into_bytes();
        message.extend_from_slice(value);
        let tag = ring::hmac::sign(&ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &self.key), &message);
        super::chain::hex_of(tag.as_ref().try_into().unwrap())
    }

    pub(crate) fn verifies(&self, domain: &str, value: &[u8], mac: &str) -> bool {
        let Some(tag) = super::chain::hash_of_hex(mac) else { return false; };
        let mut message = format!("resolute-session-{domain}/1\n").into_bytes();
        message.extend_from_slice(value);
        ring::hmac::verify(&ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &self.key), &message, &tag).is_ok()
    }

    pub(crate) fn create(events: &Path, start: u64, imported: Option<String>) -> io::Result<Self> {
        let (root, session) = location(events)?;
        let key = install_key(&root, true)?;
        let auth = Self { key_id:super::log::sha256_hex(&key), key, version:1, min_reader:1, session, start, imported };
        let mut record = auth.unsigned();
        let mac = auth.tag("context", record.to_string().as_bytes());
        record["mac"] = json!(mac);
        crate::storage::atomic::write_replace(&events.with_file_name(FILE), record.to_string().as_bytes(), crate::storage::perms::Policy::default(), crate::storage::perms::Class::Data)?;
        Ok(auth)
    }

    pub(crate) fn load(events: &Path) -> io::Result<Option<Self>> {
        let bytes = match read_regular(&events.with_file_name(FILE), 4096, false) {
            Ok(bytes) => bytes,
            Err(why) if why.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(why) => return Err(why),
        };
        let value: Value = serde_json::from_slice(&bytes).map_err(|why| invalid(format!("The session authentication record cannot be read: {why}")))?;
        let version = value["version"].as_u64().ok_or_else(|| invalid("The session authentication record has no version."))?;
        let min_reader = value.get("min_reader").unwrap_or(&value["version"]).as_u64().ok_or_else(|| invalid("The session authentication record has no reader version."))?;
        if min_reader == 0 || min_reader > 1 || min_reader > version { return Err(invalid("The session authentication record requires another reader version.")); }
        let (root, session) = location(events)?;
        let key = match install_key(&root, false) { Ok(key) => key, Err(why) if why.kind() == io::ErrorKind::NotFound => return Ok(None), Err(why) => return Err(why) };
        if value["key_id"].as_str() != Some(super::log::sha256_hex(&key).as_str()) || value["session_id"].as_str() != Some(session.as_str()) { return Ok(None); }
        let imported = match value.get("imported") { None | Some(Value::Null) => None, Some(value) => Some(value.as_str().ok_or_else(|| invalid("The imported history fingerprint is not text."))?.to_string()) };
        if imported.as_ref().is_some_and(|hash| super::chain::hash_of_hex(hash).is_none()) { return Err(invalid("The imported history fingerprint is not a digest.")); }
        let auth = Self { key_id:super::log::sha256_hex(&key), key, version, min_reader, session, start:value["start"].as_u64().ok_or_else(|| invalid("The session authentication record has no starting position."))?, imported };
        if !auth.verifies("context", auth.unsigned().to_string().as_bytes(), value["mac"].as_str().unwrap_or("")) { return Err(invalid("The session identity and provenance are not authenticated by this installation.")); }
        Ok(Some(auth))
    }

    pub(crate) fn anchor(&self) -> String {
        self.tag("anchor", self.unsigned().to_string().as_bytes())
    }

    pub(crate) fn link(&self, previous: &str, seq: u64, hash: [u8; 32]) -> super::chain::Link {
        let running = self.tag("link", format!("{previous}\n{seq}\n{}", super::chain::hex_of(&hash)).as_bytes());
        super::chain::Link { seq, line_hash:hash, running:super::chain::hash_of_hex(&running).unwrap() }
    }
}
