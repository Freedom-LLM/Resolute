use std::io::Read;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::server::ClientTrust;
use crate::storage::perms::{Class, Policy};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub id: String,
    pub hash: String,
    pub created: u64,
    pub trust: ClientTrust,
    pub tools: Vec<String>,
    pub projects: Vec<String>,
    pub network_address: Option<std::net::IpAddr>,
    pub device_key: Option<String>,
    pub conflict_sources: Vec<String>,
}

impl Token {
    fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "hash": self.hash,
            "created": self.created,
            "trust": self.trust.as_str(),
            "tools": self.tools,
            "projects": self.projects,
            "network_address": self.network_address,
            "device_key": self.device_key,
            "conflict_sources": self.conflict_sources,
        })
    }

    fn from_json(value: &Value) -> Option<Token> {
        let object = value.as_object()?;
        Some(Token {
            id: object.get("id")?.as_str()?.to_string(),
            hash: object.get("hash")?.as_str()?.to_string(),
            created: object.get("created").and_then(Value::as_u64).unwrap_or(0),
            trust: ClientTrust::parse(object.get("trust")?.as_str()?)?,
            tools: object
                .get("tools")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default(),
            network_address: match object.get("network_address") {
                None | Some(Value::Null) => None,
                Some(value) => Some(value.as_str()?.parse().ok()?),
            },
            device_key: match object.get("device_key") {
                None | Some(Value::Null) => None,
                Some(value) => Some(device_public_key(value.as_str()?).ok()?),
            },
            conflict_sources: match object.get("conflict_sources") {
                None => Vec::new(),
                Some(value) => {
                    let sources = value.as_array()?;
                    if sources.len() > 8 { return None; }
                    sources.iter().map(|value| value.as_str().filter(|source| source.len() <= 128).map(str::to_string)).collect::<Option<Vec<_>>>()?
                },
            },
            projects: object.get("projects").and_then(Value::as_array).map(|paths| {
                paths.iter().filter_map(Value::as_str).map(str::to_string).collect()
            }).unwrap_or_default(),
        })
    }
}

#[derive(Clone, Debug, Default)]
pub struct Store {
    path: PathBuf,
    tokens: Vec<Token>,
    unreadable: Option<String>,
}

pub const STORE_FILE: &str = "mcp/tokens.json";

pub fn store_path(layout: &crate::storage::Layout) -> PathBuf {
    layout.root().join(STORE_FILE)
}

pub fn random_hex_32() -> Result<String, String> {
    let mut bytes = [0u8; super::streaming::TOKEN_BYTES];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .map_err(|e| format!("cannot read /dev/urandom for a token: {e}"))?;
    Ok(hex(&bytes))
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl Store {
    pub fn load(path: impl Into<PathBuf>) -> Store {
        let path = path.into();
        let (tokens, unreadable) = match read_tokens(&path) {
            Ok(tokens) => (tokens, None),
            Err((tokens, why)) => (tokens, Some(why)),
        };
        Store { path, tokens, unreadable }
    }

    pub fn why_unreadable(&self) -> Option<&str> {
        self.unreadable.as_deref()
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn tokens(&self) -> &[Token] {
        &self.tokens
    }

    pub fn is_empty(&self) -> bool {
        self.tokens.is_empty()
    }

    fn save(&self, _policy: Policy) -> Result<(), String> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        let body = json!({
            "version": 1,
            "tokens": self.tokens.iter().map(Token::to_json).collect::<Vec<_>>(),
        });
        let text = serde_json::to_string_pretty(&body).unwrap_or_default();
        crate::storage::atomic::write_replace(&self.path, text.as_bytes(), Policy::default(), Class::Data)
            .map_err(|e| format!("{}: {e}", self.path.display()))
    }

    fn change<T>(
        &mut self,
        policy: Policy,
        work: impl FnOnce(&mut Vec<Token>) -> Result<T, String>,
    ) -> Result<T, String> {
        let guard = crate::storage::lock::exclusive(&self.path);
        if !guard.was_taken() {
            return Err(format!(
                "{} could not be locked for writing ({}), so this change is not safe \
                 to make: another writer could overwrite it. Make its directory \
                 writable by your account and run this again.",
                self.path.display(),
                std::io::Error::from(guard.refused_kind())
            ));
        }
        let fresh = Store::load(&self.path);
        if let Some(why) = fresh.unreadable {
            return Err(format!(
                "{why}, so nothing was changed: writing now would replace every token in it \
                 with only what this change holds. Restore {} from a backup, or move it aside \
                 and issue the tokens again.",
                self.path.display()
            ));
        }
        self.tokens = fresh.tokens;
        let held = self.tokens.clone();
        match work(&mut self.tokens).and_then(|out| self.save(policy).map(|()| out)) {
            Ok(out) => Ok(out),
            Err(err) => {
                self.tokens = held;
                Err(err)
            }
        }
    }

    fn minted(trust: ClientTrust, tools: Vec<String>, projects: Vec<String>) -> Result<(Token, String), String> {
        let plaintext = random_hex_32()?;
        let token = Token {
            id: format!(
                "tok_{}",
                &crate::events::log::sha256_hex(plaintext.as_bytes())[..8]
            ),
            hash: crate::events::log::sha256_hex(plaintext.as_bytes()),
            created: now(),
            trust,
            tools,
            projects,
            network_address: None,
            device_key: None,
            conflict_sources: Vec::new(),
        };
        Ok((token, plaintext))
    }

    pub fn generate(
        &mut self,
        trust: ClientTrust,
        tools: Vec<String>,
        projects: Vec<String>,
        policy: Policy,
    ) -> Result<(Token, String), String> {
        self.change(policy, |tokens| {
            let (token, plaintext) = Store::minted(trust, tools, projects)?;
            tokens.push(token.clone());
            Ok((token, plaintext))
        })
    }

    pub fn rotate(&mut self, id: &str, policy: Policy) -> Result<(Token, String), String> {
        self.change(policy, |tokens| {
            let old = tokens
                .iter()
                .find(|t| t.id == id)
                .cloned()
                .ok_or_else(|| {
                    format!("No token with id `{id}`. Run `resolute mcp server token list`.")
                })?;
            tokens.retain(|t| t.id != id);
            let (mut token, plaintext) = Store::minted(old.trust, old.tools.clone(), old.projects.clone())?;
            token.network_address = old.network_address;
            token.device_key = old.device_key.clone();
            tokens.push(token.clone());
            Ok((token, plaintext))
        })
    }

    pub fn revoke(&mut self, id: &str, policy: Policy) -> Result<(), String> {
        self.change(policy, |tokens| {
            let before = tokens.len();
            tokens.retain(|t| t.id != id);
            if tokens.len() == before {
                return Err(format!(
                    "No token with id `{id}`. Run `resolute mcp server token list`."
                ));
            }
            Ok(())
        })
    }

    pub fn verify(&self, presented: &str) -> Option<&Token> {
        let hash = crate::events::log::sha256_hex(presented.trim().as_bytes());
        self.tokens.iter().find(|t| t.hash == hash)
    }

    fn identity_change(&mut self, id: &str, change: impl FnOnce(&mut Token) -> Result<(), String>) -> Result<(), String> {
        self.change(Policy::default(), |tokens| {
            let token = tokens.iter_mut().find(|token| token.id == id).ok_or_else(|| format!("This MCP token is no longer issued. The owner must issue a replacement and install it on the device. {}", super::admission::MANUAL))?;
            change(token)
        })
    }

    pub(crate) fn bind_first_address(&mut self, id: &str, address: std::net::IpAddr) -> Result<(), String> {
        self.identity_change(id, |token| {
            if token.network_address.is_some_and(|approved| approved != address) {
                return Err(format!("This token was used from a new address. It is held until the owner approves the intended address or revokes the token. {}", super::admission::MANUAL));
            }
            token.network_address = Some(address);
            Ok(())
        })
    }

    pub(crate) fn record_conflict(&mut self, id: &str, sources: &[String]) -> Result<(), String> {
        let remember = |token: &mut Token| {
            for source in sources {
                token.conflict_sources.retain(|previous| previous != source);
                token.conflict_sources.push(source.clone());
                if token.conflict_sources.len() > 8 { token.conflict_sources.remove(0); }
            }
        };
        let saved = self.identity_change(id, |token| { remember(token); Ok(()) });
        if saved.is_err() && let Some(token) = self.tokens.iter_mut().find(|token| token.id == id) { remember(token); }
        saved
    }

    pub(crate) fn approve_address(&mut self, id: &str, address: std::net::IpAddr) -> Result<(), String> {
        self.identity_change(id, |token| { token.network_address = Some(address); Ok(()) })
    }

    pub(crate) fn pair_key(&mut self, id: &str, public_key: Option<&str>) -> Result<(), String> {
        let public_key = public_key.map(device_public_key).transpose()?;
        self.identity_change(id, |token| { token.device_key = public_key; Ok(()) })
    }

    pub fn ids(&self) -> Vec<String> {
        self.tokens.iter().map(|t| t.id.clone()).collect()
    }
}

fn device_public_key(raw: &str) -> Result<String, String> {
    let key = (raw.len() == 64).then(|| (0..64).step_by(2).map(|at| u8::from_str_radix(raw.get(at..at + 2)?, 16).ok()).collect::<Option<Vec<_>>>()).flatten();
    if key.as_ref().is_some_and(|bytes| ed25519_dalek::VerifyingKey::try_from(bytes.as_slice()).is_ok()) { return Ok(raw.to_ascii_lowercase()); }
    Err(format!("A paired MCP device needs its 32-byte Ed25519 public key as 64 hexadecimal characters. Its private key stays on the device. {}", super::admission::MANUAL))
}

fn read_tokens(path: &Path) -> Result<Vec<Token>, (Vec<Token>, String)> {
    let shown = path.display();
    let read = (|| -> std::io::Result<String> {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)?;
        let metadata = file.metadata()?;
        // SAFETY: geteuid reads the current account without accessing borrowed storage.
        let owner = unsafe { libc::geteuid() };
        if !metadata.is_file() || metadata.uid() != owner || metadata.mode() & 0o077 != 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "the token record must be a regular file owned by the daemon account at mode 0600"));
        }
        let mut bytes = Vec::new();
        file.take(64 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
        if bytes.len() > 64 * 1024 * 1024 { return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "the token record exceeds 64 MiB")); }
        String::from_utf8(bytes).map_err(|why| std::io::Error::new(std::io::ErrorKind::InvalidData, why))
    })();
    let text = match read {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err((Vec::new(), format!("{shown} could not be read ({err}). {}", super::admission::MANUAL))),
    };
    let value: Value = serde_json::from_str(&text)
        .map_err(|err| (Vec::new(), format!("{shown} is not JSON ({err})")))?;
    let Some(entries) = value.get("tokens").and_then(Value::as_array) else {
        return Err((Vec::new(), format!("{shown} has no `tokens` list")));
    };
    let tokens: Vec<Token> = entries.iter().filter_map(Token::from_json).collect();
    match tokens.len() == entries.len() {
        true => Ok(tokens),
        false => {
            let skipped = entries.len() - tokens.len();
            Err((tokens, format!("{shown} holds {skipped} token entr{} that could not be read", if skipped == 1 { "y" } else { "ies" })))
        }
    }
}

pub fn render_list(store: &Store) -> String {
    if let Some(why) = store.why_unreadable() {
        let readable = match store.is_empty() {
            true => String::new(),
            false => format!("\n\nThe entries that could be read:\n{}", render_list(&Store { unreadable: None, ..store.clone() })),
        };
        return format!(
            "{why}. A token that is not read here is not accepted by the MCP server, and no \
             token can be generated, rotated or revoked until the file is fixed.{readable}"
        );
    }
    if store.is_empty() {
        return "No MCP server tokens have been issued. \
                Create one with `resolute mcp server token generate`."
            .to_string();
    }
    let rows: Vec<(String, String, String)> = store
        .tokens()
        .iter()
        .map(|token| {
            (
                token.id.clone(),
                token.trust.as_str().to_string(),
                crate::events::clock::iso8601(token.created as i64),
            )
        })
        .collect();
    let id_width = rows.iter().map(|(id, _, _)| id.chars().count()).chain([2]).max().unwrap_or(2);
    let trust_width = rows.iter().map(|(_, trust, _)| trust.chars().count()).chain([5]).max().unwrap_or(5);
    let mut out = format!("{:<id_width$}  {:<trust_width$}  CREATED\n", "ID", "TRUST");
    for (id, trust, created) in &rows {
        out.push_str(&format!("{id:<id_width$}  {trust:<trust_width$}  {created}\n"));
    }
    out
}

pub fn render_new(token: &Token, plaintext: &str) -> String {
    let source = token.tools.iter().find_map(|capability| capability.strip_prefix("relay-source:"));
    let binding = source.map(|source| format!("\nApproved relay source `{source}`: holders of this token may use this server's relay rules. The client display name does not grant this identity.\n")).unwrap_or_default();
    format!(
        "Token {} created with `{}` trust.{binding}\n\n    {plaintext}\n\n\
         This is the only time it is shown. Copy it into the client now - \
         Resolute stores only its hash and cannot display it again.",
        token.id,
        token.trust.as_str()
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn token_authority_keeps_its_mode_under_a_loose_data_policy() {
        use std::os::unix::fs::PermissionsExt;
        let root = crate::storage::scratch::root().join(format!("token-mode-{}-{:?}", std::process::id(), std::thread::current().id()));
        let path = root.join("tokens.json");
        let policy = crate::storage::perms::Policy::from_config(Some("0640")).unwrap();
        let mut store = super::Store::load(&path);
        let (token, _) = store.generate(super::ClientTrust::Limited, Vec::new(), Vec::new(), policy).unwrap();
        let created = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        let (rotated, _) = store.rotate(&token.id, policy).unwrap();
        let updated = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        store.revoke(&rotated.id, policy).unwrap();
        let removed = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!([created, updated, removed], [0o600; 3], "a token authority file must never be writable by the data group");
    }

    use super::*;

    #[test]
    fn a_tokens_file_that_cannot_be_read_is_said_to_be_and_not_overwritten() {
        let dir = crate::storage::scratch::root().join(format!("mcp-tokens-torn-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tokens.json");
        let (first, _) = Store::load(&path).generate(ClientTrust::Limited, Vec::new(), Vec::new(), Policy::default()).expect("the control failed");
        let held = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, &held[..held.len() / 2]).unwrap();
        let mut torn = Store::load(&path);
        let listed = render_list(&torn);
        let changed = torn.generate(ClientTrust::Limited, Vec::new(), Vec::new(), Policy::default());
        let after = std::fs::read_to_string(&path).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(listed.contains("is not JSON") && !listed.contains("No MCP server tokens have been issued"), "a torn tokens file is listed as one where nothing was ever issued: {listed}");
        let refused = changed.expect_err("a change was written over a tokens file that could not be read");
        assert!(refused.contains("nothing was changed"), "{refused}");
        assert_eq!(after, held[..held.len() / 2], "the torn file was rewritten, and token {} is gone", first.id);
    }

    #[test]
    fn one_unreadable_entry_does_not_take_the_others_with_it_on_the_next_change() {
        let dir = crate::storage::scratch::root().join(format!("mcp-tokens-entry-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tokens.json");
        std::fs::write(&path, r#"{"version":1,"tokens":[{"id":"tok_good","hash":"aa","created":1,"trust":"limited","tools":[]},{"id":"tok_odd","hash":"bb","created":1,"trust":"superuser","tools":[]}]}"#).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let mut store = Store::load(&path);
        let listed = render_list(&store);
        let changed = store.revoke("tok_good", Policy::default());
        let after = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(listed.contains("1 token entry that could not be read") && listed.contains("tok_good"), "{listed}");
        assert!(changed.is_err() && after.contains("tok_odd"), "a change dropped the entry it could not read: {after}");
    }

    fn temp(tag: &str) -> PathBuf {
        let dir = crate::storage::scratch::root()
            .join(format!("resolute-tokens-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("tokens.json")
    }

    #[test]
    fn a_token_is_256_bits_of_hex() {
        let raw = random_hex_32().unwrap();
        assert_eq!(raw.len(), 64);
        assert!(raw.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn two_tokens_never_match() {
        assert_ne!(random_hex_32().unwrap(), random_hex_32().unwrap());
    }

    #[test]
    fn the_plaintext_is_not_in_the_file() {
        let path = temp("plaintext");
        let mut store = Store::load(&path);
        let (_, plaintext) = store
            .generate(ClientTrust::Operator, vec![], Vec::new(), Policy::default())
            .unwrap();
        let on_disk = std::fs::read_to_string(&path).unwrap();
        assert!(
            !on_disk.contains(&plaintext),
            "the token file must hold the hash, never the secret"
        );
        assert!(on_disk.contains(&crate::events::log::sha256_hex(plaintext.as_bytes())));
    }

    #[test]
    fn verify_matches_the_issued_secret_and_nothing_else() {
        let path = temp("verify");
        let mut store = Store::load(&path);
        let (token, plaintext) = store
            .generate(ClientTrust::Monitor, vec![], Vec::new(), Policy::default())
            .unwrap();
        assert_eq!(
            store.verify(&plaintext).map(|t| t.id.clone()),
            Some(token.id)
        );
        assert!(store.verify("not-a-token").is_none());
        assert!(store.verify(&format!("  {plaintext}\n")).is_some());
    }

    #[test]
    fn tokens_minted_at_the_same_moment_are_all_kept() {
        let path = temp("concurrent-mint");
        let minters = 6;
        std::thread::scope(|scope| {
            for n in 0..minters {
                let path = path.clone();
                scope.spawn(move || {
                    let mut store = Store::load(&path);
                    store
                        .generate(ClientTrust::Limited, vec![format!("tool{n}")], Vec::new(), Policy::default())
                        .unwrap();
                });
            }
        });
        let settled = Store::load(&path);
        assert_eq!(
            settled.tokens().len(),
            minters,
            "a token was minted, handed to its holder and then dropped by the next \
             writer, so a credential the operator is using authenticates nothing: {:?}",
            settled.ids()
        );
    }

    #[test]
    fn a_rotated_token_keeps_its_trust_and_the_old_one_stops_working() {
        let path = temp("rotate");
        let mut store = Store::load(&path);
        let (first, old_plaintext) = store
            .generate(ClientTrust::Limited, vec!["Read".into()], Vec::new(), Policy::default())
            .unwrap();
        let (second, new_plaintext) = store.rotate(&first.id, Policy::default()).unwrap();

        assert!(
            store.verify(&old_plaintext).is_none(),
            "rotation must invalidate the old token"
        );
        assert!(store.verify(&new_plaintext).is_some());
        assert_eq!(second.trust, ClientTrust::Limited);
        assert_eq!(second.tools, vec!["Read".to_string()]);
        assert_eq!(store.tokens().len(), 1);
    }

    #[test]
    fn revoking_leaves_no_replacement() {
        let path = temp("revoke");
        let mut store = Store::load(&path);
        let (token, plaintext) = store
            .generate(ClientTrust::Operator, vec![], Vec::new(), Policy::default())
            .unwrap();
        store.revoke(&token.id, Policy::default()).unwrap();
        assert!(store.verify(&plaintext).is_none());
        assert!(store.is_empty());
        assert!(store.revoke(&token.id, Policy::default()).is_err());
    }

    #[test]
    fn the_store_round_trips_through_the_file() {
        let path = temp("roundtrip");
        let mut store = Store::load(&path);
        let (token, plaintext) = store
            .generate(ClientTrust::Monitor, vec![], Vec::new(), Policy::default())
            .unwrap();
        let reloaded = Store::load(&path);
        assert_eq!(reloaded.tokens().len(), 1);
        assert_eq!(
            reloaded.verify(&plaintext).map(|t| t.id.clone()),
            Some(token.id)
        );
    }

    #[test]
    fn a_missing_file_is_an_empty_store_not_an_error() {
        let store =
            Store::load(crate::storage::scratch::root().join("resolute-no-such-tokens.json"));
        assert!(store.is_empty());
        assert!(render_list(&store).contains("No MCP server tokens"));
    }
}
