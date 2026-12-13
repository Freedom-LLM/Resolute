use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::net::IpAddr;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use serde_json::{Value, json};

pub const FILE: &str = "mcp/admission.json";

pub const MANUAL: &str = "The manual explains MCP network access under \"MCP network access and client places\".";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    Network(IpAddr),
    Account(u32),
}

impl Source {
    pub fn source_id(&self) -> String {
        match self { Self::Network(ip) => ip.to_string(), Self::Account(uid) => format!("account:{uid}") }
    }
    pub(crate) fn ban_id(&self) -> String {
        match self {
            Self::Network(IpAddr::V6(ip)) => ip.to_ipv4_mapped().map(|ip| ip.to_string()).unwrap_or_else(|| ip.to_string()),
            _ => self.source_id(),
        }
    }
    pub(crate) fn prefix_id(&self) -> Option<String> {
        match self {
            Self::Network(IpAddr::V6(ip)) if ip.to_ipv4_mapped().is_none() && !ip.is_loopback() => Some(format!("{}/64", std::net::Ipv6Addr::from(u128::from(*ip) & (u128::MAX << 64)))),
            _ => None,
        }
    }
    fn exempt_from_source_bans(&self) -> bool {
        match self {
            Self::Account(uid) => {
                // SAFETY: geteuid has no arguments or borrowed storage.
                *uid == unsafe { libc::geteuid() }
            }
            Self::Network(IpAddr::V4(ip)) => ip.is_loopback(),
            Self::Network(IpAddr::V6(ip)) => ip.is_loopback() || ip.to_ipv4_mapped().is_some_and(|ip| ip.is_loopback()),
        }
    }
}

#[derive(Clone, Default)]
struct Record {
    reservations: BTreeSet<String>,
    reservation_sources: BTreeMap<String, String>,
    pending_addresses: BTreeMap<String, Vec<String>>,
    plain_consent: bool,
    strikes: BTreeMap<String, Vec<u64>>,
    blocked: BTreeMap<String, u64>,
}

const SOURCE_WINDOWS: usize = 1024;
const SOURCE_BANS: usize = 4096;

impl Record {
    fn block(&mut self, source: &str, until: u64) -> Result<(), String> {
        if self.blocked.len() >= SOURCE_BANS && !self.blocked.contains_key(source) {
            return Err(format!("MCP admission already holds {SOURCE_BANS} live source bans. This failed authentication is refused without dropping a live ban. The operator can retry after a ban expires, or correct its cause and use `resolute mcp server network unblock ADDRESS`. {MANUAL}"));
        }
        self.blocked.insert(source.to_string(), until);
        Ok(())
    }

    fn retain_recent(&mut self, at: u64) {
        self.blocked.retain(|_, until| *until > at);
        self.strikes.retain(|_, times| { times.retain(|time| at.saturating_sub(*time) <= 600); !times.is_empty() });
        while self.strikes.len() > SOURCE_WINDOWS {
            let oldest = self.strikes.iter().min_by_key(|(_, times)| times.iter().max().copied().unwrap_or(0)).map(|(key, _)| key.clone());
            if let Some(oldest) = oldest { self.strikes.remove(&oldest); }
        }
        self.reservation_sources.retain(|token, _| self.reservations.contains(token));
    }
}

pub(crate) struct Admission {
    path: PathBuf,
    record: Record,
    unavailable: Option<String>,
    last_reopen: Option<std::time::Instant>,
}

pub(crate) fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|held| held.as_secs()).unwrap_or(0)
}

impl Admission {
    pub(crate) fn load(root: &Path) -> Self {
        let path = root.join(FILE);
        let read = (|| -> Result<Record, String> {
            let file = match std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(&path) {
                Ok(file) => file,
                Err(why) if why.kind() == std::io::ErrorKind::NotFound => return Ok(Record::default()),
                Err(why) => return Err(why.to_string()),
            };
            let metadata = file.metadata().map_err(|why| why.to_string())?;
            // SAFETY: geteuid returns the current account without accessing borrowed storage.
            if !metadata.is_file() || metadata.mode() & 0o077 != 0 || metadata.uid() != unsafe { libc::geteuid() } {
                return Err("the admission record must be a regular file owned by this account with mode 0600".into());
            }
            let mut bytes = Vec::new();
            file.take(1024 * 1024 + 1).read_to_end(&mut bytes).map_err(|why| why.to_string())?;
            if bytes.len() > 1024 * 1024 { return Err("the admission record exceeds 1 MiB".into()); }
            let value: Value = serde_json::from_slice(&bytes).map_err(|why| why.to_string())?;
            Ok(Record {
                reservations: serde_json::from_value(value.get("reservations").cloned().ok_or("Missing reservations")?).map_err(|why| why.to_string())?,
                reservation_sources: serde_json::from_value(value.get("reservation_sources").cloned().unwrap_or_else(|| json!({}))).map_err(|why| why.to_string())?,
                plain_consent: value.get("plain_consent").and_then(Value::as_bool).unwrap_or(false),
                pending_addresses: serde_json::from_value(value.get("pending_addresses").cloned().unwrap_or_else(|| json!({}))).map_err(|why| why.to_string())?,
                strikes: serde_json::from_value(value.get("strikes").cloned().ok_or("Missing strikes")?).map_err(|why| why.to_string())?,
                blocked: serde_json::from_value(value.get("blocked").cloned().ok_or("Missing blocked sources")?).map_err(|why| why.to_string())?,
            })
        })();
        match read {
            Ok(record) => Self { path, record, unavailable: None, last_reopen: None },
            Err(why) => Self { path, record: Record::default(), unavailable: Some(why), last_reopen: None },
        }
    }

    fn change(&mut self, change: impl FnOnce(&mut Record) -> Result<(), String>) -> Result<(), String> {
        self.change_at(now(), change)
    }

    fn change_at(&mut self, at: u64, change: impl FnOnce(&mut Record) -> Result<(), String>) -> Result<(), String> {
        self.change_at_with_wait(at, None, change)
    }

    fn change_at_with_wait(&mut self, at: u64, wait: Option<std::time::Duration>, change: impl FnOnce(&mut Record) -> Result<(), String>) -> Result<(), String> {
        if let Some(parent) = self.path.parent() { std::fs::create_dir_all(parent).map_err(|why| format!("Cannot create the MCP admission directory: {why}. {MANUAL}"))?; }
        let guard = match wait { Some(wait) => crate::storage::lock::exclusive_within(&self.path, wait), None => crate::storage::lock::exclusive(&self.path) };
        if !guard.was_taken() { return Err(format!("The MCP admission record cannot be locked. The operator can retry after the other admission writer finishes, or repair access to the admission directory. {MANUAL}")); }
        let root = self.path.parent().and_then(Path::parent).ok_or_else(|| format!("The MCP admission directory is unavailable. {MANUAL}"))?;
        let mut fresh = Self::load(root);
        fresh.ready()?;
        fresh.record.retain_recent(at);
        change(&mut fresh.record)?;
        fresh.record.retain_recent(at);
        let bytes = serde_json::to_vec(&json!({"reservations":fresh.record.reservations,"reservation_sources":fresh.record.reservation_sources,"pending_addresses":fresh.record.pending_addresses,"plain_consent":fresh.record.plain_consent,"strikes":fresh.record.strikes,"blocked":fresh.record.blocked})).map_err(|why| why.to_string())?;
        if bytes.len() > 1024 * 1024 { self.unavailable = Some("the admission record exceeds 1 MiB".into()); return self.ready(); }
        if let Err(why) = crate::storage::atomic::write_replace(&self.path, &bytes, crate::storage::perms::Policy::default(), crate::storage::perms::Class::Data) {
            self.unavailable = Some(format!("the admission record cannot be saved: {why}"));
            return self.ready();
        }
        self.record = fresh.record;
        self.unavailable = None;
        Ok(())
    }

    fn reopen_if_due(&mut self, at: u64) -> Result<(), String> {
        if self.unavailable.is_none() { return Ok(()); }
        if self.last_reopen.is_some_and(|tried| tried.elapsed() < std::time::Duration::from_secs(3)) {
            return self.ready();
        }
        let reopened = self.change_at_with_wait(at, Some(std::time::Duration::ZERO), |_| Ok(()));
        self.last_reopen = Some(std::time::Instant::now());
        reopened
    }

    pub(crate) fn ready(&self) -> Result<(), String> {
        match &self.unavailable {
            Some(why) => Err(format!("MCP admission is unavailable: {why}. {MANUAL}")),
            None => Ok(()),
        }
    }

    fn data_root_of_the_record(&self) -> Option<&Path> {
        self.path.parent().and_then(Path::parent)
    }

    fn holds_one_of_the_operators_devices(&self, prefix: &str, source: &Source) -> bool {
        let in_the_prefix = |address: &str| address.parse::<IpAddr>().is_ok_and(|address| Source::Network(address).prefix_id().as_deref() == Some(prefix));
        if self.record.reservation_sources.iter().any(|(token, address)| self.record.reservations.contains(token) && in_the_prefix(address)) {
            return true;
        }
        let Some(book) = self.data_root_of_the_record().and_then(|root| crate::daemon::devices::read_the_book(root).ok()) else { return false };
        let at_home = matches!(source, Source::Network(address) if crate::daemon::home_network::this_peer_is_home(*address));
        let named = |network: &str| network.strip_suffix("::/64").and_then(|head| format!("{head}::").parse::<IpAddr>().ok()).is_some_and(|address| Source::Network(address).prefix_id().as_deref() == Some(prefix));
        book.paired.iter().any(|device| device.networks.iter().any(|network| (at_home && network == "home") || named(network)))
    }

    pub(crate) fn permits(&mut self, source: &Source, at: u64) -> Result<(), String> {
        self.permits_existing(source, at)?;
        if matches!(source, Source::Network(_)) && !source.exempt_from_source_bans()
            && self.record.blocked.values().filter(|until| **until > at).count() >= SOURCE_BANS
            && !self.a_reserved_client_was_last_at(source)
            && !source.prefix_id().is_some_and(|prefix| self.holds_one_of_the_operators_devices(&prefix, source))
            && !matches!(source, Source::Network(address) if crate::daemon::home_network::this_peer_is_home(*address)) {
            return Err(format!("MCP admission holds {SOURCE_BANS} live source bans and cannot admit an unreserved network source. The operator can retry after a ban expires, or correct its cause and use `resolute mcp server network unblock ADDRESS`. {MANUAL}"));
        }
        Ok(())
    }

    pub(crate) fn permits_existing(&mut self, source: &Source, at: u64) -> Result<(), String> {
        if source.exempt_from_source_bans() { return Ok(()); }
        self.reopen_if_due(at)?;
        self.ready()?;
        if self.record.blocked.get(&source.ban_id()).is_some_and(|until| *until > at)
            || source.prefix_id().is_some_and(|prefix| self.record.blocked.get(&prefix).is_some_and(|until| *until > at) && !self.holds_one_of_the_operators_devices(&prefix, source)) {
            return Err(format!("This source is blocked for repeated authentication failures. {MANUAL}"));
        }
        Ok(())
    }

    pub(crate) fn strike(&mut self, source: &Source, at: u64) -> Result<(), String> {
        if source.exempt_from_source_bans() { return Ok(()); }
        self.reopen_if_due(at)?;
        let key = source.ban_id();
        let prefix = source.prefix_id().filter(|prefix| !self.holds_one_of_the_operators_devices(prefix, source));
        let counted_alone = source.prefix_id().is_none();
        let mut refused = None;
        self.change_at(at, |record| {
            let strikes = record.strikes.entry(key.clone()).or_default();
            strikes.push(at);
            if strikes.len() >= 3 {
                if let Err(why) = record.block(&key, at.saturating_add(3600)) {
                    refused = Some(why);
                }
                if counted_alone { record.strikes.remove(&key); }
            }
            if let Some(prefix) = &prefix {
                let distinct = record.strikes.keys().filter_map(|address| address.parse::<IpAddr>().ok())
                    .filter(|address| Source::Network(*address).prefix_id().as_ref() == Some(prefix)).count();
                if distinct >= 3 && let Err(why) = record.block(prefix, at.saturating_add(3600)) {
                    refused = Some(why);
                }
            }
            Ok(())
        })?;
        refused.map_or(Ok(()), Err)
    }

    pub(crate) fn a_reserved_client_was_last_at(&self, source: &Source) -> bool {
        let address = source.source_id();
        self.record.reservation_sources.iter().any(|(token, held)| *held == address && self.record.reservations.contains(token))
    }

    pub(crate) fn reservation_count(&self) -> usize { self.record.reservations.len() }

    pub(crate) fn has_reservation(&self, token: &str) -> bool { self.record.reservations.contains(token) }

    pub(crate) fn hint_for(&self, source: &Source, occupied: &BTreeSet<String>) -> Option<String> {
        self.record.reservation_sources.iter().find(|(token, address)| **address == source.source_id() && self.record.reservations.contains(*token) && !occupied.contains(*token)).map(|(token, _)| token.clone())
    }

    pub(crate) fn reserve(&mut self, token: &str, slots: usize, source: Option<&Source>, other_pending: usize) -> Result<(), String> {
        let token = token.to_string();
        let source = source.map(Source::source_id);
        self.change(|record| {
            if !record.reservations.contains(&token) && record.reservations.len().saturating_add(other_pending) >= slots { return Err(format!("All {slots} MCP network places are reserved or pending. {MANUAL}")); }
            record.reservations.insert(token.clone());
            if let Some(source) = source { record.reservation_sources.insert(token, source); }
            Ok(())
        })
    }

    pub(crate) fn plain_consent(&self) -> bool { self.unavailable.is_none() && self.record.plain_consent }

    pub(crate) fn set_plain_consent(&mut self, consent: bool) -> Result<(), String> {
        self.change(|record| { record.plain_consent = consent; Ok(()) })
    }

    pub(crate) fn retain_tokens(&mut self, live: &[String]) -> Result<(), String> {
        if self.record.reservations.iter().all(|token| live.contains(token)) && self.record.pending_addresses.keys().all(|token| live.contains(token)) { return Ok(()); }
        self.change(|record| {
            record.reservations.retain(|token| live.contains(token));
            record.reservation_sources.retain(|token, _| live.contains(token));
            record.pending_addresses.retain(|token, _| live.contains(token));
            Ok(())
        })
    }

    pub(crate) fn network_origin(&self, token: &str) -> Option<IpAddr> {
        self.record.reservation_sources.get(token).and_then(|source| source.parse().ok())
    }

    pub(crate) fn new_address(&mut self, token: &str, address: IpAddr) -> Result<(), String> {
        self.change(|record| {
            let pending = record.pending_addresses.entry(token.to_string()).or_default();
            pending.retain(|previous| *previous != address.to_string());
            pending.push(address.to_string());
            if pending.len() > 8 { pending.remove(0); }
            Ok(())
        })
    }

    pub(crate) fn approve_origin(&mut self, token: &str, address: IpAddr) -> Result<(), String> {
        self.change(|record| {
            if record.reservations.contains(token) { record.reservation_sources.insert(token.to_string(), address.to_string()); }
            record.pending_addresses.remove(token);
            Ok(())
        })
    }

    pub(crate) fn forget(&mut self, token: &str) -> Result<(), String> {
        self.change(|record| {
            record.reservations.remove(token);
            record.reservation_sources.remove(token);
            record.pending_addresses.remove(token);
            Ok(())
        })
    }

    pub(crate) fn release(&mut self, token: &str) -> Result<(), String> {
        self.change(|record| { record.reservations.remove(token); record.reservation_sources.remove(token); Ok(()) })
    }

    pub(crate) fn unblock(&mut self, source: &str) -> Result<(), String> {
        let source = source.parse::<IpAddr>().ok().map(|ip| Source::Network(ip).ban_id()).unwrap_or_else(|| source.to_string());
        self.change(|record| {
            record.blocked.remove(&source);
            record.strikes.remove(&source);
            if source.ends_with("/64") {
                record.strikes.retain(|address, _| address.parse::<IpAddr>().ok().is_none_or(|address| Source::Network(address).prefix_id().as_deref() != Some(source.as_str())));
            }
            Ok(())
        })
    }

    pub(crate) fn capacity(&self, slots: usize) -> Result<(), String> {
        self.ready()?;
        if slots < self.record.reservations.len() {
            return Err(format!("{slots} MCP places cannot hold the reserved tokens: {}. {MANUAL}", self.record.reservations.iter().cloned().collect::<Vec<_>>().join(", ")));
        }
        Ok(())
    }

    pub(crate) fn status(&self, slots: usize) -> Value {
        json!({"slots":slots, "reservations":self.record.reservations, "pending_addresses":self.record.pending_addresses.iter().flat_map(|(token, addresses)| addresses.iter().map(move |address| json!({"token_id":token,"address":address}))).collect::<Vec<_>>(), "blocked":self.record.blocked.iter().filter(|(_, until)| **until > now()).map(|(source, until)| json!({"source":source,"until":until})).collect::<Vec<_>>(), "unavailable":self.unavailable})
    }
}

fn decode_hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) { return None; }
    (0..text.len()).step_by(2).map(|at| u8::from_str_radix(text.get(at..at + 2)?, 16).ok()).collect()
}

pub(crate) struct DeviceChallenge {
    token: String,
    source: String,
    client: u64,
    nonce: String,
    expires_at: u64,
    issued: std::time::Instant,
    channel_binding: Option<String>,
}

impl DeviceChallenge {
    pub(crate) fn issue(token: &str, source: &Source, client: u64, channel_binding: Option<String>) -> Result<Self, String> {
        Ok(Self { token:token.to_string(),source:source.source_id(),client,nonce:crate::mcp::tokens::random_hex_32().map_err(|why| format!("The MCP device challenge cannot be created: {why}. {MANUAL}"))?,expires_at:now().saturating_add(60),issued:std::time::Instant::now(),channel_binding })
    }
    fn device_proof_message(&self) -> String {
        format!("resolute-mcp-device/2\n{}\n{}\n{}\n{}\n{}\n{}", self.nonce, self.token, self.source, self.client, self.expires_at, self.channel_binding.as_deref().unwrap_or("plain"))
    }
    pub(crate) fn value(&self) -> Value {
        json!({"nonce":self.nonce,"token_id":self.token,"address":self.source,"client_id":self.client,"expires_at":self.expires_at,"proof_version":2,"channel_binding_type":if self.channel_binding.is_some() {"tls-exporter"} else {"plain"}})
    }
    pub(crate) fn verify(self, token: &str, source: &Source, client: u64, proof: (&str, &str, Option<&str>), public_key: &str) -> bool {
        let (nonce, signature, channel_binding) = proof;
        match self.channel_binding.as_deref() {
            Some(expected) if channel_binding != Some(expected) => return false,
            None if channel_binding.is_some_and(|binding| binding != "plain") => return false,
            _ => {}
        }
        if self.token != token || self.source != source.source_id() || self.client != client || self.nonce != nonce || self.expires_at <= now() || self.issued.elapsed() >= std::time::Duration::from_secs(60) { return false; }
        let Some((public, signature)) = decode_hex(public_key).zip(decode_hex(signature)) else { return false; };
        ed25519_dalek::VerifyingKey::try_from(public.as_slice()).ok().zip(ed25519_dalek::Signature::from_slice(&signature).ok())
            .is_some_and(|(key, signature)| key.verify_strict(self.device_proof_message().as_bytes(), &signature).is_ok())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct AdmissionFixture(std::path::PathBuf);

    impl AdmissionFixture {
        fn new() -> Option<Self> {
            let scratch = crate::storage::scratch::root();
            let base = std::env::var_os("RESOLUTE_TEST_FIXTURES").map(std::path::PathBuf::from).unwrap_or_else(|| scratch.clone());
            if [base.as_path(), scratch.as_path()].iter().any(|path| crate::sandbox::disk::free_bytes_near(path).unwrap() < crate::sandbox::disk::TEST_WRITE_FLOOR) {
                crate::enforcement::stood_down("admission persistence fixtures", Some("fixture disk is below the test write floor; the operator frees space before measuring"), "these filtered library rows after the operator frees fixture space");
                return None;
            }
            let root = base.join(format!("admission-bounds-{}", crate::session::live::new_id()));
            std::fs::create_dir_all(&root).unwrap();
            Some(Self(root))
        }
    }

    impl Drop for AdmissionFixture {
        fn drop(&mut self) {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(self.0.join("mcp"), std::fs::Permissions::from_mode(0o700));
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn admission_followup_unavailable_reopen_does_not_wait_for_a_companion_lock() {
        let Some(root) = AdmissionFixture::new() else { return; };
        let mut admission = Admission::load(&root.0);
        let source = Source::Network("198.19.0.9".parse().unwrap());
        admission.reserve("device", 32, Some(&source), 0).unwrap();
        admission.unavailable = Some("storage was unavailable".into());
        let holder = crate::storage::lock::exclusive(&root.0.join(FILE));
        assert!(holder.was_taken());
        let before = crate::storage::lock::LOCK_WAIT_IN_THIS_TEST.with(|wait| wait.replace(Some(std::time::Duration::from_millis(400))));
        let started = std::time::Instant::now();
        let refused = admission.permits(&source, now());
        let elapsed = started.elapsed();
        crate::storage::lock::LOCK_WAIT_IN_THIS_TEST.with(|wait| wait.set(before));
        drop(holder);
        assert!(refused.is_err());
        assert!(admission.permits(&source, now()).is_err(), "retry pacing was bypassed after contention");
        admission.last_reopen = None;
        assert!(admission.permits(&source, now()).is_ok());
        assert!(admission.has_reservation("device"));
        assert!(elapsed < std::time::Duration::from_millis(200), "degraded admission waited for a companion lock for {elapsed:?}");
        eprintln!("measured contended refusal in {elapsed:?}, paced refusal and repaired-state recovery");
    }

    #[test]
    fn admission_followup_capacity_refused_strikes_clear_single_address_history_and_keep_prefix_evidence() {
        let Some(root) = AdmissionFixture::new() else { return; };
        let mut admission = Admission::load(&root.0);
        let at = now();
        admission.change_at(at, |record| {
            for n in 0..SOURCE_BANS as u32 {
                record.blocked.insert(std::net::Ipv4Addr::from(0xc6120001u32 + n).to_string(), at + 3600);
            }
            Ok(())
        }).unwrap();
        let network_sources = ["198.19.0.7", "::ffff:198.19.0.8", "fd12:3456:789a:8::1"].map(|address| Source::Network(address.parse().unwrap()));
        for source in network_sources.into_iter().chain([Source::Account(u32::MAX)]) {
            admission.strike(&source, at).unwrap();
            admission.strike(&source, at).unwrap();
            assert_eq!(admission.record.strikes.get(&source.ban_id()).unwrap().len(), 2);
            assert!(admission.strike(&source, at).unwrap_err().contains("operator"));
            let persisted = Admission::load(&root.0);
            assert_eq!(persisted.record.blocked.len(), SOURCE_BANS);
            assert!(!persisted.record.blocked.contains_key(&source.ban_id()));
            if source.prefix_id().is_some() {
                assert_eq!(persisted.record.strikes.get(&source.ban_id()).unwrap().len(), 3);
            } else {
                assert!(!persisted.record.strikes.contains_key(&source.ban_id()), "capacity refusal kept single-address strike history");
            }
        }
        eprintln!("measured persisted IPv4, mapped-address and account pruning with IPv6 prefix evidence retained");
    }

    #[test]
    fn admission_capacity_keeps_home_network_peers() {
        let Some(root) = AdmissionFixture::new() else { return; };
        let Some((address, _)) = crate::daemon::home_network::the_boxs_own_subnets().into_iter().find(|(address, _)| crate::daemon::home_network::a_subnet_home_can_be(*address)) else {
            crate::enforcement::stood_down("home-network admission capacity", Some("this host has no eligible home subnet; the operator runs this row on a host with a home interface"), "this filtered library row on a host with a home interface");
            return;
        };
        let source = Source::Network(address);
        assert!(!source.exempt_from_source_bans());
        assert!(crate::daemon::home_network::this_peer_is_home(address));
        let mut admission = Admission::load(&root.0);
        let at = now();
        assert!(admission.permits(&source, at).is_ok());
        admission.change_at(at, |record| {
            for n in 0..4096u32 { record.blocked.insert(std::net::Ipv4Addr::from(0xc6120001u32 + n).to_string(), at + 3600); }
            Ok(())
        }).unwrap();
        eprintln!("home-network interface control passed at full ban capacity");
        assert!(admission.permits(&source, at).is_ok(), "a home-network peer was refused at capacity");
        admission.change_at(at, |record| { record.blocked.insert(source.ban_id(), at + 3600); Ok(()) }).unwrap();
        assert!(admission.permits(&source, at).unwrap_err().contains("blocked for repeated authentication failures"), "home-network exemption bypassed or hid an individual ban");
    }

    #[test]
    fn admission_capacity_keeps_rotating_operator_device_addresses() {
        let Some(root) = AdmissionFixture::new() else { return; };
        let mut admission = Admission::load(&root.0);
        let at = now();
        let source = |address: &str| Source::Network(address.parse().unwrap());
        let reserved = source("fd12:3456:789a:2::1");
        let rotating = source("fd12:3456:789a:2::77");
        let paired = source("fd12:3456:789a:3::88");
        let stranger = source("fd12:3456:789a:4::99");
        admission.reserve("device", 32, Some(&reserved), 0).unwrap();
        let book = json!({"paired":[{"id":"phone","label":"Phone","level":"admin","secret_sha256":"x","paired_at":1,"last_seen":1,"networks":["fd12:3456:789a:3::/64"]}],"waiting":[]});
        crate::storage::atomic::write_replace(&crate::daemon::devices::book_path(&root.0), book.to_string().as_bytes(), crate::storage::perms::Policy::new(0o600), crate::storage::perms::Class::Data).unwrap();
        assert!(admission.holds_one_of_the_operators_devices(&rotating.prefix_id().unwrap(), &rotating));
        assert!(admission.holds_one_of_the_operators_devices(&paired.prefix_id().unwrap(), &paired));
        assert!(admission.permits(&stranger, at).is_ok());
        admission.change_at(at, |record| {
            for n in 0..4096u32 { record.blocked.insert(std::net::Ipv4Addr::from(0xc6120001u32 + n).to_string(), at + 3600); }
            Ok(())
        }).unwrap();
        assert!(admission.permits(&stranger, at).is_err());
        eprintln!("full-capacity stranger refusal and reserved/paired prefix controls passed");
        assert!(admission.permits(&rotating, at).is_ok(), "a reserved device's rotating address was refused");
        assert!(admission.permits(&paired, at).is_ok(), "a paired device's rotating address was refused");
        admission.change_at(at, |record| { record.blocked.insert(paired.ban_id(), at + 3600); Ok(()) }).unwrap();
        assert!(admission.permits(&paired, at).unwrap_err().contains("blocked for repeated authentication failures"), "device exemption bypassed or hid an individual ban");
    }

    #[test]
    fn admission_fold_full_list_refuses_only_unreserved_network_sources() {
        let Some(root) = AdmissionFixture::new() else { return; };
        let mut admission = Admission::load(&root.0);
        let at = now();
        let known = Source::Network("198.19.0.1".parse().unwrap());
        let fresh = Source::Network("198.19.0.2".parse().unwrap());
        admission.reserve("device", 32, Some(&known), 0).unwrap();
        assert!(admission.permits(&fresh, at).is_ok());
        admission.change_at(at, |record| {
            for n in 0..4096u32 { record.blocked.insert(std::net::Ipv4Addr::from(0xc6120001u32 + n).to_string(), at + 3600); }
            Ok(())
        }).unwrap();
        assert!(admission.permits(&known, at).is_ok());
        assert!(admission.permits(&Source::Network("127.0.0.1".parse().unwrap()), at).is_ok());
        eprintln!("full-list reservation and local controls passed");
        assert!(admission.permits(&fresh, at).is_err(), "a full ban list admitted an unreserved network source");
        assert!(admission.permits(&fresh, at + 3601).is_ok());
    }

    #[test]
    fn admission_fold_prefix_pressure_keeps_successful_address_ban() {
        let Some(root) = AdmissionFixture::new() else { return; };
        let mut admission = Admission::load(&root.0);
        let at = now();
        let source = Source::Network("fd12:3456:789a:8::1".parse().unwrap());
        admission.change_at(at, |record| {
            for n in 0..4095u32 { record.blocked.insert(std::net::Ipv4Addr::from(0xc6120001u32 + n).to_string(), at + 3600); }
            for address in ["fd12:3456:789a:8::2", "fd12:3456:789a:8::3"] { record.strikes.insert(address.into(), vec![at]); }
            record.strikes.insert(source.ban_id(), vec![at, at]);
            Ok(())
        }).unwrap();
        assert_eq!(admission.record.blocked.len(), 4095);
        assert!(admission.permits(&source, at).is_ok());
        let result = admission.strike(&source, at);
        let persisted = Admission::load(&root.0);
        assert_eq!(persisted.record.blocked.get(&source.ban_id()), Some(&(at + 3600)), "prefix capacity discarded the successful address ban: {result:?}");
        assert_eq!(persisted.record.blocked.len(), 4096);
        assert!(!persisted.record.blocked.contains_key(&source.prefix_id().unwrap()));
    }

    #[test]
    fn admission_fold_unavailable_reopen_is_paced_across_permits_and_strikes() {
        let Some(root) = AdmissionFixture::new() else { return; };
        let at = now();
        let source = Source::Network("198.19.0.3".parse().unwrap());
        let mut original = Admission::load(&root.0);
        original.reserve("device", 32, Some(&source), 0).unwrap();
        let path = root.0.join(FILE);
        let saved = std::fs::read(&path).unwrap();
        crate::storage::atomic::write_replace(&path, b"{", crate::storage::perms::Policy::default(), crate::storage::perms::Class::Data).unwrap();
        let mut admission = Admission::load(&root.0);
        assert!(admission.permits(&source, at).is_err());
        crate::storage::atomic::write_replace(&path, &saved, crate::storage::perms::Policy::default(), crate::storage::perms::Class::Data).unwrap();
        for _ in 0..16 {
            assert!(admission.permits(&source, at + 10000).is_err(), "unavailable admission retried before the reopen interval");
            assert!(admission.strike(&source, at + 10000).is_err(), "source failure bypassed the reopen interval");
        }
        assert_eq!(std::fs::read(&path).unwrap(), saved);
        std::thread::sleep(std::time::Duration::from_millis(3100));
        assert!(admission.permits(&source, at).is_ok());
        assert!(admission.has_reservation("device"));
        eprintln!("measured paced refusal and same-instance timed recovery");
    }

    #[test]
    fn admission_pressure_bounds_new_bans_without_expiring_live_sources() {
        let started = std::time::Instant::now();
        let Some(root) = AdmissionFixture::new() else { return; };
        let mut admission = Admission::load(&root.0);
        let at = now();
        let held = Source::Network("198.18.0.1".parse().unwrap());
        for offset in 0..3 { admission.strike(&held, at + offset).unwrap(); }
        assert!(admission.permits(&held, at + 3).is_err());
        let other = Source::Network("198.19.0.1".parse().unwrap());
        assert!(admission.permits(&other, at + 3).is_ok());
        eprintln!("ordinary persisted ban and unrelated-source controls passed");
        admission.change_at(at + 3, |record| {
            for n in 1..4096u32 {
                record.blocked.insert(std::net::Ipv4Addr::from(0xc6120001u32 + n).to_string(), at + 3600);
            }
            Ok(())
        }).unwrap();
        assert_eq!(admission.record.blocked.len(), 4096);
        let mut last = Ok(());
        for offset in 4..7 { last = admission.strike(&other, at + offset); }
        let count = admission.record.blocked.len();
        let kept = Admission::load(&root.0).permits(&held, at + 7).is_err();
        let ready = admission.ready().is_ok();
        assert!(last.is_err() && count <= 4096 && kept && ready, "ban pressure grew or poisoned admission or lifted a live ban: result={last:?}, count={count}, kept={kept}, ready={ready}");
        let why = last.unwrap_err();
        assert!(why.to_lowercase().contains("operator") && why.to_lowercase().contains("retry"), "{why}");
        for offset in 3603..3606 { admission.strike(&other, at + offset).unwrap(); }
        assert!(admission.permits(&other, at + 3606).is_err());
        eprintln!("measured bounded ban pressure, live retention and expiration recovery in {:?}", started.elapsed());
    }

    #[test]
    fn admission_pressure_prefix_cap_preserves_refresh_and_legacy_bans() {
        let started = std::time::Instant::now();
        let Some(root) = AdmissionFixture::new() else { return; };
        let mut admission = Admission::load(&root.0);
        let at = now();
        let known = Source::Network("fd12:3456:789a:1::1".parse().unwrap());
        for address in ["fd12:3456:789a:1::1", "fd12:3456:789a:1::2", "fd12:3456:789a:1::3"] {
            admission.strike(&Source::Network(address.parse().unwrap()), at).unwrap();
        }
        let neighbor = Source::Network("fd12:3456:789a:1::4".parse().unwrap());
        let other = Source::Network("fd12:3456:789a:2::4".parse().unwrap());
        assert!(admission.permits(&neighbor, at + 1).is_err());
        assert!(admission.permits(&other, at + 1).is_ok());
        admission.change_at(at + 1, |record| {
            for n in 0..4096u32 {
                record.blocked.insert(std::net::Ipv4Addr::from(0xc6120001u32 + n).to_string(), at + 3600);
            }
            Ok(())
        }).unwrap();
        assert_eq!(admission.record.blocked.len(), 4097);
        admission.strike(&known, at + 2).unwrap();
        assert_eq!(admission.record.blocked.len(), 4097);
        assert_eq!(admission.record.blocked.get(&known.prefix_id().unwrap()), Some(&(at + 3602)));
        assert!(Admission::load(&root.0).permits(&neighbor, at + 2).is_err());
        admission.change_at(at + 3, |record| {
            record.blocked.remove("198.18.0.1");
            Ok(())
        }).unwrap();
        assert_eq!(admission.record.blocked.len(), 4096);
        let held = Source::Network("198.18.0.2".parse().unwrap());
        for offset in 4..7 { admission.strike(&held, at + offset).unwrap(); }
        assert_eq!(admission.record.blocked.len(), 4096);
        assert_eq!(admission.record.blocked.get(&held.ban_id()), Some(&(at + 3606)));
        eprintln!("ordinary prefix, unrelated-source, legacy retention and full-capacity refresh controls passed");
        for address in ["fd12:3456:789a:2::1", "fd12:3456:789a:2::2"] {
            admission.strike(&Source::Network(address.parse().unwrap()), at + 7).unwrap();
        }
        let refused = admission.strike(&Source::Network("fd12:3456:789a:2::3".parse().unwrap()), at + 7);
        let persisted = Admission::load(&root.0);
        assert!(refused.is_err() && admission.record.blocked.len() == 4096 && persisted.record.blocked.len() == 4096 && admission.ready().is_ok(), "prefix cap grew or poisoned admission: result={refused:?}, count={}", admission.record.blocked.len());
        assert_eq!(persisted.record.blocked.get(&held.ban_id()), Some(&(at + 3606)));
        assert!(admission.permits(&neighbor, at + 8).is_err());
        assert!(admission.permits(&other, at + 8).is_err());
        for address in ["fd12:3456:789a:2::1", "fd12:3456:789a:2::2", "fd12:3456:789a:2::3"] {
            admission.strike(&Source::Network(address.parse().unwrap()), at + 3607).unwrap();
        }
        assert!(admission.permits(&other, at + 3608).is_err());
        eprintln!("measured prefix cap, persisted retention and natural-expiry recovery in {:?}", started.elapsed());
    }

    #[test]
    fn admission_pressure_save_failure_recovers_only_after_storage_repair() {
        use std::os::unix::fs::PermissionsExt;
        let started = std::time::Instant::now();
        let Some(root) = AdmissionFixture::new() else { return; };
        if std::os::unix::fs::MetadataExt::uid(&std::fs::metadata(&root.0).unwrap()) == 0 {
            crate::enforcement::stood_down("admission permission failure", Some("root bypasses directory mode restrictions; the operator measures this row as an unprivileged account"), "these filtered library rows under an unprivileged account");
            return;
        }
        let mut admission = Admission::load(&root.0);
        let source = Source::Network("198.18.0.2".parse().unwrap());
        admission.reserve("device", 32, Some(&source), 0).unwrap();
        let parent = root.0.join("mcp");
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o500)).unwrap();
        let control = crate::storage::atomic::write_replace(&parent.join("probe"), b"probe", crate::storage::perms::Policy::default(), crate::storage::perms::Class::Data);
        assert!(control.is_err(), "the permission control did not stop a real write: {control:?}");
        let failed = admission.set_plain_consent(true);
        assert!(failed.is_err() && admission.unavailable.is_some(), "a failed save did not close admission: {failed:?}");
        assert!(admission.permits(&source, now()).is_err(), "admission reopened while saving was still impossible");
        eprintln!("real unwritable-directory and closed-admission controls passed");
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(3100));
        let recovered = admission.permits(&source, now());
        let preserved = admission.has_reservation("device") && !admission.plain_consent();
        assert!(recovered.is_ok() && admission.unavailable.is_none() && preserved, "the same admission instance did not recover authoritative persisted state after repair: {recovered:?}, preserved={preserved}");
        admission.set_plain_consent(true).unwrap();
        assert!(Admission::load(&root.0).plain_consent());
        eprintln!("measured save failure and same-instance storage repair in {:?}", started.elapsed());
    }

    #[test]
    fn admission_pressure_corrupt_record_requires_repair_then_reloads_bans() {
        let started = std::time::Instant::now();
        let Some(root) = AdmissionFixture::new() else { return; };
        let blocked = Source::Network("198.18.0.3".parse().unwrap());
        let other = Source::Network("198.18.0.4".parse().unwrap());
        let at = now();
        let mut original = Admission::load(&root.0);
        for offset in 0..3 { original.strike(&blocked, at + offset).unwrap(); }
        let path = root.0.join(FILE);
        let saved = std::fs::read(&path).unwrap();
        crate::storage::atomic::write_replace(&path, b"{", crate::storage::perms::Policy::default(), crate::storage::perms::Class::Data).unwrap();
        let mut admission = Admission::load(&root.0);
        assert!(admission.permits(&other, at + 3).is_err());
        assert!(admission.reserve("other", 32, Some(&other), 0).is_err());
        eprintln!("corrupt record refuses admission and mutation controls passed");
        crate::storage::atomic::write_replace(&path, &saved, crate::storage::perms::Policy::default(), crate::storage::perms::Class::Data).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(3100));
        let restored = admission.permits(&other, at + 3);
        let retained = admission.permits(&blocked, at + 3).is_err();
        assert!(restored.is_ok() && retained && admission.unavailable.is_none(), "repaired state did not reopen the same instance with its persisted ban: {restored:?}, retained={retained}");
        admission.reserve("other", 32, Some(&other), 0).unwrap();
        eprintln!("measured corrupt-record repair and authoritative ban reload in {:?}", started.elapsed());
    }

    #[test]
    fn bounding_strike_history_does_not_expire_a_live_ban() {
        let root = crate::storage::scratch::root().join(format!("mcp-live-bans-{}", crate::session::live::new_id()));
        let mut admission = Admission::load(&root);
        let at = now();
        admission.change(|record| {
            for n in 0..1030 { record.blocked.insert(format!("10.{}.{}.1", n / 256, n % 256), at + 3600); }
            Ok(())
        }).unwrap();
        let count = admission.record.blocked.len();
        let refused = admission.permits(&Source::Network("10.0.0.1".parse().unwrap()), at + 1);
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(count, 1030, "a live ban was removed before its hour ended");
        assert!(refused.is_err(), "a source whose ban still has time was admitted");
    }

    #[test]
    fn rotating_ipv6_addresses_cannot_evade_a_prefix_strike() {
        let root = crate::storage::scratch::root().join(format!("mcp-prefix-strikes-{}", crate::session::live::new_id()));
        let mut admission = Admission::load(&root);
        for address in ["fd12:3456:789a:1::1", "fd12:3456:789a:1::2", "fd12:3456:789a:1::3"] { admission.strike(&Source::Network(address.parse().unwrap()), 1000).unwrap(); }
        let refused = admission.permits(&Source::Network("fd12:3456:789a:1::4".parse().unwrap()), 1001);
        std::fs::remove_dir_all(root).unwrap();
        assert!(refused.is_err(), "rotating interface addresses evaded the prefix's three failures");
    }

    fn three_addresses_strike_out_of(prefix: &str, admission: &mut Admission) {
        for host in ["1", "2", "3"] { admission.strike(&Source::Network(format!("{prefix}::{host}").parse().unwrap()), 1000).unwrap(); }
    }

    #[test]
    fn a_prefix_holding_a_reserved_clients_last_address_is_not_blocked_and_the_striking_address_still_is() {
        let held = Source::Network("fd12:3456:789a:1::10".parse().unwrap());
        let stranger = Source::Network("fd12:3456:789a:1::4".parse().unwrap());
        let control = crate::storage::scratch::root().join(format!("mcp-prefix-control-{}", crate::session::live::new_id()));
        let mut unheld = Admission::load(&control);
        three_addresses_strike_out_of("fd12:3456:789a:1", &mut unheld);
        let blocked_without_a_device = (unheld.permits(&held, 1001).is_err(), unheld.permits(&stranger, 1001).is_err());
        let root = crate::storage::scratch::root().join(format!("mcp-prefix-reserved-{}", crate::session::live::new_id()));
        let mut admission = Admission::load(&root);
        admission.reserve("phone", 32, Some(&held), 0).unwrap();
        three_addresses_strike_out_of("fd12:3456:789a:1", &mut admission);
        let device = Admission::load(&root).permits(&held, 1001);
        let neighbor = Admission::load(&root).permits(&stranger, 1001);
        let striker = Source::Network("fd12:3456:789a:1::1".parse().unwrap());
        for at in [1002, 1003] { admission.strike(&striker, at).unwrap(); }
        let struck = Admission::load(&root).permits(&striker, 1004);
        let prefix_recorded = Admission::load(&root).record.blocked.contains_key("fd12:3456:789a:1::/64");
        let _ = std::fs::remove_dir_all(control);
        let _ = std::fs::remove_dir_all(root);
        assert_eq!(blocked_without_a_device, (true, true), "the control failed: three addresses in a /64 with no device of the operator's did not block the /64");
        assert!(device.is_ok(), "the operator's reserved client was locked out by a /64 ban its neighbors earned: {device:?}");
        assert!(neighbor.is_ok() && !prefix_recorded, "a /64 holding the operator's reserved client was still blocked");
        assert!(struck.is_err(), "the address that struck out three times was not blocked on its own");
    }

    #[test]
    fn a_prefix_a_paired_device_was_seen_on_is_not_blocked_even_by_a_ban_recorded_before() {
        let root = crate::storage::scratch::root().join(format!("mcp-prefix-paired-{}", crate::session::live::new_id()));
        let mut admission = Admission::load(&root);
        three_addresses_strike_out_of("fd12:3456:789a:2", &mut admission);
        let stranger = Source::Network("fd12:3456:789a:2::4".parse().unwrap());
        let before = Admission::load(&root).permits(&stranger, 1001);
        let book = serde_json::json!({"paired": [{"id": "laptop", "label": "Laptop", "level": "admin", "secret_sha256": "x", "paired_at": 1, "last_seen": 1, "networks": [crate::daemon::devices::network_of("fd12:3456:789a:2::77".parse().unwrap())]}], "waiting": []});
        crate::storage::atomic::write_replace(&crate::daemon::devices::book_path(&root), book.to_string().as_bytes(), crate::storage::perms::Policy::new(0o600), crate::storage::perms::Class::Data).unwrap();
        let named = crate::daemon::devices::read_the_book(&root).map(|book| book.paired.len());
        let after = Admission::load(&root).permits(&stranger, 1001);
        let other = Admission::load(&root).permits(&Source::Network("fd12:3456:789a:9::4".parse().unwrap()), 1001);
        let _ = std::fs::remove_dir_all(root);
        assert!(before.is_err() && named == Ok(1), "the control failed: the /64 was not blocked before the device, or the device book was not read: {before:?} {named:?}");
        assert!(after.is_ok(), "a /64 a paired device was seen on stayed blocked: {after:?}");
        assert!(other.is_ok(), "an unrelated /64 was refused");
    }

    #[test]
    fn a_growing_strike_set_keeps_its_newest_entries_within_a_bound() {
        let root = crate::storage::scratch::root().join(format!("mcp-bounded-strikes-{}", crate::session::live::new_id()));
        let mut admission = Admission::load(&root);
        let at = now();
        admission.change(|record| {
            for n in 0..1500 { record.strikes.insert(format!("10.{}.{}.1", n / 256, n % 256), vec![at.saturating_sub(n % 600)]); }
            Ok(())
        }).unwrap();
        let count = admission.record.strikes.len();
        let newest = admission.record.strikes.contains_key("10.0.0.1");
        std::fs::remove_dir_all(root).unwrap();
        assert!(count <= 1024, "{count} address histories were retained without a per-window bound");
        assert!(newest, "the newest source history was evicted");
    }

    #[test]
    fn three_recent_failures_block_an_address_and_restart_keeps_it() {
        let root = crate::storage::scratch::root().join(format!("mcp-strikes-{}", crate::session::live::new_id()));
        let source = Source::Network("192.168.1.50".parse().unwrap());
        let mut admission = Admission::load(&root);
        admission.strike(&source, 1000).unwrap();
        admission.strike(&source, 1100).unwrap();
        assert!(admission.permits(&source, 1100).is_ok());
        admission.strike(&source, 1200).unwrap();
        assert!(Admission::load(&root).permits(&source, 1201).is_err());
        assert!(Admission::load(&root).permits(&source, 4800).is_ok());
        admission.unblock(&source.source_id()).unwrap();
        assert!(Admission::load(&root).permits(&source, 1201).is_ok());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failures_outside_ten_minutes_do_not_combine() {
        let root = crate::storage::scratch::root().join(format!("mcp-strike-window-{}", crate::session::live::new_id()));
        let source = Source::Network("192.168.1.51".parse().unwrap());
        let mut admission = Admission::load(&root);
        for at in [1000, 1601, 2202] { admission.strike(&source, at).unwrap(); }
        assert!(admission.permits(&source, 2202).is_ok());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_owner_account_is_never_blocked() {
        let root = crate::storage::scratch::root().join(format!("mcp-owner-strikes-{}", crate::session::live::new_id()));
        // SAFETY: geteuid reads the current account without any borrowed storage.
        let source = Source::Account(unsafe { libc::geteuid() });
        let mut admission = Admission::load(&root);
        for _ in 0..8 { admission.strike(&source, 1000).unwrap(); }
        assert!(admission.permits(&source, 1001).is_ok());
        assert!(admission.record.blocked.is_empty());
    }

    #[test]
    fn a_lower_capacity_names_every_token_that_holds_a_place() {
        let root = crate::storage::scratch::root().join(format!("mcp-reservation-capacity-{}", crate::session::live::new_id()));
        let mut admission = Admission::load(&root);
        for n in 0..40 { admission.reserve(&format!("token{n}"), 40, None, 0).unwrap(); }
        let why = Admission::load(&root).capacity(32).unwrap_err();
        for n in 0..40 { assert!(why.contains(&format!("token{n}")), "{why}"); }
        assert!(admission.reserve("overflow", 40, None, 0).is_err());
        admission.release("token0").unwrap();
        assert!(admission.reserve("overflow", 40, None, 0).is_ok());
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(root.join("mcp/admission.json")).unwrap().permissions().mode() & 0o777, 0o600);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unreadable_admission_state_refuses_new_clients() {
        let root = crate::storage::scratch::root().join(format!("mcp-torn-admission-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(root.join("mcp")).unwrap();
        std::fs::write(root.join("mcp/admission.json"), "{").unwrap();
        assert!(Admission::load(&root).permits(&Source::Network("192.168.1.52".parse().unwrap()), 1000).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod challenge_lifetime_tests {
    use super::*;

    #[test]
    fn a_device_proof_expires_by_both_the_clock_and_elapsed_time() {
        use ed25519_dalek::Signer;
        let source = Source::Network("10.43.0.1".parse().unwrap());
        let signing = ed25519_dalek::SigningKey::from_bytes(&[4u8; 32]);
        let public: String = signing.verifying_key().to_bytes().iter().map(|byte| format!("{byte:02x}")).collect();
        for clock_expired in [false, true] {
            let mut challenge = DeviceChallenge::issue("token", &source, 3, None).unwrap();
            if clock_expired { challenge.expires_at = now().saturating_sub(1); }
            else { challenge.issued = std::time::Instant::now().checked_sub(std::time::Duration::from_secs(61)).unwrap(); }
            let nonce = challenge.nonce.clone();
            let signature: String = signing.sign(challenge.device_proof_message().as_bytes()).to_bytes().iter().map(|byte| format!("{byte:02x}")).collect();
            assert!(!challenge.verify("token", &source, 3, (&nonce, &signature, None), &public));
        }
    }
}

#[cfg(test)]
mod address_prefix_tests {
    use super::*;

#[test]
fn one_failing_ipv6_device_does_not_ban_its_whole_home_network() {
    let root = crate::storage::scratch::root().join(format!("address-failures-{}", crate::session::live::new_id()));
    let mut admission = Admission::load(&root);
    let bad = Source::Network("fd12:3456:789a:1::1".parse().unwrap());
    let neighbor = Source::Network("fd12:3456:789a:1::2".parse().unwrap());
    for _ in 0..3 { admission.strike(&bad, 1000).unwrap(); }
    let bad_blocked = admission.permits(&bad, 1001).is_err();
    let neighbor_allowed = Admission::load(&root).permits(&neighbor, 1001).is_ok();
    std::fs::remove_dir_all(root).unwrap();
    assert!(bad_blocked && neighbor_allowed, "one failing address banned a different device in its prefix");
}

#[test]
fn an_unblocked_prefix_stays_open_after_one_new_failure() {
    let root = crate::storage::scratch::root().join(format!("prefix-recovery-{}", crate::session::live::new_id()));
    let mut admission = Admission::load(&root);
    let at = now();
    for address in ["fd12:3456:789a:1::1", "fd12:3456:789a:1::2", "fd12:3456:789a:1::3"] {
        admission.strike(&Source::Network(address.parse().unwrap()), at).unwrap();
    }
    let neighbor = Source::Network("fd12:3456:789a:1::4".parse().unwrap());
    assert!(admission.permits(&neighbor, at).is_err());
    admission.unblock("fd12:3456:789a:1::/64").unwrap();
    admission.strike(&Source::Network("fd12:3456:789a:1::1".parse().unwrap()), at + 1).unwrap();
    let reopened = admission.permits(&neighbor, at + 1).is_ok();
    std::fs::remove_dir_all(root).unwrap();
    assert!(reopened, "one new failure restored an explicitly cleared prefix ban");
}

}
