use super::{host_key_offer::Offer, ssh_known_hosts};
use crate::storage::Layout;
use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

pub const KIND: &str = "ssh_host_key";

pub const STORE: &str = "ssh-known-hosts";

const MOST_WAITING: usize = 64;

const LONGEST_WAIT: std::time::Duration = std::time::Duration::from_secs(8 * 60 * 60);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostKeyTarget {
    pub alias: String,
    pub host: String,
    pub peer: SocketAddr,
    pub host_key_alias: Option<String>,
}

pub struct Known {
    pub contents: String,
    pub notice: String,
}

pub fn host_key_store(layout: &Layout) -> PathBuf {
    layout.root().join(STORE)
}

pub fn host_key_lookup_names(target: &HostKeyTarget) -> Vec<String> {
    ssh_known_hosts::lookup_names(&target.alias, &target.host, target.peer.ip(), target.peer.port(), target.host_key_alias.as_deref())
}

pub fn lookup_alias(target: &HostKeyTarget) -> &str {
    target.host_key_alias.as_deref().unwrap_or(&target.alias)
}

fn operator_sources(operator_home: &Path) -> [PathBuf; 2] {
    [operator_home.join(".ssh/known_hosts"), PathBuf::from("/etc/ssh/ssh_known_hosts")]
}

fn selected(text: &str, names: &[String], alias: &str, port: u16) -> io::Result<(String, bool)> {
    match ssh_known_hosts::select_trusted_host_keys(text, names, alias, port) {
        Ok(text) => Ok((text, false)),
        Err(ssh_known_hosts::SelectionError::CertificateAuthority(_)) => Ok((String::new(), true)),
        Err(why) => Err(io::Error::other(why.to_string())),
    }
}

pub fn known_hosts(layout: &Layout, operator_home: &Path, target: &HostKeyTarget) -> io::Result<Known> {
    let [user, system] = operator_sources(operator_home);
    let own = host_key_store(layout);
    let base = ssh_known_hosts::read_sources(&[&user, &system]).map_err(io::Error::other)?;
    let saved = ssh_known_hosts::read_sources(&[&own]).map_err(io::Error::other)?;
    let names = host_key_lookup_names(target);
    let (base, base_authority) = selected(&base, &names, lookup_alias(target), target.peer.port())?;
    let (saved, saved_authority) = selected(&saved, &names, lookup_alias(target), target.peer.port())?;
    let notice = match base_authority || saved_authority {
        true => format!("Resolute does not follow @cert-authority SSH trust for {}. Only individual public keys are used. The operator can verify and approve an unknown key through the dashboard or terminal.\n", target.alias),
        false => String::new(),
    };
    Ok(Known { contents: with_the_saved_keys_first(&base, &saved), notice })
}

fn with_the_saved_keys_first(base: &str, saved: &str) -> String {
    let overridden = saved.lines().any(|line| !line.starts_with('@'));
    base.lines()
        .filter(|line| !overridden || line.starts_with("@revoked "))
        .chain(saved.lines())
        .map(|line| format!("{line}\n"))
        .collect()
}

fn has_key(lines: &str, offer: &Offer, revoked: bool) -> bool {
    lines.lines().any(|line| {
        let mut fields = line.split_whitespace();
        let first = fields.next().unwrap_or_default();
        let marked = first == "@revoked";
        if marked {
            fields.next();
        }
        marked == revoked && fields.next() == Some(offer.kind.as_str()) && fields.next() == Some(offer.key.as_str())
    })
}

pub struct Request {
    pub target: HostKeyTarget,
    pub offer: Offer,
    pub changed: bool,
    root: PathBuf,
    operator_home: PathBuf,
    session_id: String,
    call_id: String,
    created: std::time::Instant,
}

fn reviews_waiting() -> &'static std::sync::Mutex<Vec<Request>> {
    static WAITING: std::sync::OnceLock<std::sync::Mutex<Vec<Request>>> = std::sync::OnceLock::new();
    WAITING.get_or_init(Default::default)
}

fn the_same_call(request: &Request, root: &Path, session_id: &str, call_id: &str) -> bool {
    request.root == root && request.session_id == session_id && request.call_id == call_id
}

pub fn take_review(layout: &Layout, session_id: &str, call_id: &str) -> Option<Request> {
    let mut held = reviews_waiting().lock().unwrap_or_else(|error| error.into_inner());
    held.retain(|request| request.created.elapsed() < LONGEST_WAIT);
    let at = held.iter().position(|request| the_same_call(request, layout.root(), session_id, call_id))?;
    Some(held.remove(at))
}

pub(crate) fn session_may_trust(layout: &Layout, session_id: &str) -> bool {
    match crate::agents::origin::of_session(layout, session_id) {
        Ok(false) => true,
        Ok(true) => crate::daemon::platform_pairing::paired_session(layout, session_id),
        Err(_) => false,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn after_strict_failure(layout: &Layout, operator_home: &Path, session_id: &str, call_id: &str, target: &HostKeyTarget, offer: &Path, known: &str, still_running: bool) -> io::Result<String> {
    let Some(offer) = Offer::read_captured_offer(offer).map_err(io::Error::other)? else {
        return Ok(String::new());
    };
    let fingerprint = offer.host_key_fingerprint().map_err(io::Error::other)?;
    let host = format!("{} = {}", target.alias, target.peer);
    if has_key(known, &offer, true) {
        return Ok(format!("The SSH key {fingerprint} for {host} is revoked. The operator must investigate the remote machine and its known_hosts policy before retrying.\n"));
    }
    if has_key(known, &offer, false) {
        return Ok(String::new());
    }
    if !still_running {
        return Err(io::Error::other("The SSH call ended before its host-key offer could be reviewed. The operator can approve a fresh call."));
    }
    let mut held = reviews_waiting().lock().unwrap_or_else(|error| error.into_inner());
    held.retain(|request| request.created.elapsed() < LONGEST_WAIT);
    match held.iter().position(|request| the_same_call(request, layout.root(), session_id, call_id)) {
        Some(at) if held[at].offer.key != offer.key => {
            held.remove(at);
            return Err(io::Error::other("The same approved SSH call received different host keys. No key was saved. The operator must investigate the remote host before retrying."));
        }
        Some(_) => {}
        None if held.len() >= MOST_WAITING => {
            return Err(io::Error::other("Too many SSH host keys await review. The operator can finish the outstanding calls before retrying."));
        }
        None => held.push(Request {
            target: target.clone(),
            offer,
            changed: known.lines().any(|line| !line.starts_with('@')),
            root: layout.root().to_path_buf(),
            operator_home: operator_home.to_path_buf(),
            session_id: session_id.into(),
            call_id: call_id.into(),
            created: std::time::Instant::now(),
        }),
    }
    Ok(format!("SSH refused host key {fingerprint} for {host}. A separate trust-and-save question follows after this failed call stops. The remote action will require a new approval.\n"))
}

impl Request {
    pub fn trust_question(&self) -> io::Result<String> {
        let fingerprint = self.offer.host_key_fingerprint().map_err(io::Error::other)?;
        Ok(match self.changed {
            true => format!("Trust and save the CHANGED SSH host key {fingerprint} for {} = {}? This host is already known with a different key; a changed key can mean the machine was reinstalled, or that something is intercepting the connection. Verify this fingerprint through a separate trusted channel. A changed key is never approved from a chat. This failed SSH call will not resume; approve a new call after saving.", self.target.alias, self.target.peer),
            false => format!("Trust and save the new SSH host key {fingerprint} for {} = {}? Verify this fingerprint through a separate trusted channel. This failed SSH call will not resume; approve a new call after saving.", self.target.alias, self.target.peer),
        })
    }

    pub fn trust_and_save(self, layout: &Layout, session_id: &str, policy: crate::storage::perms::Policy) -> io::Result<String> {
        if self.root != layout.root() || self.session_id != session_id || !session_may_trust(layout, session_id) {
            return Err(io::Error::other("The SSH trust review is no longer valid. The operator can approve a fresh SSH call."));
        }
        let path = host_key_store(layout);
        let lock = crate::storage::lock::exclusive(&path);
        if !lock.was_taken() {
            return Err(io::Error::other("The SSH trust store is busy. The operator can finish other trust changes and approve a fresh call."));
        }
        let [user, system] = operator_sources(&self.operator_home);
        let all = ssh_known_hosts::read_sources(&[&user, &system, &path]).map_err(io::Error::other)?;
        let names = host_key_lookup_names(&self.target);
        let (current, _) = selected(&all, &names, lookup_alias(&self.target), self.target.peer.port())?;
        if has_key(&current, &self.offer, true) {
            return Err(io::Error::other("This SSH key is now revoked. The operator must investigate the remote machine before retrying."));
        }
        let old = ssh_known_hosts::read_sources(&[&path]).map_err(io::Error::other)?;
        let next = replaced(&old, &names, lookup_alias(&self.target), self.target.peer.port(), &self.offer)?;
        if !session_may_trust(layout, session_id) {
            return Err(io::Error::other("The paired-owner proof ended before trust could be saved. The operator can approve a fresh call from the dashboard or command line."));
        }
        crate::storage::atomic::write_replace(&path, next.as_bytes(), policy, crate::storage::perms::Class::Private)?;
        Ok(format!("Saved SSH host key {}. The failed call did not resume. The operator can approve a new SSH call.", self.offer.host_key_fingerprint().map_err(io::Error::other)?))
    }
}

fn replaced(old: &str, names: &[String], alias: &str, port: u16, offer: &Offer) -> io::Result<String> {
    let mut next = String::new();
    for line in old.lines().filter(|line| !line.trim().is_empty()) {
        if line.starts_with('@') || selected(line, names, alias, port)?.0.is_empty() {
            next.push_str(line);
            next.push('\n');
        }
    }
    next.push_str(&format!("[{alias}]:{port} {} {}\n", offer.kind, offer.key));
    Ok(next)
}

#[cfg(test)]
pub(crate) fn queue_for_test(layout: &Layout, session_id: &str, call_id: &str, operator_home: PathBuf, target: HostKeyTarget, offer: Offer, changed: bool) {
    reviews_waiting().lock().unwrap_or_else(|error| error.into_inner()).push(Request {
        target,
        offer,
        changed,
        root: layout.root().to_path_buf(),
        operator_home,
        session_id: session_id.into(),
        call_id: call_id.into(),
        created: std::time::Instant::now(),
    });
}

#[cfg(test)]
pub(crate) fn offer_for_test(value: u8) -> Offer {
    tests::offer(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;

    pub(crate) fn offer(value: u8) -> Offer {
        let kind = "ssh-ed25519";
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&(kind.len() as u32).to_be_bytes());
        bytes.extend_from_slice(kind.as_bytes());
        bytes.extend_from_slice(&32u32.to_be_bytes());
        bytes.extend_from_slice(&[value; 32]);
        Offer::parse_public_host_key(kind, &base64::engine::general_purpose::STANDARD.encode(bytes)).unwrap()
    }

    #[test]
    fn saving_a_changed_key_never_silently_restores_the_old_key_or_discards_revocations() {
        let old = offer(1);
        let new = offer(2);
        let revoked = offer(3);
        let names = vec!["peer".to_string(), "[peer]:2222".to_string()];
        let base = format!("peer {} {}\n@revoked peer {} {}\n", old.kind, old.key, revoked.kind, revoked.key);
        let saved = format!("[peer]:2222 {} {}\nother {} {}\n", old.kind, old.key, old.kind, old.key);
        let next = replaced(&saved, &names, "peer", 2222, &new).unwrap();
        assert!(next.contains("other "));
        let select = |text: &str| selected(text, &names, "peer", 2222).unwrap().0;
        let chosen = with_the_saved_keys_first(&select(&base), &select(&next));
        assert!(has_key(&chosen, &new, false));
        assert!(!has_key(&chosen, &old, false));
        assert!(has_key(&chosen, &revoked, true));
        let without_saved = with_the_saved_keys_first(&select(&base), "");
        assert!(has_key(&without_saved, &old, false));
    }

    #[test]
    fn a_changed_key_is_queued_as_changed_and_a_known_revoked_or_switched_key_is_never_queued() {
        let root = crate::storage::scratch::root().join(format!("host-key-review-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let layout = Layout::at(root.join("home"));
        let target = HostKeyTarget { alias: "build-host".into(), host: "192.168.2.50".into(), peer: "192.168.2.50:22".parse().unwrap(), host_key_alias: None };
        let offered = |value: u8| {
            let path = root.join(format!("offer-{value}"));
            let key = offer(value);
            std::fs::write(&path, serde_json::json!({"type": key.kind, "key": key.key}).to_string()).unwrap();
            path
        };
        let line = |value: u8, marker: &str| { let key = offer(value); format!("{marker}build-host {} {}\n", key.kind, key.key) };
        let review = |call: &str, value: u8, known: &str| after_strict_failure(&layout, &root, "s_review", call, &target, &offered(value), known, true);
        let unknown = review("unknown", 1, "");
        let changed = review("changed", 2, &line(9, ""));
        let known = review("known", 3, &line(3, ""));
        let revoked = review("revoked", 4, &line(4, "@revoked "));
        let first = review("switched", 5, "");
        let switched = review("switched", 6, "");
        let ended = after_strict_failure(&layout, &root, "s_review", "ended", &target, &offered(7), "", false);
        let queued = |call: &str| take_review(&layout, "s_review", call).map(|request| request.changed);
        let rows = [("unknown", queued("unknown")), ("changed", queued("changed")), ("known", queued("known")), ("revoked", queued("revoked")), ("switched", queued("switched")), ("ended", queued("ended"))];
        eprintln!("host-key reviews queued (changed flag): {rows:?}; told unknown {unknown:?}, known {known:?}, revoked {revoked:?}, switched {:?}, ended {:?}", switched.as_ref().err(), ended.as_ref().err());
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(rows, [("unknown", Some(false)), ("changed", Some(true)), ("known", None), ("revoked", None), ("switched", None), ("ended", None)]);
        assert!(unknown.unwrap().contains("separate trust-and-save question") && first.is_ok());
        assert!(changed.is_ok() && known.unwrap().is_empty());
        assert!(revoked.unwrap().contains("is revoked"));
        assert!(switched.is_err_and(|why| why.to_string().contains("different host keys")));
        assert!(ended.is_err_and(|why| why.to_string().contains("ended before")));
    }

    #[test]
    fn every_chat_surface_can_only_deny_a_host_key() {
        assert!(crate::daemon::platform_asks::A_CHAT_ONLY_DENIES.contains(&KIND));
    }
}
