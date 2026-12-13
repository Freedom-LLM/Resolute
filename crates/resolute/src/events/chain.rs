use std::io;
use std::path::{Path, PathBuf};

use crate::storage::atomic;
use crate::storage::perms::Policy;

pub const KEY_FILE: &str = "session-history.key";

pub const FILE: &str = "events.chain";
pub const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";
pub const HEADER: &str = "start";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub seq: u64,
    pub line_hash: [u8; 32],
    pub running: [u8; 32],
}

impl Link {
    pub fn render(&self) -> String {
        format!(
            "{} {} {}",
            self.seq,
            hex_of(&self.line_hash),
            hex_of(&self.running)
        )
    }

    pub fn parse(line: &str) -> Option<Link> {
        let mut fields = line.split_whitespace();
        let seq = fields.next()?.parse().ok()?;
        let line_hash = hash_of_hex(fields.next()?)?;
        let running = hash_of_hex(fields.next()?)?;
        if fields.next().is_some() {
            return None;
        }
        Some(Link {
            seq,
            line_hash,
            running,
        })
    }
}

pub fn hex_of(hash: &[u8; 32]) -> String {
    let mut out = String::with_capacity(64);
    for byte in hash {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

pub fn short(hash: &str) -> String {
    hash.chars().take(16).collect()
}

pub fn anchor(start: u64) -> String {
    super::log::sha256_hex(format!("{HEADER} {start}").as_bytes())
}

#[cfg(test)]
fn link_for(previous: &str, seq: u64, line: &str) -> Link {
    let line_hash = super::log::sha256(line.as_bytes());
    let running =
        super::log::sha256(format!("{previous}\n{seq}\n{}", hex_of(&line_hash)).as_bytes());
    Link {
        seq,
        line_hash,
        running,
    }
}

pub struct Chain {
    path: PathBuf,
    auth: Option<super::auth::Auth>,
    verified: bool,
    head: String,
    length: u64,
    start: u64,
    headed: bool,
    readable: Result<(), String>,
    bytes: u64,
    stamp: Option<std::time::SystemTime>,
}

impl Chain {
    pub fn beside(events_path: &Path) -> Chain {
        let path = events_path.with_file_name(FILE);
        let mut chain = Chain {
            auth: None,
            verified: false,
            head: GENESIS.to_string(),
            length: 0,
            start: 0,
            headed: false,
            readable: Ok(()),
            bytes: 0,
            stamp: None,
            path,
        };
        chain.reload(events_path);
        chain
    }

    pub fn has_a_file(&self) -> bool {
        self.path.exists()
    }

    fn reload(&mut self, events_path: &Path) {
        self.auth = super::auth::Auth::load(events_path).ok().flatten();
        self.verified = false;
        self.bytes = file_bytes(&self.path);
        self.stamp = file_stamp(&self.path);
        match read_chain(&self.path) {
            Ok(Chained {
                start: Some(start),
                links,
            }) => {
                self.head = links
                    .last()
                    .map(|l| hex_of(&l.running))
                    .unwrap_or_else(|| self.auth.as_ref().map_or_else(|| anchor(start), |auth| auth.anchor()));
                self.length = links.len() as u64;
                self.start = start;
                self.headed = true;
                self.readable = Ok(());
            }
            Err(err) if self.bytes > 0 => {
                self.head = GENESIS.to_string();
                self.length = 0;
                self.start = log_lines(events_path);
                self.headed = false;
                self.readable = Err(format!(
                    "{} cannot be read as a chain: {err}. Appending to it would leave a \
                     record that can never be verified. Recover the complete trusted record or have the owner review and accept it. Manual: Imported session history.",
                    self.path.display()
                ));
            }
            _ => {
                self.head = GENESIS.to_string();
                self.length = 0;
                self.start = log_lines(events_path);
                self.headed = false;
                self.readable = Ok(());
            }
        }
    }

    pub fn start(&self) -> u64 {
        self.start
    }

    pub fn head(&self) -> &str {
        &self.head
    }

    pub fn fingerprint(&self) -> String {
        short(&self.head)
    }

    pub(crate) fn prepare_append(&mut self, events_path: &Path) -> io::Result<()> {
        if file_bytes(&self.path) != self.bytes || file_stamp(&self.path) != self.stamp {
            self.reload(events_path);
        }
        if self.verified { return Ok(()); }
        if let Err(why) = &self.readable { return Err(io::Error::new(io::ErrorKind::InvalidData, why.clone())); }
        let refuse = |why: String| io::Error::new(io::ErrorKind::InvalidData, format!("{why} This history must be reviewed and explicitly accepted by the owner before continuation. Manual: Imported session history."));
        if self.headed {
            let mut index = LogIndex::of(events_path)?;
            index.torn_tail = false;
            let verdict = judged_as_a_session_log(verify_index(events_path, &index));
            if !verdict.holds() { return Err(refuse(verdict.sentence())); }
            self.auth = super::auth::Auth::load(events_path)?;
        } else if log_lines(events_path) == 0 && self.bytes == 0 {
            if events_path.with_file_name(super::auth::FILE).exists() {
                return Err(refuse("An authentication record already exists beside an empty history.".into()));
            }
            self.auth = Some(super::auth::Auth::create(events_path, 0, None)?);
            self.start = 0;
        } else {
            return Err(refuse("This imported or unchained history is not authenticated by this installation.".into()));
        }
        self.verified = true;
        Ok(())
    }

    pub fn extend(
        &mut self,
        events_path: &Path,
        seq: u64,
        line: &str,
        policy: Policy,
    ) -> io::Result<Link> {
        if !self.verified && !self.headed && log_lines(events_path) == 1 && self.bytes == 0 && !events_path.with_file_name(super::auth::FILE).exists() {
            self.auth = Some(super::auth::Auth::create(events_path, 0, None)?);
            self.verified = true;
        }
        let untrimmed = heal_torn_tail(&self.path, policy).err().map(|err| {
            format!(
                "the incomplete last line of {} could not be trimmed: {err}",
                self.path.display()
            )
        });
        if file_bytes(&self.path) != self.bytes || file_stamp(&self.path) != self.stamp {
            self.reload(events_path);
        }
        if !self.verified && self.headed {
            let mut index = LogIndex::of(events_path)?;
            if index.digests.last().is_some_and(|digest| digest.seq == Some(seq) && digest.hash == super::log::sha256(line.as_bytes())) {
                index.digests.pop();
            }
            let verdict = judged_as_a_session_log(verify_index(events_path, &index));
            if !verdict.holds() { return Err(io::Error::new(io::ErrorKind::InvalidData, verdict.sentence())); }
            self.auth = super::auth::Auth::load(events_path)?;
            self.verified = true;
        }
        if !self.verified { self.prepare_append(events_path)?; }
        if let Some(why) = untrimmed {
            self.readable = Err(why);
        }
        if let Err(why) = &self.readable {
            return Err(io::Error::new(io::ErrorKind::InvalidData, why.clone()));
        }
        if !self.headed {
            self.start = self.auth.as_ref().unwrap().start;
            self.head = self.auth.as_ref().unwrap().anchor();
            let link = self.auth.as_ref().unwrap().link(&self.head, seq, super::log::sha256(line.as_bytes()));
            atomic::append_lines(
                &self.path,
                &[&format!("{HEADER} {}", self.start), &link.render()],
                policy,
            )?;
            self.headed = true;
            self.head = hex_of(&link.running);
            self.length += 1;
            self.bytes = file_bytes(&self.path);
            self.stamp = file_stamp(&self.path);
            return Ok(link);
        }
        let link = self.auth.as_ref().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "The session authentication context is absent."))?.link(&self.head, seq, super::log::sha256(line.as_bytes()));
        atomic::append_line(&self.path, &link.render(), policy)?;
        self.head = hex_of(&link.running);
        self.length += 1;
        self.bytes = file_bytes(&self.path);
        self.stamp = file_stamp(&self.path);
        Ok(link)
    }
}

pub(crate) const PENDING_FILE: &str = "events.pending";

struct PendingAppend {
    version: u32,
    min_reader: u32,
    session_id: String,
    seq: u64,
    line_hash: String,
    head: String,
    log_bytes: u64,
    mac: Option<String>,
}

impl PendingAppend {
    fn pending_append_of(raw: &[u8]) -> Option<Self> {
        if raw.len() > 4096 { return None; }
        let value: serde_json::Value = serde_json::from_slice(raw).ok()?;
        let obj = value.as_object()?;
        let version = u32::try_from(obj.get("version")?.as_u64()?).ok()?;
        let min_reader = u32::try_from(obj.get("min_reader").unwrap_or(obj.get("version")?).as_u64()?).ok()?;
        if min_reader == 0 || min_reader > 2 || min_reader > version { return None; }
        Some(Self {
            version,
            min_reader,
            session_id: obj.get("session_id")?.as_str()?.to_string(),
            seq: obj.get("seq")?.as_u64()?,
            line_hash: obj.get("line_hash")?.as_str()?.to_string(),
            head: obj.get("head")?.as_str()?.to_string(),
            log_bytes: obj.get("log_bytes")?.as_u64()?,
            mac: obj.get("mac").and_then(serde_json::Value::as_str).map(str::to_string),
        })
    }

    fn unsigned(&self) -> serde_json::Value {
        serde_json::json!({"version":self.version,"min_reader":self.min_reader,"session_id":self.session_id,"seq":self.seq,"line_hash":self.line_hash,"head":self.head,"log_bytes":self.log_bytes})
    }

    fn bytes(&self) -> Vec<u8> {
        let mut value = self.unsigned();
        if let Some(mac) = &self.mac { value["mac"] = serde_json::json!(mac); }
        value.to_string().into_bytes()
    }

    fn authentication_bytes(&self, auth: &super::auth::Auth) -> Vec<u8> {
        format!("{}\n{}", auth.anchor(), self.unsigned()).into_bytes()
    }
}

impl Chain {
    pub(crate) fn hold_append(&mut self, events_path: &Path, event: &super::Event, line: &str, policy: Policy) -> io::Result<bool> {
        if file_bytes(&self.path) != self.bytes || file_stamp(&self.path) != self.stamp {
            self.reload(events_path);
        }
        if !self.headed || self.readable.is_err() {
            return Ok(false);
        }
        let mut pending = PendingAppend {
            version: 2,
            min_reader: 2,
            session_id: event.session.clone(),
            seq: event.seq,
            line_hash: super::log::sha256_hex(line.as_bytes()),
            head: self.head.clone(),
            log_bytes: std::fs::metadata(events_path)?.len(),
            mac: None,
        };
        let auth = self.auth.as_ref().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "The session authentication context is absent."))?;
        pending.mac = Some(auth.tag("pending", &pending.authentication_bytes(auth)));
        use std::os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt, PermissionsExt};
        let bytes = pending.bytes();
        let mode = policy.mode_for(crate::storage::perms::Class::Data);
        let file = atomic::open_regular_for_write(std::fs::OpenOptions::new().write(true).create(true).mode(mode),
            libc::O_NOFOLLOW | libc::O_CLOEXEC, &events_path.with_file_name(PENDING_FILE))?;
        let held = file.metadata()?;
        if !held.is_file() || held.nlink() != 1 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "The append receipt is not a regular single-link file."));
        }
        if held.mode() & 0o7777 != mode {
            file.set_permissions(std::fs::Permissions::from_mode(mode))?;
        }
        file.write_all_at(&bytes, 0)?;
        if held.len() > bytes.len() as u64 {
            file.set_len(bytes.len() as u64)?;
        }
        file.sync_data()?;
        Ok(true)
    }
}

#[derive(Debug)]
pub(crate) struct Recovery {
    pub(crate) message: String,
    pub(crate) events: u64,
}

pub(crate) fn recover_pending(events_path: &Path, session_id: &str, meta: &crate::session::Meta, policy: Policy) -> io::Result<Option<Recovery>> {
    #[cfg(test)]
    { recover_pending_checked(events_path, session_id, meta, policy, &|| {}) }
    #[cfg(not(test))]
    { recover_pending_checked(events_path, session_id, meta, policy) }
}

pub(crate) fn recover_pending_checked(events_path: &Path, session_id: &str, meta: &crate::session::Meta, policy: Policy, #[cfg(test)] before_body: &dyn Fn()) -> io::Result<Option<Recovery>> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    if meta.session_id != session_id {
        return Ok(None);
    }
    let guard = crate::storage::lock::exclusive(events_path);
    if !guard.was_taken() {
        return Ok(None);
    }
    if matches!(verify(events_path), Verdict::Torn) {
        let mut index = LogIndex::of(events_path)?;
        index.torn_tail = false;
        if !judged_as_a_session_log(verify_index(events_path, &index)).holds() { return Ok(None); }
        return match atomic::cut_a_torn_tail(events_path)? {
            atomic::TornTail::None => Ok(None),
            atomic::TornTail::Cut { bytes, not_kept: None } => Ok(Some(Recovery { message:format!("The authenticated complete events were preserved. The incomplete last {bytes} bytes were removed and kept in {}.", atomic::torn_tail_path(events_path).display()), events:0 })),
            atomic::TornTail::Cut { bytes, not_kept: Some(why) } => Ok(Some(Recovery { message:format!("The authenticated complete events were preserved. The incomplete last {bytes} bytes were removed but could not be kept ({why}). Manual: Imported session history."), events:0 })),
        };
    }
    if !meta.state.is_detachable() || !matches!(verify(events_path), Verdict::Extended { .. }) {
        return Ok(None);
    }
    let pending_path = events_path.with_file_name(PENDING_FILE);
    let pending_file = match std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(&pending_path) {
        Ok(file) if file.metadata()?.is_file() => file,
        _ => return Ok(None),
    };
    let mut raw = Vec::new();
    pending_file.take(4097).read_to_end(&mut raw)?;
    let Some(pending) = PendingAppend::pending_append_of(&raw) else { return Ok(None); };
    let Some(auth) = super::auth::Auth::load(events_path)? else { return Ok(None); };
    if pending.min_reader < 2 || !auth.verifies("pending", &pending.authentication_bytes(&auth), pending.mac.as_deref().unwrap_or("")) { return Ok(None); }
    if pending.session_id != session_id {
        return Ok(None);
    }
    let chained = read_chain(&events_path.with_file_name(FILE))?;
    let Some(0) = chained.start else { return Ok(None); };
    let Some(last) = chained.links.last() else { return Ok(None); };
    #[cfg(test)]
    before_body();
    let body = atomic::read_regular(events_path)?;
    if !body.ends_with(b"\n") {
        return Ok(None);
    }
    let Ok(body) = std::str::from_utf8(&body) else { return Ok(None); };
    let lines: Vec<&str> = body.strip_suffix('\n').unwrap().split('\n').collect();
    if lines.len() != chained.links.len() + 1 || pending.head != hex_of(&last.running) {
        return Ok(None);
    }
    let prefix = &lines[..chained.links.len()];
    let prefix_bytes = prefix.iter().map(|line| line.len() as u64 + 1).sum::<u64>();
    if prefix_bytes != pending.log_bytes || meta.last_seq > last.seq {
        return Ok(None);
    }
    let mut events = Vec::with_capacity(lines.len());
    for (at, line) in lines.iter().enumerate() {
        let event = match super::Event::from_json(line) {
            Ok(event) if event.session == session_id && super::validate(&event).is_ok() => event,
            _ => return Ok(None),
        };
        if event.seq != at as u64 {
            return Ok(None);
        }
        if at < chained.links.len() && chained.links[at].seq != event.seq {
            return Ok(None);
        }
        events.push(event);
    }
    if events.first().is_none_or(|event| event.event_type != "session_start")
        || crate::session::replay_state(&events[..chained.links.len()]) != Some(meta.state)
        || !crate::session::replay_state(&events[..chained.links.len()]).is_some_and(crate::session::State::is_detachable)
    {
        return Ok(None);
    }
    let line = lines.last().unwrap();
    let event = events.last().unwrap();
    if last.seq.checked_add(1) != Some(event.seq) || pending.seq != event.seq || pending.line_hash != super::log::sha256_hex(line.as_bytes()) {
        return Ok(None);
    }
    let link = auth.link(&pending.head, event.seq, super::log::sha256(line.as_bytes()));
    let mut repaired = format!("{HEADER} 0\n");
    for held in &chained.links {
        repaired.push_str(&held.render());
        repaired.push('\n');
    }
    repaired.push_str(&link.render());
    repaired.push('\n');
    atomic::write_replace(&events_path.with_file_name(FILE), repaired.as_bytes(), policy, crate::storage::perms::Class::Data)?;
    Ok(Some(Recovery { message:"The last 1 events were written just before an interrupted stop and had no chain entry; they are chained now. Their timestamps and contents were kept. This recovery requires a receipt authenticated by this installation; it is not proof against whoever owns this machine.".to_string(), events:1 }))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Unchained,
    Imported { why: String },
    Accepted { links: u64, head: String, from: u64, source: String },
    CoversNothing,
    Intact { links: u64, head: String, from: u64 },
    Edited { seq: u64 },
    Missing { seq: u64 },
    Duplicated { seq: u64 },
    Malformed { at: u64 },
    Torn,
    OutOfOrder { seq: u64 },
    Uncounted { claimed: u64, found: u64 },
    Broken { seq: u64 },
    Truncated { chained: u64, logged: u64 },
    Extended { chained: u64, logged: u64 },
    Unreadable { why: String },
    StartsLate { from: u64 },
}

impl Verdict {
    pub fn holds(&self) -> bool {
        matches!(self, Verdict::Intact { .. } | Verdict::Accepted { .. })
    }

    pub fn sentence(&self) -> String {
        match self {
            Verdict::Imported { why } => format!("This imported history: {why} It is readable, but has not been accepted as this installation's history. Manual: Imported session history."),
            Verdict::Accepted { links, head, source, .. } => format!("Imported history explicitly accepted by the owner, source fingerprint {source}. All {links} events match this installation's authenticated chain. Fingerprint {}.", short(head)),
            Verdict::Unchained => "This log carries no chain file, so nothing can be said about \
                 whether it has changed since it was written."
                .to_string(),
            Verdict::Duplicated { seq } => format!(
                "Event {seq} appears in the log more than once, so the log does not say \
                 which of them was written."
            ),
            Verdict::Malformed { at } => format!(
                "Line {at} of the log carries no sequence number, so it cannot be matched \
                 to the chain."
            ),
            Verdict::Torn => "The last line of the log is incomplete, so the log cannot be \
                 read as a whole record."
                .to_string(),
            Verdict::Uncounted { claimed, found } => format!(
                "The chain was written beside a log of {}, and {} before the events it \
                 covers, so events outside the chain's reach have been added or removed \
                 since it was written.",
                events(*claimed),
                sit(*found)
            ),
            Verdict::OutOfOrder { seq } => format!(
                "Event {seq} sits earlier in the log than the event the chain places \
                 before it: the order has changed since it was written."
            ),
            Verdict::CoversNothing => "The chain file beside this log covers no events, so \
                 nothing can be said about whether the log has changed since it was written."
                .to_string(),
            Verdict::Intact { links, head, from } if *from == 0 && *links == 1 => format!(
                "The one event in this log matches the chain. Fingerprint {}.",
                short(head)
            ),
            Verdict::Intact { links, head, from } if *from == 0 => format!(
                "All {links} events match the chain. Fingerprint {}.",
                short(head)
            ),
            Verdict::Intact { links, head, from } => format!(
                "The chain covers the last {} in this log and all of them match it. \
                 The {} before {} written without a chain and nothing can be said \
                 about {}. Fingerprint {}.",
                events(*links),
                events(*from),
                if *from == 1 { "it was" } else { "them were" },
                if *from == 1 { "it" } else { "them" },
                short(head)
            ),
            Verdict::Missing { seq } => {
                format!("Event {seq} is in the chain and is not in the log: it has been removed.")
            }
            Verdict::Edited { seq } => format!(
                "Event {seq} does not match the chain: the line carrying it is not the \
                 line that was written."
            ),
            Verdict::Broken { seq } => format!(
                "The chain breaks at event {seq}: its running hash does not follow the one before it."
            ),
            Verdict::Truncated { chained, logged } => format!(
                "The chain covers {} and the log offers {} where the chain reaches. \
                 {} missing from the end of the log.",
                events(*chained),
                events(*logged),
                are_missing(chained - logged)
            ),
            Verdict::Extended { chained, logged } => format!(
                "The chain covers {} and the log offers {} where the chain reaches. \
                 {} no chain entry.",
                events(*chained),
                events(*logged),
                have_none(logged - chained)
            ),
            Verdict::Unreadable { why } => format!("The chain file cannot be read: {why}"),
            Verdict::StartsLate { from } => format!(
                "The chain starts at event {from}, and a session's chain starts with its first \
                 event: the {} before it are not covered, so they may have been rewritten \
                 together with the chain, or the chain was removed and started again.",
                events(*from)
            ),
        }
    }
}

fn events(n: u64) -> String {
    if n == 1 {
        "1 event".to_string()
    } else {
        format!("{n} events")
    }
}

fn sit(n: u64) -> String {
    if n == 1 {
        "1 event sits".to_string()
    } else {
        format!("{n} events sit")
    }
}

fn have_none(n: u64) -> String {
    if n == 1 {
        "1 event in the log has".to_string()
    } else {
        format!("{n} events in the log have")
    }
}

fn are_missing(n: u64) -> String {
    if n == 1 {
        "1 event is".to_string()
    } else {
        format!("{n} events are")
    }
}

fn file_bytes(path: &Path) -> u64 {
    std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

fn file_stamp(path: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

fn ends_whole(path: &Path) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = crate::storage::atomic::open_regular_file(path, false) else {
        return true;
    };
    let Ok(end) = file.seek(SeekFrom::End(0)) else {
        return true;
    };
    if end == 0 {
        return true;
    }
    if file.seek(SeekFrom::End(-1)).is_err() {
        return true;
    }
    let mut last = [0u8; 1];
    match file.read_exact(&mut last) {
        Ok(()) => last[0] == b'\n',
        Err(_) => true,
    }
}

fn heal_torn_tail(path: &Path, policy: Policy) -> io::Result<()> {
    if ends_whole(path) {
        return Ok(());
    }
    let result = match atomic::read_lines(path) {
        Ok(result) => result,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    };
    if !result.torn_tail {
        return Ok(());
    }
    let whole = result.lines.join("\n");
    let body = if whole.is_empty() {
        String::new()
    } else {
        format!("{whole}\n")
    };
    atomic::write_replace(
        path,
        body.as_bytes(),
        policy,
        crate::storage::perms::Class::Data,
    )
}

pub fn seq_of(line: &str) -> Option<u64> {
    serde_json::from_str::<serde_json::Value>(line)
        .ok()?
        .get("seq")?
        .as_u64()
}

#[derive(Clone)]
pub struct LineDigest {
    pub seq: Option<u64>,
    pub hash: [u8; 32],
}

pub struct LogIndex {
    pub digests: Vec<LineDigest>,
    pub torn_tail: bool,
}

impl LogIndex {
    pub fn digest(line: &str) -> LineDigest {
        LineDigest {
            seq: seq_of(line),
            hash: super::log::sha256(line.as_bytes()),
        }
    }

    pub fn of(events_path: &Path) -> io::Result<LogIndex> {
        let mut digests = Vec::new();
        let scan = atomic::scan_lines(events_path, |_, line| {
            digests.push(LogIndex::digest(line));
        })?;
        Ok(LogIndex {
            digests,
            torn_tail: scan.torn_tail,
        })
    }
}

pub(crate) fn hash_of_hex(hex: &str) -> Option<[u8; 32]> {
    let bytes = hex.as_bytes();
    if bytes.len() != 64 || !bytes.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let mut out = [0u8; 32];
    for (at, slot) in out.iter_mut().enumerate() {
        let pair = std::str::from_utf8(&bytes[at * 2..at * 2 + 2]).ok()?;
        *slot = u8::from_str_radix(pair, 16).ok()?;
    }
    Some(out)
}

pub fn imported_fingerprint(events_path: &Path) -> io::Result<String> {
    let index = LogIndex::of(events_path)?;
    if index.torn_tail { return Err(io::Error::new(io::ErrorKind::InvalidData, "The last imported event is incomplete. Manual: Imported session history.")); }
    Ok(fingerprint_of(index.digests))
}

fn fingerprint_of(lines: impl IntoIterator<Item = LineDigest>) -> String {
    let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
    for line in lines {
        digest.update(&line.seq.unwrap_or(u64::MAX).to_be_bytes());
        digest.update(&line.hash);
    }
    hex_of(digest.finish().as_ref().try_into().unwrap())
}

pub fn accept_imported(events_path: &Path, fingerprint: &str, policy: Policy) -> io::Result<Verdict> {
    let guard = crate::storage::lock::exclusive(events_path);
    if !guard.was_taken() { return Err(io::Error::other("The session log is busy. Stop its writer, then review and accept the history again. Manual: Imported session history.")); }
    let body = atomic::read_lines(events_path)?;
    if body.torn_tail || body.lines.is_empty() { return Err(io::Error::other("Only a complete nonempty session log can be accepted. Manual: Imported session history.")); }
    if fingerprint_of(body.lines.iter().map(|line| LogIndex::digest(line))) != fingerprint {
        return Err(io::Error::other("The history changed after review. Read it again and confirm its new fingerprint. Manual: Imported session history."));
    }
    let mut session = None;
    for (at, line) in body.lines.iter().enumerate() {
        let event = super::Event::from_json(line).map_err(io::Error::other)?;
        if event.seq != at as u64 || super::validate(&event).is_err() || at == 0 && event.event_type != "session_start" || session.as_ref().is_some_and(|session| session != &event.session) {
            return Err(io::Error::other("The imported events are not one complete ordered session. Recover a complete source copy before accepting it. Manual: Imported session history."));
        }
        session = Some(event.session);
    }
    let auth = super::auth::Auth::create(events_path, 0, Some(fingerprint.to_string()))?;
    let mut head = auth.anchor();
    let mut chain = format!("{HEADER} 0\n");
    for (seq, line) in body.lines.iter().enumerate() {
        let link = auth.link(&head, seq as u64, super::log::sha256(line.as_bytes()));
        head = hex_of(&link.running);
        chain.push_str(&link.render());
        chain.push('\n');
    }
    atomic::write_replace(&events_path.with_file_name(FILE), chain.as_bytes(), policy, crate::storage::perms::Class::Data)?;
    Ok(verify(events_path))
}

pub fn verify(events_path: &Path) -> Verdict {
    verify_with(events_path, None)
}

fn without_a_chain(events_path: &Path, index: Option<&LogIndex>) -> Verdict {
    let owned;
    let read = match index {
        Some(index) => index,
        None => match LogIndex::of(events_path) {
            Ok(read) => {
                owned = read;
                &owned
            }
            Err(err) => {
                return Verdict::Unreadable {
                    why: err.to_string(),
                };
            }
        },
    };
    let mut seen = std::collections::BTreeSet::new();
    match read
        .digests
        .iter()
        .filter_map(|digest| digest.seq)
        .find(|seq| !seen.insert(*seq))
    {
        Some(seq) => Verdict::Duplicated { seq },
        None => Verdict::Unchained,
    }
}

pub fn verify_index(events_path: &Path, index: &LogIndex) -> Verdict {
    verify_with(events_path, Some(index))
}

fn verify_with(events_path: &Path, index: Option<&LogIndex>) -> Verdict {
    let chain_path = events_path.with_file_name(FILE);
    if !chain_path.exists() {
        return without_a_chain(events_path, index);
    }
    let (start, links) = match read_chain(&chain_path) {
        Ok(Chained {
            start: Some(start),
            links,
        }) => (start, links),
        Ok(Chained { start: None, .. }) => {
            return Verdict::Unreadable {
                why: "the chain does not open with a header".to_string(),
            };
        }
        Err(err) => {
            return Verdict::Unreadable {
                why: err.to_string(),
            };
        }
    };
    if links.is_empty() {
        return Verdict::CoversNothing;
    }

    let auth = match super::auth::Auth::load(events_path) {
        Ok(Some(auth)) if auth.start == start => auth,
        Ok(Some(_)) => return Verdict::Broken { seq: links[0].seq },
        Ok(_) => return Verdict::Imported { why: "No matching local authentication context is present.".into() },
        Err(why) => return Verdict::Imported { why: why.to_string() },
    };
    let owned: LogIndex;
    let digests: &[LineDigest] = match index {
        Some(index) => {
            if index.torn_tail {
                return Verdict::Torn;
            }
            &index.digests
        }
        None => match LogIndex::of(events_path) {
            Ok(index) => {
                if index.torn_tail {
                    return Verdict::Torn;
                }
                owned = index;
                &owned.digests
            }
            Err(err) => {
                return Verdict::Unreadable {
                    why: err.to_string(),
                };
            }
        },
    };

    let chained = links.len() as u64;
    let mut by_seq: std::collections::BTreeMap<u64, (usize, &[u8; 32])> =
        std::collections::BTreeMap::new();
    for (at, digest) in digests.iter().enumerate() {
        let Some(seq) = digest.seq else {
            return Verdict::Malformed { at: at as u64 + 1 };
        };
        if by_seq.insert(seq, (at, &digest.hash)).is_some() {
            return Verdict::Duplicated { seq };
        }
    }

    let mut previous = auth.anchor();
    let mut absent: Vec<u64> = Vec::new();
    let mut furthest: Option<usize> = None;
    let mut covered: std::collections::BTreeSet<usize> = std::collections::BTreeSet::new();
    for link in &links {
        let message = format!("{previous}\n{}\n{}", link.seq, hex_of(&link.line_hash));
        if !auth.verifies("link", message.as_bytes(), &hex_of(&link.running)) {
            return Verdict::Broken { seq: link.seq };
        }
        match by_seq.get(&link.seq) {
            Some((index, hash)) if link.line_hash == **hash => {
                if furthest.is_some_and(|seen| *index <= seen) {
                    return Verdict::OutOfOrder { seq: link.seq };
                }
                furthest = Some(*index);
                covered.insert(*index);
            }
            Some(_) => return Verdict::Edited { seq: link.seq },
            None => absent.push(link.seq),
        }
        previous = hex_of(&link.running);
    }

    if !absent.is_empty() {
        let tail: Vec<u64> = links
            .iter()
            .rev()
            .take(absent.len())
            .map(|link| link.seq)
            .collect();
        let from_the_end = tail.iter().rev().copied().eq(absent.iter().copied());
        if from_the_end {
            return Verdict::Truncated {
                chained,
                logged: chained - absent.len() as u64,
            };
        }
        return Verdict::Missing { seq: absent[0] };
    }

    let first_covered = covered.first().copied().unwrap_or(digests.len());
    let intruding = (first_covered..digests.len())
        .filter(|index| !covered.contains(index))
        .count() as u64;
    if intruding > 0 {
        return Verdict::Extended {
            chained,
            logged: chained + intruding,
        };
    }

    let before = first_covered as u64;
    if before != start {
        return Verdict::Uncounted {
            claimed: start,
            found: before,
        };
    }

    if let Some(source) = auth.imported {
        return Verdict::Accepted { links: chained, head: previous, from: start, source };
    }
    Verdict::Intact {
        links: chained,
        head: previous,
        from: start,
    }
}

struct Chained {
    start: Option<u64>,
    links: Vec<Link>,
}

fn read_chain(path: &Path) -> io::Result<Chained> {
    let header = format!("{HEADER} ");
    let mut start = None;
    let mut out = Vec::new();
    let mut refused: Option<io::Error> = None;

    atomic::scan_lines(path, |at, line| {
        if refused.is_some() {
            return;
        }
        if at == 0 {
            match line.strip_prefix(&header) {
                Some(digits) => match digits.trim().parse::<u64>() {
                    Ok(number) => start = Some(number),
                    Err(_) => {
                        refused = Some(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "the chain header does not carry a number",
                        ));
                    }
                },
                None => {
                    refused = Some(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "the chain does not open with a header",
                    ));
                }
            }
            return;
        }
        match Link::parse(line) {
            Some(link) => out.push(link),
            None => {
                refused = Some(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("line {} of the chain is not a link", at + 1),
                ));
            }
        }
    })?;

    match refused {
        Some(err) => Err(err),
        None => Ok(Chained { start, links: out }),
    }
}

fn log_lines(events_path: &Path) -> u64 {
    atomic::read_lines(events_path)
        .map(|result| result.lines.len() as u64)
        .unwrap_or(0)
}

pub fn judged_as_a_session_log(verdict: Verdict) -> Verdict {
    match verdict {
        Verdict::Intact { from, .. } | Verdict::Accepted { from, .. } if from > 0 => Verdict::StartsLate { from },
        other => other,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn write_paths_refuse_pipes_at_append_receipts() {
        crate::storage::atomic::regular_file_tests::check(b"", |path| {
            let home = path.with_file_name("session");
            std::fs::create_dir_all(&home).unwrap();
            let events = home.join("events.jsonl");
            let line = "{\"seq\":0}";
            std::fs::write(&events, format!("{line}\n")).unwrap();
            let mut chain = locally_written_chain(&events);
            chain.extend(&events, 0, line, Policy::default()).unwrap();
            let receipt = events.with_file_name(super::PENDING_FILE);
            let event = crate::events::Event::new(1, "", "session", "message", serde_json::Map::new());
            let result = crate::storage::atomic::regular_file_tests::relocated(path, &receipt, || chain.hold_append(&events, &event, "next", Policy::default()).map(|held| assert!(held)).map_err(|why| why.to_string()));
            std::fs::remove_dir_all(home).unwrap();
            result
        });
    }


    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-chain-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn locally_written_chain(events: &Path) -> Chain {
        let mut chain = Chain::beside(events);
        if chain.bytes == 0 && chain.auth.is_none() {
            chain.auth = Some(super::super::auth::Auth::create(events, log_lines(events), None).unwrap());
            chain.verified = true;
        }
        chain
    }

    fn written(tag: &str, lines: &[&str]) -> (PathBuf, PathBuf) {
        let dir = scratch(tag);
        let events = dir.join("events.jsonl");
        let mut chain = locally_written_chain(&events);
        for (seq, line) in lines.iter().enumerate() {
            atomic::append_line(&events, line, Policy::default()).unwrap();
            chain
                .extend(&events, seq as u64, line, Policy::default())
                .unwrap();
        }
        let chain_path = events.with_file_name(FILE);
        (events, chain_path)
    }

    #[test]
    fn an_additive_append_receipt_keeps_its_integrity_fields_readable() {
        let mut raw = serde_json::json!({"version": 3, "min_reader": 2, "session_id": "kept", "seq": 4, "line_hash": "h", "head": "c", "log_bytes": 20, "extra": "retained"});
        let pending = PendingAppend::pending_append_of(raw.to_string().as_bytes()).expect("a newer compatible receipt was refused");
        assert_eq!(pending.seq, 4);
        assert_eq!(pending.log_bytes, 20);
        raw["min_reader"] = serde_json::json!(3);
        assert!(PendingAppend::pending_append_of(raw.to_string().as_bytes()).is_none(), "an incompatible receipt was accepted");
        raw.as_object_mut().unwrap().remove("min_reader");
        assert!(PendingAppend::pending_append_of(raw.to_string().as_bytes()).is_none(), "a future receipt without a compatibility promise was accepted");
    }

    #[test]
    fn an_untouched_log_verifies() {
        let (events, _) = written("intact", &["{\"seq\":0}", "{\"seq\":1}", "{\"seq\":2}"]);
        let verdict = verify(&events);
        assert!(verdict.holds(), "{}", verdict.sentence());
        assert!(matches!(
            verdict,
            Verdict::Intact {
                links: 3,
                from: 0,
                ..
            }
        ));
        assert!(verdict.sentence().contains("All 3 events"));
    }

    #[test]
    fn verifying_from_an_index_answers_from_that_index_and_not_from_the_file() {
        let (events, _) = written("from-index", &["{\"seq\":0}", "{\"seq\":1}", "{\"seq\":2}"]);
        let index = LogIndex::of(&events).unwrap();
        assert_eq!(index.digests.len(), 3);

        let body = std::fs::read_to_string(&events).unwrap();
        let shortened: Vec<&str> = body.lines().take(2).collect();
        std::fs::write(&events, format!("{}\n", shortened.join("\n"))).unwrap();

        assert_eq!(
            verify(&events),
            Verdict::Truncated {
                chained: 3,
                logged: 2
            }
        );
        assert!(matches!(
            verify_index(&events, &index),
            Verdict::Intact {
                links: 3,
                from: 0,
                ..
            }
        ));
    }

    #[test]
    fn a_torn_tail_in_the_supplied_index_is_reported_without_touching_the_file() {
        let (events, _) = written("torn-index", &["{\"seq\":0}", "{\"seq\":1}"]);
        let mut index = LogIndex::of(&events).unwrap();
        assert!(!index.torn_tail);
        index.torn_tail = true;

        assert!(verify(&events).holds());
        assert_eq!(verify_index(&events, &index), Verdict::Torn);
    }

    #[test]
    fn a_missing_chain_is_answered_before_the_supplied_index_is_looked_at() {
        let dir = scratch("unchained-index");
        let events = dir.join("events.jsonl");
        atomic::append_line(&events, "{\"seq\":0}", Policy::default()).unwrap();
        let index = LogIndex {
            digests: Vec::new(),
            torn_tail: true,
        };

        assert_eq!(verify_index(&events, &index), Verdict::Unchained);
    }

    #[test]
    fn the_scan_delivers_every_whole_line_and_keeps_a_torn_tail_out_of_them() {
        let dir = scratch("scan-tail");
        let path = dir.join("events.jsonl");
        std::fs::write(&path, "one\ntwo\nthr").unwrap();

        let mut seen: Vec<String> = Vec::new();
        let scan = atomic::scan_lines(&path, |_, line| seen.push(line.to_string())).unwrap();

        assert_eq!(seen, vec!["one".to_string(), "two".to_string()]);
        assert!(scan.torn_tail);
    }

    #[test]
    fn the_scan_answers_exactly_what_the_whole_file_read_answers() {
        let dir = scratch("scan-agrees");
        let bodies: &[&[u8]] = &[
            b"",
            b"\n",
            b"\n\n\n\n",
            b"one\n",
            b"one\ntwo\n",
            b"one\ntwo",
            b"one\n\ntwo\n",
            b"one\n\ntwo",
            b"one\r\ntwo\r\n",
            b"one\r\ntwo\r",
            b"one\rtwo\n",
            b"\xef\xbb\xbfone\n",
            b"one\n\xff\xfe\n",
            b"one\n\xe2\x82",
            b"one\n\x00two\n",
        ];

        for (at, body) in bodies.iter().enumerate() {
            let path = dir.join(format!("body-{at}.jsonl"));
            std::fs::write(&path, body).unwrap();

            let mut seen: Vec<String> = Vec::new();
            let scan = atomic::scan_lines(&path, |_, line| seen.push(line.to_string())).unwrap();
            let whole = atomic::read_lines(&path).unwrap();

            assert_eq!(seen, whole.lines, "lines differ for body {at}");
            assert_eq!(
                scan.torn_tail, whole.torn_tail,
                "torn tail differs for body {at}"
            );
        }
    }

    #[test]
    fn a_log_that_is_not_there_reads_as_empty_and_not_as_a_failure() {
        let dir = scratch("scan-absent");
        let path = dir.join("events.jsonl");

        let mut seen: Vec<String> = Vec::new();
        let scan = atomic::scan_lines(&path, |_, line| seen.push(line.to_string())).unwrap();
        let whole = atomic::read_lines(&path).unwrap();

        assert!(seen.is_empty());
        assert!(whole.lines.is_empty());
        assert!(!scan.torn_tail);
        assert!(!whole.torn_tail);
    }

    #[test]
    fn a_link_renders_to_the_text_it_parses_from() {
        let link = link_for(&anchor(0), 7, "{\"seq\":7}");
        let text = link.render();
        let parsed = Link::parse(&text).expect("the rendered link parses");

        assert_eq!(parsed, link);
        assert_eq!(parsed.render(), text);
        assert_eq!(
            text,
            format!(
                "7 {} {}",
                super::super::log::sha256_hex(b"{\"seq\":7}"),
                hex_of(&link.running)
            )
        );
    }

    #[test]
    fn a_digest_writes_the_same_hex_as_the_hashing_helper() {
        for body in [
            b"".as_slice(),
            b"{\"seq\":0}".as_slice(),
            b"\xff\x00".as_slice(),
        ] {
            assert_eq!(
                hex_of(&super::super::log::sha256(body)),
                super::super::log::sha256_hex(body)
            );
        }
    }

    #[test]
    fn a_line_that_is_not_a_link_is_refused_by_its_number_in_the_file() {
        let dir = scratch("chain-refuses");
        let path = dir.join("events.chain");
        let good = link_for(&anchor(0), 0, "{\"seq\":0}").render();
        std::fs::write(&path, format!("start 0\n{good}\nnot a link\n")).unwrap();

        let Err(err) = read_chain(&path) else {
            panic!("the third line is not a link and the read should say so");
        };
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("line 3"), "{err}");
    }

    #[test]
    fn only_sixty_four_hex_digits_decode_to_a_hash() {
        assert!(hash_of_hex("").is_none());
        assert!(hash_of_hex(&"0".repeat(63)).is_none());
        assert!(hash_of_hex(&"0".repeat(65)).is_none());
        assert!(hash_of_hex(&"z".repeat(64)).is_none());
        assert!(hash_of_hex(&"+a".repeat(32)).is_none());
        assert!(hash_of_hex(&" a".repeat(32)).is_none());
        assert!(hash_of_hex(&"0".repeat(62)).is_none());

        let hex = super::super::log::sha256_hex(b"{\"seq\":0}");
        let want = super::super::log::sha256(b"{\"seq\":0}");
        assert_eq!(hash_of_hex(&hex), Some(want));
        assert_eq!(hash_of_hex(&hex.to_uppercase()), Some(want));
    }

    #[test]
    fn a_repeated_sequence_number_is_reported_even_with_no_chain_to_check_it_against() {
        let dir = scratch("unchained-duplicate");
        let events = dir.join("events.jsonl");
        for line in ["{\"seq\":0}", "{\"seq\":1}", "{\"seq\":1}", "{\"seq\":2}"] {
            atomic::append_line(&events, line, Policy::default()).unwrap();
        }
        assert!(
            !events.with_file_name(FILE).exists(),
            "the fixture grew a chain, so this measures the chained path instead"
        );

        assert_eq!(
            verify(&events),
            Verdict::Duplicated { seq: 1 },
            "a log with two events numbered the same was answered with the sentence \
             for a log nothing can be said about, so the one corruption a chainless \
             log CAN be checked for went unreported"
        );

        let clean = scratch("unchained-clean");
        let plain = clean.join("events.jsonl");
        for line in ["{\"seq\":0}", "{\"seq\":1}"] {
            atomic::append_line(&plain, line, Policy::default()).unwrap();
        }
        assert_eq!(
            verify(&plain),
            Verdict::Unchained,
            "a chainless log with nothing wrong with it was reported as corrupt"
        );

        let index = LogIndex::of(&events).unwrap();
        assert_eq!(
            verify_index(&events, &index),
            Verdict::Duplicated { seq: 1 },
            "the reader that already holds the log does not get the same answer"
        );

        let unreadable = scratch("unchained-unreadable");
        let blocked = unreadable.join("events.jsonl");
        std::fs::create_dir(&blocked).unwrap();
        assert!(
            matches!(verify(&blocked), Verdict::Unreadable { .. }),
            "a log that could not be read at all was answered as one that carries no \
             chain, so the reason it could not be read is lost: {:?}",
            verify(&blocked)
        );
        let _ = std::fs::remove_dir_all(&unreadable);

        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&clean);
    }

    #[test]
    fn a_log_with_no_chain_says_it_cannot_speak_for_it() {
        let dir = scratch("unchained");
        let events = dir.join("events.jsonl");
        atomic::append_line(&events, "{\"seq\":0}", Policy::default()).unwrap();
        let verdict = verify(&events);
        assert_eq!(verdict, Verdict::Unchained);
        assert!(!verdict.holds());
        assert!(verdict.sentence().contains("no chain file"));
    }

    #[test]
    fn an_edited_line_is_reported_with_its_sequence_number() {
        let (events, _) = written("edited", &["{\"seq\":0}", "{\"seq\":1}", "{\"seq\":2}"]);
        let body = std::fs::read_to_string(&events).unwrap();
        let tampered = body.replace("{\"seq\":1}", "{\"seq\":1,\"quiet\":true}");
        std::fs::write(&events, tampered).unwrap();

        let verdict = verify(&events);
        assert_eq!(verdict, Verdict::Edited { seq: 1 });
        assert!(!verdict.holds());
        assert!(
            verdict.sentence().contains("Event 1"),
            "{}",
            verdict.sentence()
        );
        assert!(
            verdict
                .sentence()
                .contains("is not the line that was written")
        );
    }

    #[test]
    fn a_deleted_line_is_reported_rather_than_passing_as_a_shorter_log() {
        let (events, _) = written("deleted", &["{\"seq\":0}", "{\"seq\":1}", "{\"seq\":2}"]);
        let kept: Vec<String> = std::fs::read_to_string(&events)
            .unwrap()
            .lines()
            .filter(|line| !line.contains("\"seq\":1"))
            .map(str::to_string)
            .collect();
        std::fs::write(&events, format!("{}\n", kept.join("\n"))).unwrap();

        let verdict = verify(&events);
        assert!(!verdict.holds(), "a deleted line passed: {verdict:?}");
        assert_eq!(verdict, Verdict::Missing { seq: 1 });
        assert!(
            verdict.sentence().contains("it has been removed"),
            "{}",
            verdict.sentence()
        );
    }

    #[test]
    fn a_truncated_tail_is_reported_with_how_many_are_missing() {
        let (events, _) = written("truncated", &["{\"seq\":0}", "{\"seq\":1}", "{\"seq\":2}"]);
        let body = std::fs::read_to_string(&events).unwrap();
        let head: Vec<&str> = body.lines().take(1).collect();
        std::fs::write(&events, format!("{}\n", head.join("\n"))).unwrap();

        let verdict = verify(&events);
        assert_eq!(
            verdict,
            Verdict::Truncated {
                chained: 3,
                logged: 1
            }
        );
        assert!(
            verdict.sentence().contains("2 events are missing"),
            "{}",
            verdict.sentence()
        );
    }

    #[test]
    fn a_line_appended_without_a_chain_entry_is_reported() {
        let (events, _) = written("extended", &["{\"seq\":0}"]);
        atomic::append_line(&events, "{\"seq\":1}", Policy::default()).unwrap();
        let verdict = verify(&events);
        assert_eq!(
            verdict,
            Verdict::Extended {
                chained: 1,
                logged: 2
            }
        );
        assert!(
            verdict.sentence().contains("has no chain entry"),
            "{}",
            verdict.sentence()
        );
    }

    #[test]
    fn reordering_the_log_is_refused_because_the_order_is_what_replay_reads() {
        let (events, _) = written("reordered", &["{\"seq\":0}", "{\"seq\":1}", "{\"seq\":2}"]);
        std::fs::write(&events, "{\"seq\":2}\n{\"seq\":0}\n{\"seq\":1}\n").unwrap();
        let verdict = verify(&events);
        assert_eq!(verdict, Verdict::OutOfOrder { seq: 2 });
        assert!(
            verdict.sentence().contains("the order has changed"),
            "{}",
            verdict.sentence()
        );
    }

    #[test]
    fn a_log_whose_last_line_is_incomplete_is_refused_rather_than_read_short() {
        let (events, _) = written("torn", &["{\"seq\":0}", "{\"seq\":1}"]);
        let body = std::fs::read_to_string(&events).unwrap();
        std::fs::write(&events, format!("{body}{{\"seq\":2,\"tor")).unwrap();
        let verdict = verify(&events);
        assert_eq!(verdict, Verdict::Torn);
        assert!(verdict.sentence().contains("incomplete"));
    }

    #[test]
    fn a_line_appended_without_a_closing_newline_is_not_invisible_to_the_chain() {
        let (events, _) = written("no-newline", &["{\"seq\":0}"]);
        assert!(verify(&events).holds());
        let body = std::fs::read_to_string(&events).unwrap();
        std::fs::write(
            &events,
            format!("{body}{{\"seq\":1,\"type\":\"perm_grant\"}}"),
        )
        .unwrap();
        assert!(
            !verify(&events).holds(),
            "an event appended without a trailing newline was certified as absent"
        );
    }

    #[test]
    fn a_chain_whose_last_line_is_incomplete_is_healed_before_the_next_event() {
        let (events, chain) = written("torn-chain", &["{\"seq\":0}", "{\"seq\":1}"]);
        let body = std::fs::read_to_string(&chain).unwrap();
        std::fs::write(&chain, format!("{body}2 abc")).unwrap();

        let mut reopened = Chain::beside(&events);
        atomic::append_line(&events, "{\"seq\":2}", Policy::default()).unwrap();
        reopened
            .extend(&events, 2, "{\"seq\":2}", Policy::default())
            .expect("a torn chain line blocked the next event");
        assert!(verify(&events).holds(), "{}", verify(&events).sentence());
    }

    #[test]
    fn a_chain_repaired_during_a_session_accepts_events_again() {
        let (events, chain) = written("repaired", &["{\"seq\":0}"]);
        let good = std::fs::read_to_string(&chain).unwrap();
        std::fs::write(&chain, good.replace("start 0", "start 0\ncorrupted")).unwrap();

        let mut reopened = Chain::beside(&events);
        assert!(
            reopened
                .extend(&events, 1, "{\"seq\":1}", Policy::default())
                .is_err()
        );

        std::fs::write(&chain, &good).unwrap();
        atomic::append_line(&events, "{\"seq\":1}", Policy::default()).unwrap();
        reopened
            .extend(&events, 1, "{\"seq\":1}", Policy::default())
            .expect("a repaired chain still refused");
        assert!(verify(&events).holds());
    }

    #[test]
    fn a_same_length_edit_to_the_chain_is_noticed_before_the_next_event() {
        let (events, chain) = written("same-length", &["{\"seq\":0}"]);
        let mut held = Chain::beside(&events);
        let text = std::fs::read_to_string(&chain).unwrap();
        std::fs::write(&chain, text.replacen("start 0", "start 9", 1)).unwrap();

        atomic::append_line(&events, "{\"seq\":1}", Policy::default()).unwrap();
        assert!(held.extend(&events, 1, "{\"seq\":1}", Policy::default()).is_err(), "an edited authentication boundary accepted an append");
        assert_eq!(
            held.start(),
            9,
            "the chain kept a head from before the file changed underneath it"
        );
    }

    #[test]
    fn a_chain_entry_missed_mid_session_does_not_accuse_every_later_event() {
        let dir = scratch("half-write");
        let events = dir.join("events.jsonl");
        let mut chain = locally_written_chain(&events);
        for (seq, line) in [(0, "{\"seq\":0}"), (1, "{\"seq\":1}")] {
            atomic::append_line(&events, line, Policy::default()).unwrap();
            chain.extend(&events, seq, line, Policy::default()).unwrap();
        }
        atomic::append_line(&events, "{\"seq\":2}", Policy::default()).unwrap();
        for (seq, line) in [(3, "{\"seq\":3}"), (4, "{\"seq\":4}")] {
            atomic::append_line(&events, line, Policy::default()).unwrap();
            chain.extend(&events, seq, line, Policy::default()).unwrap();
        }

        let verdict = verify(&events);
        assert_eq!(
            verdict,
            Verdict::Extended {
                chained: 4,
                logged: 5
            },
            "a skipped chain entry was reported as tampering: {}",
            verdict.sentence()
        );
    }

    #[test]
    fn a_chain_file_that_cannot_be_read_refuses_the_next_event() {
        let (events, chain) = written("unreadable-extend", &["{\"seq\":0}"]);
        let text = std::fs::read_to_string(&chain).unwrap();
        std::fs::write(&chain, text.replace("start 0", "start 0\ncorrupted")).unwrap();

        let mut reopened = Chain::beside(&events);
        let refused = reopened
            .extend(&events, 1, "{\"seq\":1}", Policy::default())
            .expect_err("a corrupt chain accepted another link");
        assert_eq!(refused.kind(), std::io::ErrorKind::InvalidData);
        assert!(
            refused.to_string().contains("can never be verified"),
            "{refused}"
        );
        let after = std::fs::read_to_string(&chain).unwrap();
        assert_eq!(
            after.matches("start ").count(),
            1,
            "a second header was appended to a corrupt chain: {after}"
        );
    }

    #[test]
    fn a_sequence_number_is_read_out_of_a_written_line() {
        assert_eq!(seq_of("{\"seq\":0}"), Some(0));
        assert_eq!(seq_of("{\"type\":\"user_msg\",\"seq\": 42 }"), Some(42));
        assert_eq!(seq_of("{\"sequence\":1}"), None);
        assert_eq!(seq_of("{}"), None);
        assert_eq!(seq_of("{\"seq\":\"nine\"}"), None);
        assert_eq!(seq_of("{\"seq\":-1}"), None);
        assert_eq!(seq_of("not json"), None);
    }

    #[test]
    fn a_payload_naming_a_sequence_does_not_shadow_the_event_it_belongs_to() {
        assert_eq!(
            seq_of("{\"payload\":{\"content\":\"seq\":7},\"seq\":3}"),
            None,
            "an unparseable line must not be guessed at"
        );
        assert_eq!(
            seq_of("{\"payload\":{\"seq\":7},\"seq\":3}"),
            Some(3),
            "a payload field shadowed the event's own sequence number"
        );
        assert_eq!(
            seq_of("{\"payload\":{\"text\":\"\\\"seq\\\":7\"},\"seq\":3}"),
            Some(3),
            "text quoting the field name shadowed the event's own sequence number"
        );
    }

    #[test]
    fn a_log_carrying_one_sequence_number_twice_is_refused() {
        let (events, _) = written("duplicate", &["{\"seq\":0}", "{\"seq\":1}"]);
        std::fs::write(&events, "{\"seq\":0}\n{\"seq\":1}\n{\"seq\":1}\n").unwrap();
        let verdict = verify(&events);
        assert_eq!(verdict, Verdict::Duplicated { seq: 1 });
        assert!(verdict.sentence().contains("more than once"));
    }

    #[test]
    fn a_log_line_with_no_sequence_number_is_refused_by_its_position() {
        let (events, _) = written("malformed", &["{\"seq\":0}"]);
        std::fs::write(&events, "{\"seq\":0}\nnot an event\n").unwrap();
        let verdict = verify(&events);
        assert_eq!(verdict, Verdict::Malformed { at: 2 });
        assert!(verdict.sentence().contains("Line 2"));
    }

    #[test]
    fn an_event_the_chain_never_saw_is_reported_wherever_it_sits() {
        for (tag, log) in [
            (
                "in the middle",
                "{\"seq\":0}\n{\"seq\":1}\n{\"seq\":7}\n{\"seq\":2}\n",
            ),
            (
                "at the end",
                "{\"seq\":0}\n{\"seq\":1}\n{\"seq\":2}\n{\"seq\":7}\n",
            ),
        ] {
            let (events, _) = written(tag, &["{\"seq\":0}", "{\"seq\":1}", "{\"seq\":2}"]);
            std::fs::write(&events, log).unwrap();
            let verdict = verify(&events);
            assert_eq!(
                verdict,
                Verdict::Extended {
                    chained: 3,
                    logged: 4
                },
                "an event the chain never saw {tag} was accepted"
            );
        }
    }

    #[test]
    fn an_event_forged_into_the_covered_region_of_a_late_joined_chain_is_refused() {
        let dir = scratch("late-forge");
        let events = dir.join("events.jsonl");
        for line in ["{\"seq\":0}", "{\"seq\":1}"] {
            atomic::append_line(&events, line, Policy::default()).unwrap();
        }
        let mut chain = locally_written_chain(&events);
        for (seq, line) in [(2, "{\"seq\":2}"), (3, "{\"seq\":3}"), (4, "{\"seq\":4}")] {
            atomic::append_line(&events, line, Policy::default()).unwrap();
            chain.extend(&events, seq, line, Policy::default()).unwrap();
        }
        assert!(verify(&events).holds());

        std::fs::write(
            &events,
            "{\"seq\":0}\n{\"seq\":2}\n{\"seq\":1,\"forged\":true}\n\
             {\"seq\":3}\n{\"seq\":4}\n",
        )
        .unwrap();
        let verdict = verify(&events);
        assert!(
            !verdict.holds(),
            "an event forged between two chained events passed: {}",
            verdict.sentence()
        );
        assert_eq!(
            verdict,
            Verdict::Extended {
                chained: 3,
                logged: 4
            }
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn moving_an_uncovered_event_after_the_covered_ones_is_refused() {
        let dir = scratch("late-move");
        let events = dir.join("events.jsonl");
        for line in ["{\"seq\":0}", "{\"seq\":1}"] {
            atomic::append_line(&events, line, Policy::default()).unwrap();
        }
        let mut chain = locally_written_chain(&events);
        for (seq, line) in [(2, "{\"seq\":2}"), (3, "{\"seq\":3}")] {
            atomic::append_line(&events, line, Policy::default()).unwrap();
            chain.extend(&events, seq, line, Policy::default()).unwrap();
        }

        std::fs::write(
            &events,
            "{\"seq\":0}\n{\"seq\":2}\n{\"seq\":3}\n{\"seq\":1}\n",
        )
        .unwrap();
        assert!(
            !verify(&events).holds(),
            "an uncovered event moved into the covered region passed: {}",
            verify(&events).sentence()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deleting_an_event_the_chain_never_covered_is_refused_by_the_count_it_recorded() {
        let dir = scratch("uncovered-delete");
        let events = dir.join("events.jsonl");
        for line in ["{\"seq\":0}", "{\"seq\":1}"] {
            atomic::append_line(&events, line, Policy::default()).unwrap();
        }
        let mut chain = locally_written_chain(&events);
        for (seq, line) in [(2, "{\"seq\":2}"), (3, "{\"seq\":3}")] {
            atomic::append_line(&events, line, Policy::default()).unwrap();
            chain.extend(&events, seq, line, Policy::default()).unwrap();
        }
        assert!(verify(&events).holds());

        std::fs::write(&events, "{\"seq\":0}\n{\"seq\":2}\n{\"seq\":3}\n").unwrap();
        let verdict = verify(&events);
        assert_eq!(
            verdict,
            Verdict::Uncounted {
                claimed: 2,
                found: 1
            },
            "the count the chain recorded did not hold the log to it"
        );
        assert!(
            verdict.sentence().contains("2 events"),
            "{}",
            verdict.sentence()
        );

        std::fs::write(
            &events,
            "{\"seq\":0}\n{\"seq\":2}\n{\"seq\":3}\n{\"seq\":9}\n",
        )
        .unwrap();
        let after = verify(&events);
        assert!(
            !after.holds(),
            "an appended event paid for by an uncovered deletion passed: {}",
            after.sentence()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_edited_chain_file_breaks_the_running_hash() {
        let (events, chain) = written("broken", &["{\"seq\":0}", "{\"seq\":1}"]);
        let text = std::fs::read_to_string(&chain).unwrap();
        let header = text.lines().next().expect("a header").to_string();
        let mut links: Vec<Link> = text.lines().filter_map(Link::parse).collect();
        links[1].running = [0xaa; 32];
        let mut body = vec![header];
        body.extend(links.iter().map(Link::render));
        std::fs::write(&chain, format!("{}\n", body.join("\n"))).unwrap();

        let verdict = verify(&events);
        assert_eq!(verdict, Verdict::Broken { seq: 1 });
        assert!(verdict.sentence().contains("does not follow"));
    }

    #[test]
    fn rewriting_the_log_and_the_chain_together_is_not_detected() {
        let (events, chain) = written("rewritten", &["{\"seq\":0}", "{\"seq\":1}"]);
        assert!(verify(&events).holds());

        let _ = std::fs::remove_file(&chain);
        let _ = std::fs::remove_file(&events);
        std::fs::remove_file(events.with_file_name(super::super::auth::FILE)).unwrap();
        let mut rebuilt = locally_written_chain(&events);
        for (seq, line) in ["{\"seq\":0}", "{\"seq\":1,\"quiet\":true}"]
            .iter()
            .enumerate()
        {
            atomic::append_line(&events, line, Policy::default()).unwrap();
            rebuilt
                .extend(&events, seq as u64, line, Policy::default())
                .unwrap();
        }

        assert!(
            verify(&events).holds(),
            "the chain claims to detect a rewrite by whoever owns the machine, and it cannot"
        );
        assert!(
            std::fs::read_to_string(&events).unwrap().contains("quiet"),
            "the rewrite did not take, so this measures nothing"
        );
    }

    #[test]
    fn a_chain_file_that_is_not_links_is_reported_as_unreadable() {
        let (events, chain) = written("garbage", &["{\"seq\":0}"]);
        std::fs::write(&chain, "not a link at all\n").unwrap();
        let verdict = verify(&events);
        assert!(matches!(verdict, Verdict::Unreadable { .. }), "{verdict:?}");
        assert!(verdict.sentence().contains("cannot be read"));
    }

    #[test]
    fn a_reopened_chain_continues_from_the_head_it_left() {
        let (events, _) = written("reopen", &["{\"seq\":0}", "{\"seq\":1}"]);
        let first = Chain::beside(&events);
        let head = first.head().to_string();
        drop(first);

        let mut again = Chain::beside(&events);
        assert_eq!(again.head(), head);
        atomic::append_line(&events, "{\"seq\":2}", Policy::default()).unwrap();
        again
            .extend(&events, 2, "{\"seq\":2}", Policy::default())
            .unwrap();
        assert!(verify(&events).holds());
    }

    #[test]
    fn the_fingerprint_is_short_enough_to_paste_and_comes_from_the_head() {
        let (events, _) = written("fingerprint", &["{\"seq\":0}"]);
        let chain = Chain::beside(&events);
        assert_eq!(chain.fingerprint().len(), 16);
        assert!(chain.head().starts_with(&chain.fingerprint()));
    }

    #[test]
    fn moving_the_header_forges_no_events_because_the_chain_is_anchored_to_it() {
        let (events, chain) = written("anchored", &["{\"seq\":0}", "{\"seq\":1}"]);
        assert!(verify(&events).holds());

        let text = std::fs::read_to_string(&chain).unwrap();
        let links: Vec<&str> = text.lines().skip(1).collect();
        std::fs::write(&chain, format!("start 2\n{}\n", links.join("\n"))).unwrap();
        std::fs::write(
            &events,
            "{\"seq\":90,\"forged\":true}\n{\"seq\":91,\"forged\":true}\n\
             {\"seq\":0}\n{\"seq\":1}\n",
        )
        .unwrap();

        let verdict = verify(&events);
        assert!(
            !verdict.holds(),
            "prepending forged events and moving the header passed: {}",
            verdict.sentence()
        );
        assert_eq!(verdict, Verdict::Broken { seq: 0 });
    }

    #[test]
    fn two_chains_starting_at_different_points_do_not_share_a_fingerprint() {
        let first = scratch("anchor-a");
        let second = scratch("anchor-b");
        let mut heads = Vec::new();
        for (dir, ahead) in [(&first, 0), (&second, 5)] {
            let events = dir.join("events.jsonl");
            for n in 0..ahead {
                atomic::append_line(&events, &format!("{{\"seq\":{n}}}"), Policy::default())
                    .unwrap();
            }
            let mut chain = locally_written_chain(&events);
            for line in ["{\"seq\":90}", "{\"seq\":91}"] {
                atomic::append_line(&events, line, Policy::default()).unwrap();
                chain.extend(&events, 90, line, Policy::default()).unwrap();
            }
            heads.push(chain.head().to_string());
        }
        assert_ne!(
            heads[0], heads[1],
            "the running hash does not bind where the chain starts"
        );
        let _ = std::fs::remove_dir_all(&first);
        let _ = std::fs::remove_dir_all(&second);
    }

    #[test]
    fn a_second_writer_that_reopened_the_chain_does_not_break_it() {
        let (events, _) = written("concurrent", &["{\"seq\":0}"]);
        let mut first = Chain::beside(&events);
        let mut second = Chain::beside(&events);

        atomic::append_line(&events, "{\"seq\":1}", Policy::default()).unwrap();
        first
            .extend(&events, 1, "{\"seq\":1}", Policy::default())
            .unwrap();
        atomic::append_line(&events, "{\"seq\":2}", Policy::default()).unwrap();
        second
            .extend(&events, 2, "{\"seq\":2}", Policy::default())
            .unwrap();

        let verdict = verify(&events);
        assert!(
            verdict.holds(),
            "a second writer that reloaded the head broke the chain: {}",
            verdict.sentence()
        );
    }

    #[test]
    fn the_header_and_the_first_link_land_in_one_write() {
        let dir = scratch("one-write");
        let path = dir.join("pair.txt");
        atomic::append_lines(&path, &["first", "second"], Policy::default()).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "first\nsecond\n",
            "the two lines did not arrive together"
        );

        let events = dir.join("events.jsonl");
        let mut chain = locally_written_chain(&events);
        atomic::append_line(&events, "{\"seq\":0}", Policy::default()).unwrap();
        chain
            .extend(&events, 0, "{\"seq\":0}", Policy::default())
            .unwrap();
        let written = std::fs::read_to_string(events.with_file_name(FILE)).unwrap();
        assert_eq!(written.lines().count(), 2, "{written}");
        assert_eq!(written.lines().next(), Some("start 0"));
        assert!(verify(&events).holds());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stranded_header_can_never_become_coverage_by_appending_to_it() {
        let dir = scratch("stranded");
        let events = dir.join("events.jsonl");
        for line in ["{\"seq\":0}", "{\"seq\":1}", "{\"seq\":2}", "{\"seq\":3}"] {
            atomic::append_line(&events, line, Policy::default()).unwrap();
        }
        std::fs::write(events.with_file_name(FILE), "start 2\n").unwrap();

        let mut chain = locally_written_chain(&events);
        atomic::append_line(&events, "{\"seq\":4}", Policy::default()).unwrap();
        chain
            .extend(&events, 4, "{\"seq\":4}", Policy::default())
            .expect_err("an unauthenticated stranded header accepted an append");

        let verdict = verify(&events);
        assert!(
            !verdict.holds(),
            "a header claiming coverage it had no link for was taken at its word: {}",
            verdict.sentence()
        );
        assert_eq!(
            verdict,
            Verdict::CoversNothing
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_chain_whose_last_link_is_incomplete_verifies_the_links_before_it() {
        let (events, chain) = written("torn-verify", &["{\"seq\":0}", "{\"seq\":1}"]);
        let body = std::fs::read_to_string(&chain).unwrap();
        std::fs::write(&chain, format!("{body}2 abc")).unwrap();

        let verdict = verify(&events);
        assert_eq!(
            verdict,
            Verdict::Intact {
                links: 2,
                head: verdict_head(&verdict),
                from: 0
            },
            "a torn last link made the whole chain unreadable: {}",
            verdict.sentence()
        );
    }

    fn verdict_head(verdict: &Verdict) -> String {
        match verdict {
            Verdict::Intact { head, .. } => head.clone(),
            other => panic!("{other:?} carries no head"),
        }
    }

    #[test]
    fn a_header_left_without_a_link_is_never_taken_as_coverage() {
        let dir = scratch("orphan-header");
        let events = dir.join("events.jsonl");
        for line in ["{\"seq\":0}", "{\"seq\":1}", "{\"seq\":2}", "{\"seq\":3}"] {
            atomic::append_line(&events, line, Policy::default()).unwrap();
        }
        std::fs::write(events.with_file_name(FILE), "start 3\n").unwrap();
        assert_eq!(verify(&events), Verdict::CoversNothing);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_link_round_trips_through_its_written_form() {
        let link = link_for(GENESIS, 7, "{\"seq\":7}");
        let parsed = Link::parse(&link.render()).expect("a link parses back");
        assert_eq!(parsed, link);
        assert_eq!(parsed.seq, 7);
        assert!(Link::parse("7 short short").is_none());
        assert!(Link::parse("not-a-number a a").is_none());
        assert!(Link::parse(&format!("{} extra", link.render())).is_none());
    }

    #[test]
    fn a_session_chain_that_starts_late_does_not_hold() {
        for (tag, first, at_the_join, expected_late) in [
            ("late-claimed", "{\"seq\":0,\"payload\":{\"chained\":true}}", "{\"seq\":2}", true),
            ("late-unclaimed", "{\"seq\":0,\"payload\":{}}", "{\"seq\":2}", true),
            ("late-said-to-join", "{\"seq\":0,\"payload\":{}}", "{\"seq\":2,\"type\":\"chain_joined\",\"payload\":{\"from\":2}}", true),
            ("from-the-start", "{\"seq\":0,\"payload\":{}}", "{\"seq\":2}", false),
        ] {
            let dir = scratch(tag);
            let events = dir.join("events.jsonl");
            let starts_at = if expected_late { 2 } else { 0 };
            let mut chain = None;
            for (seq, line) in [(0, first), (1, "{\"seq\":1}"), (2, at_the_join), (3, "{\"seq\":3}")] {
                if seq == starts_at {
                    chain = Some(locally_written_chain(&events));
                }
                atomic::append_line(&events, line, Policy::default()).unwrap();
                if let Some(chain) = chain.as_mut() {
                    chain.extend(&events, seq, line, Policy::default()).unwrap();
                }
            }
            let verdict = judged_as_a_session_log(verify(&events));
            match expected_late {
                true => assert_eq!(
                    verdict,
                    Verdict::StartsLate { from: 2 },
                    "{tag}: a chain that starts at 2 with no record of joining late there verified: {}",
                    verdict.sentence()
                ),
                false => assert!(verdict.holds(), "{tag}: the control: a chain from the first event does not verify: {}", verdict.sentence()),
            }
        }
    }

    #[test]
    fn a_chain_started_beside_a_log_already_written_covers_only_what_it_saw() {
        let dir = scratch("late-start");
        let events = dir.join("events.jsonl");
        for line in ["{\"seq\":0}", "{\"seq\":1}"] {
            atomic::append_line(&events, line, Policy::default()).unwrap();
        }

        let mut chain = locally_written_chain(&events);
        assert_eq!(
            chain.start(),
            2,
            "the chain did not notice the log it joined"
        );
        for (seq, line) in [(2, "{\"seq\":2}"), (3, "{\"seq\":3}")] {
            atomic::append_line(&events, line, Policy::default()).unwrap();
            chain.extend(&events, seq, line, Policy::default()).unwrap();
        }

        let verdict = verify(&events);
        assert!(
            verdict.holds(),
            "a log the chain joined late was called tampered with: {}",
            verdict.sentence()
        );
        assert!(matches!(
            verdict,
            Verdict::Intact {
                from: 2,
                links: 2,
                ..
            }
        ));
        assert!(
            verdict.sentence().contains("the last 2 events in this log"),
            "{}",
            verdict.sentence()
        );
        assert!(
            verdict
                .sentence()
                .contains("nothing can be said about them"),
            "{}",
            verdict.sentence()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_chain_that_joined_late_still_catches_an_edit_to_what_it_covers() {
        let dir = scratch("late-edit");
        let events = dir.join("events.jsonl");
        atomic::append_line(&events, "{\"seq\":0}", Policy::default()).unwrap();
        let mut chain = locally_written_chain(&events);
        atomic::append_line(&events, "{\"seq\":1}", Policy::default()).unwrap();
        chain
            .extend(&events, 1, "{\"seq\":1}", Policy::default())
            .unwrap();

        std::fs::write(&events, "{\"seq\":0}\n{\"seq\":1,\"quiet\":true}\n").unwrap();
        assert_eq!(verify(&events), Verdict::Edited { seq: 1 });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_chain_started_mid_session_counts_the_lines_that_preceded_it_not_the_one_it_is_writing() {
        let dir = scratch("mid-session");
        let events = dir.join("events.jsonl");
        for line in ["{\"seq\":0}", "{\"seq\":1}", "{\"seq\":2}"] {
            atomic::append_line(&events, line, Policy::default()).unwrap();
        }

        let mut chain = locally_written_chain(&events);
        atomic::append_line(&events, "{\"seq\":3}", Policy::default()).unwrap();
        chain
            .extend(&events, 3, "{\"seq\":3}", Policy::default())
            .unwrap();

        assert_eq!(
            chain.start(),
            3,
            "the chain counted the line it was about to cover as one it had missed"
        );
        let verdict = verify(&events);
        assert!(
            verdict.holds(),
            "a chain that started mid-session called its own log tampered: {}",
            verdict.sentence()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_chain_file_left_empty_gains_its_header_on_the_next_event() {
        let dir = scratch("empty-chain");
        let events = dir.join("events.jsonl");
        for line in ["{\"seq\":0}", "{\"seq\":1}"] {
            atomic::append_line(&events, line, Policy::default()).unwrap();
        }
        let chain_path = events.with_file_name(FILE);
        std::fs::write(&chain_path, "").unwrap();

        let mut chain = locally_written_chain(&events);
        assert_eq!(
            chain.start(),
            2,
            "an empty chain file was read as covering the whole log"
        );
        atomic::append_line(&events, "{\"seq\":2}", Policy::default()).unwrap();
        chain
            .extend(&events, 2, "{\"seq\":2}", Policy::default())
            .unwrap();

        let written = std::fs::read_to_string(&chain_path).unwrap();
        assert_eq!(written.lines().next(), Some("start 2"), "{written}");
        assert!(verify(&events).holds(), "{}", verify(&events).sentence());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_chain_covering_no_events_never_reports_a_log_as_intact() {
        let (events, chain) = written("covers-nothing", &["{\"seq\":0}", "{\"seq\":1}"]);
        assert!(verify(&events).holds());

        std::fs::write(&events, "{\"seq\":0}\n{\"seq\":1,\"quiet\":true}\n").unwrap();
        std::fs::write(&chain, "start 2\n").unwrap();

        let verdict = verify(&events);
        assert!(
            !verdict.holds(),
            "blanking the chain to its header passed a tampered log: {}",
            verdict.sentence()
        );
        assert_eq!(verdict, Verdict::CoversNothing);
        assert!(verdict.sentence().contains("covers no events"));
    }

    #[test]
    fn a_chain_file_with_no_header_is_unreadable_rather_than_read_from_zero() {
        let (events, chain) = written("headerless", &["{\"seq\":0}"]);
        let text = std::fs::read_to_string(&chain).unwrap();
        let without: Vec<&str> = text.lines().skip(1).collect();
        std::fs::write(&chain, format!("{}\n", without.join("\n"))).unwrap();
        assert!(matches!(verify(&events), Verdict::Unreadable { .. }));
    }

    #[test]
    fn two_logs_with_the_same_lines_in_a_different_order_do_not_share_a_head() {
        let (first, _) = written("order-a", &["{\"seq\":0}", "{\"seq\":1}"]);
        let (second, _) = written("order-b", &["{\"seq\":1}", "{\"seq\":0}"]);
        assert_ne!(
            Chain::beside(&first).head(),
            Chain::beside(&second).head(),
            "the chain does not bind the order of the log"
        );
    }
}

#[cfg(test)]
mod census_regular_file_gate {
    use super::*;

    #[test]
    fn tail_checks_finish_on_a_fifo() {
        crate::storage::atomic::regular_file_tests::check_outcome(b"torn", |path, fifo| {
            assert_eq!(ends_whole(path), fifo);
        });
    }
}
