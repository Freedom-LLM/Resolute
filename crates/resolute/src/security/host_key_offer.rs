use base64::Engine;
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

pub const VERB: &str = "__ssh-host-key";
pub const OFFER_PATH: &str = "RESOLUTE_HOST_KEY_OFFER";

pub struct Offer {
    pub kind: String,
    pub key: String,
}

impl Offer {
    pub fn parse_public_host_key(kind: &str, key: &str) -> Result<Self, String> {
        if kind.is_empty()
            || kind.len() > 128
            || !kind
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-@._+".contains(&byte))
            || key.len() > 131072
        {
            return Err("The SSH host-key offer is invalid. The operator must inspect the approved host's SSH key.".into());
        }
        let bytes=base64::engine::general_purpose::STANDARD.decode(key).map_err(|_|"The SSH host-key offer is invalid. The operator must inspect the approved host's SSH key.".to_string())?;
        if bytes.len() < 5 || bytes.len() > 65536 {
            return Err("The SSH host-key offer has an invalid size. The operator must inspect the approved host's SSH key.".into());
        }
        let length = u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
        if bytes.get(4..4 + length) != Some(kind.as_bytes()) {
            return Err("The SSH host-key type does not match its public key. The operator must inspect the approved host's SSH key.".into());
        }
        Ok(Self {
            kind: kind.to_owned(),
            key: base64::engine::general_purpose::STANDARD.encode(bytes),
        })
    }

    pub fn host_key_fingerprint(&self) -> Result<String, String> {
        super::ssh_known_hosts::known_host_fingerprint(&self.key)
    }

    pub fn read_captured_offer(path: &Path) -> Result<Option<Self>, String> {
        let file=std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW|libc::O_CLOEXEC).open(path)
            .map_err(|_|"The private SSH host-key offer could not be read. The operator must restore the session scratch space and retry.".to_string())?;
        let mut bytes = Vec::new();
        file.take(262145).read_to_end(&mut bytes).map_err(|_|"The private SSH host-key offer could not be read. The operator must retry the call.".to_string())?;
        if bytes.is_empty() {
            return Ok(None);
        }
        if bytes.len() > 262144 {
            return Err("The SSH host-key offer is oversized. The operator must inspect the approved host before retrying.".into());
        }
        let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| {
            "The private SSH host-key offer is invalid. The operator must retry the call."
                .to_string()
        })?;
        let kind = value
            .get("type")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| {
                "The private SSH host-key offer has no type. The operator must retry the call."
                    .to_string()
            })?;
        let key=value.get("key").and_then(serde_json::Value::as_str).ok_or_else(||"The private SSH host-key offer has no public key. The operator must retry the call.".to_string())?;
        Self::parse_public_host_key(kind, key).map(Some)
    }
}

pub fn record_from_environment(reason: &str, kind: &str, key: &str) -> Result<(), String> {
    if reason == "ORDER" {
        return Ok(());
    }
    if !matches!(reason, "HOSTNAME" | "ADDRESS") {
        return Err("The SSH host-key offer has an invalid source. The operator must retry the approved call.".into());
    }
    let offer = Offer::parse_public_host_key(kind, key)?;
    let path=std::env::var_os(OFFER_PATH).ok_or_else(||"No private SSH host-key offer file was supplied. The operator must retry the approved call.".to_string())?;
    let mut file=std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NOFOLLOW|libc::O_CLOEXEC).open(path)
        .map_err(|_|"The private SSH host-key offer file could not be opened. The operator must restore the session scratch space and retry.".to_string())?;
    let metadata = file.metadata().map_err(|_| {
        "The private SSH host-key offer file could not be checked. The operator must retry."
            .to_string()
    })?;
    // SAFETY: getuid has no arguments and cannot fail.
    let uid = unsafe { libc::getuid() };
    if !metadata.is_file() || metadata.uid() != uid {
        return Err("The private SSH host-key offer file has an invalid owner or type. The operator must repair session scratch space.".into());
    }
    let encoded = serde_json::json!({"type":offer.kind,"key":offer.key}).to_string();
    file.set_len(0).and_then(|()|file.write_all(encoded.as_bytes())).and_then(|()|file.flush())
        .map_err(|_|"The private SSH host-key offer could not be recorded. The operator must restore writable session scratch space and retry.".to_string())
}
