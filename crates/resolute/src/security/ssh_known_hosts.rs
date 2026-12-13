use base64::Engine;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::Path;

const MAX_KNOWN_HOSTS: u64 = 8 * 1024 * 1024;

fn pattern(pattern: &[u8], value: &[u8]) -> bool {
    let (mut p, mut v, mut star, mut retry) = (0, 0, None, 0);
    while v < value.len() {
        if p < pattern.len() && (pattern[p] == b'?' || pattern[p].eq_ignore_ascii_case(&value[v])) {
            p += 1;
            v += 1;
        } else if p < pattern.len() && pattern[p] == b'*' {
            star = Some(p);
            p += 1;
            retry = v;
        } else if let Some(at) = star {
            p = at + 1;
            retry += 1;
            v = retry;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == b'*' {
        p += 1;
    }
    p == pattern.len()
}

fn hashed(pattern: &str, value: &str) -> bool {
    let Some(rest) = pattern.strip_prefix("|1|") else {
        return false;
    };
    let Some((salt, expected)) = rest.split_once('|') else {
        return false;
    };
    let Ok(salt) = base64::engine::general_purpose::STANDARD.decode(salt) else {
        return false;
    };
    let Ok(expected) = base64::engine::general_purpose::STANDARD.decode(expected) else {
        return false;
    };
    if salt.len() != 20 || expected.len() != 20 {
        return false;
    }
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &salt);
    ring::hmac::verify(&key, value.as_bytes(), &expected).is_ok()
}

fn matches_host(patterns: &str, names: &[String]) -> bool {
    let mut positive = false;
    for entry in patterns.split(',') {
        let (negative, entry) = match entry.strip_prefix('!') {
            Some(entry) => (true, entry),
            None => (false, entry),
        };
        let matched = names.iter().any(|name| {
            if entry.starts_with('|') {
                hashed(entry, name)
            } else {
                pattern(entry.as_bytes(), name.as_bytes())
            }
        });
        if matched && negative {
            return false;
        }
        positive |= matched;
    }
    positive
}

pub fn lookup_names(
    alias: &str,
    host: &str,
    ip: std::net::IpAddr,
    port: u16,
    host_key_alias: Option<&str>,
) -> Vec<String> {
    let mut names = Vec::new();
    let ip = ip.to_string();
    for name in [Some(alias), Some(host), Some(ip.as_str()), host_key_alias]
        .into_iter()
        .flatten()
    {
        for candidate in [
            name.to_ascii_lowercase(),
            format!("[{name}]:{port}").to_ascii_lowercase(),
        ] {
            if !names.contains(&candidate) {
                names.push(candidate);
            }
        }
    }
    names
}

pub fn known_host_fingerprint(encoded_key: &str) -> Result<String, String> {
    let key = base64::engine::general_purpose::STANDARD.decode(encoded_key)
        .map_err(|_| "The SSH host key is not valid base64. The operator must obtain a valid key from the approved host.".to_string())?;
    if key.is_empty() || key.len() > 65536 {
        return Err("The SSH host key has an invalid size. The operator must inspect the approved host's key.".into());
    }
    Ok(format!(
        "SHA256:{}",
        base64::engine::general_purpose::STANDARD_NO_PAD.encode(Sha256::digest(key))
    ))
}

#[derive(Debug)]
pub enum SelectionError {
    Invalid(String),
    CertificateAuthority(String),
}

impl std::fmt::Display for SelectionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(message) | Self::CertificateAuthority(message) => {
                formatter.write_str(message)
            }
        }
    }
}

impl std::error::Error for SelectionError {}

impl From<String> for SelectionError {
    fn from(message: String) -> Self {
        Self::Invalid(message)
    }
}

impl From<&str> for SelectionError {
    fn from(message: &str) -> Self {
        Self::Invalid(message.to_owned())
    }
}

pub fn select_trusted_host_keys(
    text: &str,
    names: &[String],
    host_key_alias: &str,
    port: u16,
) -> Result<String, SelectionError> {
    if host_key_alias.is_empty()
        || host_key_alias.bytes().any(|byte| {
            byte.is_ascii_control()
                || byte.is_ascii_whitespace()
                || matches!(byte, b',' | b'!' | b'*' | b'?' | b'|')
        })
    {
        return Err("The SSH host-key alias is invalid. The operator must use a plain host name or address.".into());
    }
    let mut output = Vec::new();
    let mut certificate_authority = false;
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let Some(first) = fields.next().filter(|field| !field.starts_with('#')) else {
            continue;
        };
        let (marker, patterns) = if first.starts_with('@') {
            (Some(first), fields.next().unwrap_or_default())
        } else {
            (None, first)
        };
        if !matches_host(patterns, names) {
            continue;
        }
        if marker == Some("@cert-authority") {
            certificate_authority = true;
            continue;
        }
        if marker.is_some_and(|marker| marker != "@revoked") {
            return Err(format!("The known_hosts entry for {host_key_alias} uses an unsupported marker. The operator must inspect its trust policy.").into());
        }
        let kind = fields.next().ok_or_else(|| format!("The known_hosts entry for {host_key_alias} has no key type. The operator must repair the entry."))?;
        let key = fields.next().ok_or_else(|| format!("The known_hosts entry for {host_key_alias} has no key. The operator must repair the entry."))?;
        known_host_fingerprint(key)?;
        for name in [
            host_key_alias.to_owned(),
            format!("[{host_key_alias}]:{port}"),
        ] {
            let line = format!(
                "{}{name} {kind} {key}",
                marker
                    .map(|marker| format!("{marker} "))
                    .unwrap_or_default()
            );
            if !output.contains(&line) {
                output.push(line);
            }
        }
    }
    if certificate_authority && output.is_empty() {
        return Err(SelectionError::CertificateAuthority(format!(
            "The trusted entry for {host_key_alias} is an SSH certificate authority. Resolute does not support @cert-authority entries. The operator must verify and trust this host's individual public key through the dashboard or command line."
        )));
    }
    Ok(if output.is_empty() {
        String::new()
    } else {
        output.join("\n") + "\n"
    })
}

pub fn read_sources(paths: &[&Path]) -> Result<String, String> {
    let mut combined = String::new();
    for path in paths {
        let file = match crate::storage::atomic::open_regular_file(path, false) {
            Ok(file) => file,
            Err(why) if why.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => {
                return Err(format!(
                    "The SSH trust file {} could not be read. The operator must restore a readable known-hosts file before retrying.",
                    crate::cli::ui::sanitize::strip_control(&path.to_string_lossy())
                ));
            }
        };
        let mut bytes = Vec::new();
        file.take(MAX_KNOWN_HOSTS+1).read_to_end(&mut bytes).map_err(|_|"The SSH trust file could not be read. The operator must restore a readable known-hosts file before retrying.".to_string())?;
        if bytes.len() as u64 > MAX_KNOWN_HOSTS {
            return Err("The SSH trust file exceeds the supported size. The operator must reduce it before retrying.".into());
        }
        combined.push_str(&String::from_utf8_lossy(&bytes));
        combined.push('\n');
    }
    Ok(combined)
}
#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> String {
        let mut blob = Vec::new();
        for field in [b"ssh-ed25519".as_slice(), [7u8; 32].as_slice()] {
            blob.extend_from_slice(&(field.len() as u32).to_be_bytes());
            blob.extend_from_slice(field);
        }
        base64::engine::general_purpose::STANDARD.encode(blob)
    }

    fn hashed_name(name: &str) -> String {
        let salt = [9u8; 20];
        let signing = ring::hmac::Key::new(ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &salt);
        let digest = ring::hmac::sign(&signing, name.as_bytes());
        format!(
            "|1|{}|{}",
            base64::engine::general_purpose::STANDARD.encode(salt),
            base64::engine::general_purpose::STANDARD.encode(digest.as_ref())
        )
    }

    #[test]
    fn aliases_names_ips_and_hashed_entries_select_only_the_approved_host_keys() {
        let names = lookup_names(
            "build-host",
            "machine.internal",
            "192.168.2.50".parse().unwrap(),
            2222,
            Some("trusted-host"),
        );
        for host in [
            "build-host",
            "machine.internal",
            "192.168.2.50",
            "[build-host]:2222",
            "[machine.internal]:2222",
            "[192.168.2.50]:2222",
            "trusted-host",
            "[trusted-host]:2222",
        ] {
            for entry in [host.to_owned(), hashed_name(host)] {
                let text = format!(
                    "{entry} ssh-ed25519 {}\nelsewhere.internal ssh-ed25519 {}\n",
                    key(),
                    base64::engine::general_purpose::STANDARD.encode(b"unrelated-key")
                );
                let selected = select_trusted_host_keys(&text, &names, "trusted-host", 2222).unwrap();
                assert!(
                    selected.contains(&format!("trusted-host ssh-ed25519 {}", key())),
                    "the existing trust form {host} was lost"
                );
                assert!(!selected.contains("elsewhere.internal"));
                assert!(
                    !selected.contains(
                        &base64::engine::general_purpose::STANDARD.encode(b"unrelated-key")
                    )
                );
            }
        }
        let denied = select_trusted_host_keys(
            &format!(
                "{} ssh-ed25519 {}\n",
                hashed_name("elsewhere.internal"),
                key()
            ),
            &names,
            "trusted-host",
            2222,
        )
        .unwrap();
        assert!(
            denied.is_empty(),
            "a wrong-name HMAC selected another host's key"
        );
        eprintln!(
            "measured all alias/name/IP/bracketed and HMAC known-host forms, with unrelated-name control"
        );
    }

    #[test]
    fn negated_patterns_revocations_and_certificate_authorities_keep_their_meaning() {
        let names = vec!["machine.internal".to_owned()];
        assert!(
            select_trusted_host_keys(
                &format!("*.internal,!machine.internal ssh-ed25519 {}\n", key()),
                &names,
                "machine.internal",
                22
            )
            .unwrap()
            .is_empty()
        );
        assert!(
            !select_trusted_host_keys(
                &format!("*.internal,!elsewhere.internal ssh-ed25519 {}\n", key()),
                &names,
                "machine.internal",
                22
            )
            .unwrap()
            .is_empty()
        );
        let revoked = select_trusted_host_keys(
            &format!("@revoked machine.internal ssh-ed25519 {}\n", key()),
            &names,
            "machine.internal",
            22,
        )
        .unwrap();
        assert!(revoked.starts_with("@revoked machine.internal ssh-ed25519 "));
        assert!(revoked.contains("@revoked [machine.internal]:22 ssh-ed25519 "));
        let refused = select_trusted_host_keys(
            &format!("@cert-authority machine.internal ssh-ed25519 {}\n", key()),
            &names,
            "machine.internal",
            22,
        )
        .unwrap_err();
        assert!(
            refused.to_string().contains("@cert-authority")
                && refused.to_string().contains("operator")
                && refused.to_string().contains("individual public key")
        );
    }

    #[test]
    fn malformed_selected_keys_and_host_alias_injection_are_refused() {
        let names = vec!["machine.internal".to_owned()];
        assert!(
            select_trusted_host_keys(
                "machine.internal ssh-ed25519 !invalid\n",
                &names,
                "machine.internal",
                22
            )
            .is_err()
        );
        assert!(
            select_trusted_host_keys(
                &format!("machine.internal ssh-ed25519 {}\n", key()),
                &names,
                "machine.internal\nInjected",
                22
            )
            .is_err()
        );
        assert!(
            select_trusted_host_keys(
                "elsewhere.internal ssh-ed25519 !invalid\n",
                &names,
                "machine.internal",
                22
            )
            .unwrap()
            .is_empty()
        );
        assert_eq!(
            known_host_fingerprint("dGVzdA==").unwrap(),
            "SHA256:n4bQgYhMfWWaL+qgxVrQFaO/TxsrC4Is0V1sFbDwCgg"
        );
    }
    #[test]
    fn explicit_individual_trust_is_selected_without_following_a_certificate_authority() {
        let names = vec!["machine.internal".to_owned()];
        let text = format!(
            "@cert-authority machine.internal ssh-ed25519 {}\nmachine.internal ssh-ed25519 {}\n",
            key(),
            key()
        );
        let selected = select_trusted_host_keys(&text, &names, "machine.internal", 22).unwrap();
        assert!(!selected.contains("@cert-authority"));
        assert!(selected.contains(&key()));
        assert!(matches!(
            select_trusted_host_keys(
                &format!("@cert-authority machine.internal ssh-ed25519 {}\n", key()),
                &names,
                "machine.internal",
                22
            ),
            Err(SelectionError::CertificateAuthority(_))
        ));
    }
    #[test]
    fn non_regular_known_host_sources_refuse_before_reading_pipe_bytes() {
        use std::io::{Read, Write};
        use std::os::fd::AsRawFd;
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        if let Some(why) = crate::enforcement::scratch_short_of(4096) {
            crate::enforcement::stood_down(
                "regular known-host source enforcement",
                Some(&why),
                "this filtered library gate after the operator frees scratch space",
            );
            return;
        }
        let root = crate::storage::scratch::root().join(format!(
            "known-host-source-{}",
            crate::mcp::tokens::random_hex_32().unwrap()
        ));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&root)
            .unwrap();
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let regular = root.join("known_hosts");
        std::fs::write(&regular, "approved-peer public-key-data\n").unwrap();
        assert!(
            read_sources(&[&regular])
                .unwrap()
                .contains("approved-peer public-key-data")
        );
        let pipe = root.join("pipe");
        let terminated = std::ffi::CString::new(pipe.as_os_str().as_bytes()).unwrap();
        // SAFETY: the private, terminated path remains live while mkfifo creates the disposable pipe.
        let made = unsafe { libc::mkfifo(terminated.as_ptr(), 0o600) };
        if made != 0 {
            let why = format!(
                "the fixture filesystem cannot create a FIFO: {}",
                std::io::Error::last_os_error()
            );
            crate::enforcement::stood_down(
                "regular known-host source enforcement",
                Some(&why),
                "this filtered library gate on a filesystem supporting FIFOs",
            );
            return;
        }
        let mut writer = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&pipe)
            .unwrap();
        let payload = b"pipe-data\n";
        writer.write_all(payload).unwrap();
        let mut control = [0; 10];
        writer.read_exact(&mut control).unwrap();
        assert_eq!(&control, payload);
        writer.write_all(payload).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let monitor = std::thread::spawn(move || {
            while !stopping.load(Ordering::Acquire) {
                let mut waiting: libc::c_int = 0;
                // SAFETY: writer owns the live FIFO descriptor and waiting is writable for the availability result.
                let available = unsafe { libc::ioctl(writer.as_raw_fd(), libc::FIONREAD, &mut waiting) };
                assert_eq!(available, 0);
                if waiting == 0 {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        });
        let result = read_sources(&[&pipe]);
        stop.store(true, Ordering::Release);
        monitor.join().unwrap();
        assert!(
            result.is_err(),
            "known-host trust consumed data from a FIFO instead of refusing its non-regular source"
        );
        eprintln!(
            "measured regular-file control and live FIFO refusal with a positive pipe-byte control"
        );
    }
}
